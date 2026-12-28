//! A small synthetic Lightroom catalog for tests and demos: just the tables
//! and columns this crate reads (see [`crate::catalog`] and
//! [`crate::previews`]), with project-made data. No Lightroom-written file
//! is involved.

use std::fs;
use std::path::{Path, PathBuf};

use image::codecs::jpeg::JpegEncoder;
use image::{ExtendedColorType, Rgb, RgbImage};
use raw_loader::ExifOrientation;
use rusqlite::{Connection, params};

use crate::previews::{orientation_code, previews_beside, write_lrprev};

/// What [`create`] made.
#[derive(Clone, Debug)]
pub struct Fixture {
    pub catalog: PathBuf,
    /// The on-disk root folder Lightroom recorded (canonical).
    pub root: PathBuf,
    /// Where the second root's photos really are: the folder to choose in
    /// place of [`Self::moved_root`].
    pub moved: PathBuf,
    /// The second root as Lightroom recorded it; it does not exist (on
    /// this Mac's own disk, so its photos are missing, not offline).
    pub moved_root: String,
}

const SCHEMA: &str = "
CREATE TABLE Adobe_variablesTable (id_local INTEGER PRIMARY KEY, id_global UNIQUE NOT NULL, name, type, value NOT NULL DEFAULT '');
CREATE TABLE AgLibraryRootFolder (id_local INTEGER PRIMARY KEY, id_global UNIQUE NOT NULL, absolutePath UNIQUE NOT NULL DEFAULT '', name NOT NULL DEFAULT '', relativePathFromCatalog);
CREATE TABLE AgLibraryFolder (id_local INTEGER PRIMARY KEY, id_global UNIQUE NOT NULL, parentId INTEGER, pathFromRoot NOT NULL DEFAULT '', rootFolder INTEGER NOT NULL DEFAULT 0);
CREATE TABLE AgLibraryFile (id_local INTEGER PRIMARY KEY, id_global UNIQUE NOT NULL, baseName NOT NULL DEFAULT '', extension NOT NULL DEFAULT '', folder INTEGER NOT NULL DEFAULT 0, originalFilename NOT NULL DEFAULT '');
CREATE TABLE Adobe_images (id_local INTEGER PRIMARY KEY, id_global UNIQUE NOT NULL, colorLabels NOT NULL DEFAULT '', copyName, masterImage INTEGER, orientation, pick NOT NULL DEFAULT 0, rating, rootFile INTEGER NOT NULL DEFAULT 0);
CREATE TABLE Adobe_imageDevelopSettings (id_local INTEGER PRIMARY KEY, fileHeight, fileWidth, hasDevelopAdjustmentsEx, image INTEGER, processVersion, text);
CREATE INDEX index_Adobe_imageDevelopSettings_image ON Adobe_imageDevelopSettings(image);
CREATE TABLE AgLibraryKeyword (id_local INTEGER PRIMARY KEY, id_global UNIQUE NOT NULL, includeOnExport INTEGER NOT NULL DEFAULT 1, includeParents INTEGER NOT NULL DEFAULT 1, includeSynonyms INTEGER NOT NULL DEFAULT 1, lc_name, name, parent INTEGER);
CREATE TABLE AgLibraryKeywordSynonym (id_local INTEGER PRIMARY KEY, keyword INTEGER NOT NULL DEFAULT 0, lc_name, name);
CREATE TABLE AgLibraryKeywordImage (id_local INTEGER PRIMARY KEY, image INTEGER NOT NULL DEFAULT 0, tag INTEGER NOT NULL DEFAULT 0);
CREATE TABLE AgLibraryCollection (id_local INTEGER PRIMARY KEY, creationId NOT NULL DEFAULT '', name NOT NULL DEFAULT '', parent INTEGER, systemOnly NOT NULL DEFAULT '');
CREATE TABLE AgLibraryCollectionImage (id_local INTEGER PRIMARY KEY, collection INTEGER NOT NULL DEFAULT 0, image INTEGER NOT NULL DEFAULT 0);
CREATE TABLE AgLibraryCollectionContent (id_local INTEGER PRIMARY KEY, collection INTEGER NOT NULL DEFAULT 0, content, owningModule);
CREATE TABLE AgLibraryIPTC (id_local INTEGER PRIMARY KEY, caption, copyright, image INTEGER NOT NULL DEFAULT 0);
CREATE TABLE AgInternedIptcCreator (id_local INTEGER PRIMARY KEY, searchIndex, value);
CREATE TABLE AgHarvestedIptcMetadata (id_local INTEGER PRIMARY KEY, image INTEGER, creatorRef INTEGER);
CREATE TABLE Adobe_AdditionalMetadata (id_local INTEGER PRIMARY KEY, id_global UNIQUE NOT NULL, image INTEGER, xmp NOT NULL DEFAULT '');
";

/// A large row-count fixture without a large photo corpus. Extra image
/// records point at the same original; no copied RAWs are needed.
pub fn create_large(directory: &Path, images: usize) -> rusqlite::Result<Fixture> {
    let fixture = create(directory)?;
    let mut connection = Connection::open(&fixture.catalog)?;
    let transaction = connection.transaction()?;
    {
        let mut insert = transaction.prepare(
            "INSERT INTO Adobe_images (id_local, id_global, rootFile, pick, rating)
             SELECT ?1, ?2, rootFile, 0, 3 FROM Adobe_images WHERE id_local = 1",
        )?;
        for id in 8..=images {
            insert.execute(params![id as i64, format!("synthetic-large-{id}")])?;
        }
    }
    transaction.commit()?;
    Ok(fixture)
}

/// A large import with per-image develop settings, but one shared original.
/// Used by the progress checks and demo; no real RAWs or network share.
pub fn create_import_progress(directory: &Path, images: usize) -> rusqlite::Result<Fixture> {
    let fixture = create_large(directory, images)?;
    let connection = Connection::open(&fixture.catalog)?;
    connection.execute(
        "INSERT INTO Adobe_imageDevelopSettings (image, hasDevelopAdjustmentsEx, fileWidth, fileHeight, text)
         SELECT id_local, 1, 6000, 4000, ?1 FROM Adobe_images WHERE id_local >= 8",
        [HARBOUR_DEVELOP],
    )?;
    Ok(fixture)
}

/// An XMP packet with a `dc:title`.
fn titled_packet(title: &str) -> String {
    format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
         <rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\
         <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{title}</rdf:li></rdf:Alt></dc:title>\
         </rdf:Description></rdf:RDF></x:xmpmeta>"
    )
}

/// Creates the catalog and its originals under `directory`:
///
/// | Image | Where | Lightroom metadata |
/// |---|---|---|
/// | 1 `2024/harbour.raf` | on disk | picked, 3★, Red, title, caption, creator, copyright, keywords `Places › Denmark › Copenhagen` and `Holiday`, in `Trips/Copenhagen` and the Quick Collection |
/// | 2 `2024/beach.raf` | on disk | rejected, label "Good to Use" (Green), keyword `Holiday`, in `Trips › Archive › S/H` |
/// | 3 `2024/forest.pef` | on disk | 5★, label "Client A" (unmapped), caption |
/// | 4 `2024/gone.raf` | missing | 4★, keyword `Places › Mouritz/Hørslev`, in `S/H` |
/// | 5 `2024/scan.jpg` | on disk | unsupported format, 1★, keyword `A|B` |
/// | 6 virtual copy of 1 | — | Purple |
/// | 7 `2023/old.raf` | moved root | picked, 2★, Blue, title (plain-text XMP), caption |
///
/// Develop settings (#319, see [`HARBOUR_DEVELOP`] and [`BEACH_DEVELOP`]):
/// image 1 has a custom white balance, exposure, a crop, a radial mask,
/// two spots, lens corrections off and noise reduction; image 2 (turned
/// `BC` in Lightroom) an exposure and an AI Subject mask, never carried;
/// image 3 Lightroom's defaults only (`hasDevelopAdjustmentsEx` −1, nothing
/// to bring); image 6, the virtual copy, its own crop (skipped with it).
///
/// The keyword tree also has the unused `Unused` and `Places › Spare`;
/// `Copenhagen` has the synonym `København` and `Holiday` is not exported.
/// `Trips` also holds the empty collection `Empty`. The smart collection
/// `Five Stars` (`rating >= 5`) maps to rules here; `Trips › Located`
/// (`hasGPSData == true`) does not. And there is
/// `Synthetic Previews.lrdata`
/// beside the catalog (see [`write_previews`]): image 1 has an AdobeRGB
/// preview (an `.lrprev`), image 2 a rotated (`BC`) sRGB one (one file per
/// level), image 3 none, image 6 (the virtual copy) one, and image 7's
/// preview file is missing.
pub fn create(directory: &Path) -> rusqlite::Result<Fixture> {
    let io = |error: std::io::Error| rusqlite::Error::ToSqlConversionFailure(Box::new(error));
    fs::create_dir_all(directory.join("Photos/2024")).map_err(io)?;
    fs::create_dir_all(directory.join("Moved/2023")).map_err(io)?;
    let root = fs::canonicalize(directory.join("Photos")).map_err(io)?;
    let moved = fs::canonicalize(directory.join("Moved")).map_err(io)?;
    for file in [
        "2024/harbour.raf",
        "2024/beach.raf",
        "2024/forest.pef",
        "2024/scan.jpg",
    ] {
        fs::write(root.join(file), b"synthetic original").map_err(io)?;
    }
    fs::write(moved.join("2023/old.raf"), b"synthetic original").map_err(io)?;
    let catalog = directory.join("Synthetic.lrcat");
    let _ = fs::remove_file(&catalog);
    let moved_root = format!(
        "{}/Missing/Photos/",
        fs::canonicalize(directory).map_err(io)?.display()
    );

    let connection = Connection::open(&catalog)?;
    connection.execute_batch(SCHEMA)?;
    for (id, name, value) in [
        (1, "Adobe_DBVersion", "1500000"),
        (2, "Adobe_storeProviderID", "LYSARKIV-SYNTHETIC-CATALOG"),
    ] {
        connection.execute(
            "INSERT INTO Adobe_variablesTable (id_local, id_global, name, value) VALUES (?1, ?2, ?3, ?4)",
            params![id, format!("V{id}"), name, value],
        )?;
    }
    connection.execute(
        "INSERT INTO AgLibraryRootFolder (id_local, id_global, absolutePath, name) VALUES (10, 'R10', ?1, 'Photos')",
        [format!("{}/", root.display())],
    )?;
    connection.execute(
        "INSERT INTO AgLibraryRootFolder (id_local, id_global, absolutePath, name) VALUES (11, 'R11', ?1, 'Photos')",
        [&moved_root],
    )?;
    connection.execute_batch(
        "INSERT INTO AgLibraryFolder (id_local, id_global, pathFromRoot, rootFolder) VALUES
             (20, 'F20', '', 10), (21, 'F21', '2024/', 10), (22, 'F22', '2023/', 11);
         INSERT INTO AgLibraryFile (id_local, id_global, baseName, extension, folder) VALUES
             (30, 'L30', 'harbour', 'raf', 21), (31, 'L31', 'beach', 'raf', 21),
             (32, 'L32', 'forest', 'PEF', 21), (33, 'L33', 'gone', 'raf', 21),
             (34, 'L34', 'scan', 'jpg', 21), (35, 'L35', 'old', 'raf', 22);
         INSERT INTO Adobe_images (id_local, id_global, colorLabels, copyName, masterImage, pick, rating, rootFile) VALUES
             (1, '00000000-0000-4000-8000-000000000001', 'Red', NULL, NULL, 1.0, 3.0, 30),
             (2, '00000000-0000-4000-8000-000000000002', 'Good to Use', NULL, NULL, -1.0, NULL, 31),
             (3, '00000000-0000-4000-8000-000000000003', 'Client A', NULL, NULL, 0.0, 5.0, 32),
             (4, '00000000-0000-4000-8000-000000000004', '', NULL, NULL, 0.0, 4.0, 33),
             (5, '00000000-0000-4000-8000-000000000005', '', NULL, NULL, 0.0, 1.0, 34),
             (6, '00000000-0000-4000-8000-000000000006', 'Purple', 'Copy 1', 1, 0.0, 4.0, 30),
             (7, '00000000-0000-4000-8000-000000000007', 'Blue', NULL, NULL, 1.0, 2.0, 35);
         INSERT INTO AgLibraryKeyword (id_local, id_global, lc_name, name, parent) VALUES
             (40, 'K40', NULL, NULL, NULL), (41, 'K41', 'places', 'Places', 40),
             (42, 'K42', 'denmark', 'Denmark', 41), (43, 'K43', 'copenhagen', 'Copenhagen', 42),
             (44, 'K44', 'holiday', 'Holiday', 40), (45, 'K45', 'unused', 'Unused', 40),
             (46, 'K46', 'spare', 'Spare', 41), (47, 'K47', 'a|b', 'A|B', 40),
             (48, 'K48', 'mouritz/hørslev', 'Mouritz/Hørslev', 41);
         UPDATE AgLibraryKeyword SET includeOnExport = 0 WHERE id_local = 44;
         INSERT INTO AgLibraryKeywordSynonym (keyword, lc_name, name) VALUES (43, 'københavn', 'København');
         INSERT INTO AgLibraryKeywordImage (image, tag) VALUES
             (1, 43), (1, 44), (2, 44), (6, 44), (6, 48), (5, 47), (4, 48);
         INSERT INTO AgLibraryCollection (id_local, creationId, name, parent, systemOnly) VALUES
             (50, 'com.adobe.ag.library.group', 'Trips', NULL, 0.0),
             (51, 'com.adobe.ag.library.collection', 'Copenhagen', 50, 0.0),
             (52, 'com.adobe.ag.library.collection', 'quick collection', NULL, 1.0),
             (53, 'com.adobe.ag.library.smart_collection', 'Five Stars', NULL, 0.0),
             (54, 'com.adobe.ag.print.unsaved', '', NULL, 1.0),
             (55, 'com.adobe.ag.library.collection', 'Empty', 50, 0.0),
             (56, 'com.adobe.ag.library.group', 'Archive', 50, 0.0),
             (57, 'com.adobe.ag.library.collection', 'S/H', 56, 0.0),
             (58, 'com.adobe.ag.library.smart_collection', 'Located', 50, 0.0);
         INSERT INTO AgLibraryCollectionImage (collection, image) VALUES
             (51, 1), (52, 1), (51, 6), (57, 2), (57, 4);
         INSERT INTO AgLibraryCollectionContent (collection, content, owningModule) VALUES
             (53, 's = {
    {
        criteria = \"rating\",
        operation = \">=\",
        value = 5,
    },
    combine = \"intersect\",
}', 'ag.library.smart_collection'),
             (58, 's = {
    {
        criteria = \"hasGPSData\",
        operation = \"==\",
        value = true,
    },
    combine = \"intersect\",
}', 'ag.library.smart_collection');
         INSERT INTO AgLibraryIPTC (caption, copyright, image) VALUES
             ('Nyhavn at dusk', '© Synthetic Photographer', 1),
             ('Moss and ferns', NULL, 3),
             ('Grandparents'' garden', NULL, 7);
         INSERT INTO AgInternedIptcCreator (id_local, value) VALUES (60, 'Synthetic Photographer');
         INSERT INTO AgHarvestedIptcMetadata (image, creatorRef) VALUES (1, 60);",
    )?;
    connection.execute(
        "INSERT INTO Adobe_AdditionalMetadata (id_local, id_global, image, xmp) VALUES (70, 'X70', 1, ?1)",
        [crate::xmp::blob(titled_packet("Harbour lights").as_bytes())],
    )?;
    connection.execute(
        "INSERT INTO Adobe_AdditionalMetadata (id_local, id_global, image, xmp) VALUES (71, 'X71', 7, ?1)",
        [titled_packet("The old house")],
    )?;
    connection.execute(
        "INSERT INTO Adobe_AdditionalMetadata (id_local, id_global, image, xmp) VALUES (72, 'X72', 2, ?1)",
        [crate::xmp::blob(b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"/>")],
    )?;
    connection.execute("UPDATE Adobe_images SET orientation = 'AB'", [])?;
    connection.execute(
        "UPDATE Adobe_images SET orientation = 'BC' WHERE id_local = 2",
        [],
    )?;
    for (image, adjusted, text) in [
        (1, 1.0, HARBOUR_DEVELOP),
        (2, 1.0, BEACH_DEVELOP),
        (3, -1.0, DEFAULT_DEVELOP),
        (
            6,
            1.0,
            "s = { ProcessVersion = \"11.0\", HasCrop = true, CropLeft = 0.2, CropTop = 0.2, CropRight = 0.8, CropBottom = 0.8 }",
        ),
    ] {
        insert_develop(&connection, image, text, adjusted, Some((6000, 4000)))?;
    }
    drop(connection);
    let mut previews = vec![
        SyntheticPreview::new(1, ExifOrientation::Normal, "AdobeRGB", 640, 427),
        SyntheticPreview::new(2, ExifOrientation::Rotate90Cw, "sRGB", 640, 480),
        SyntheticPreview::new(6, ExifOrientation::Normal, "sRGB", 320, 213),
        SyntheticPreview::new(7, ExifOrientation::Normal, "sRGB", 320, 240),
    ];
    previews[1].layout = PreviewLayout::LevelFiles;
    previews[3].file = false;
    write_previews(&catalog, &previews)?;
    Ok(Fixture {
        catalog,
        root,
        moved,
        moved_root,
    })
}

/// Image 1's develop settings in [`create`]: a custom white balance, an
/// exposure, a crop, a radial mask (brighter inside), two heal spots,
/// lens profile corrections off and luminance noise reduction (#321).
pub const HARBOUR_DEVELOP: &str = "s = {
	ProcessVersion = \"11.0\",
	WhiteBalance = \"Custom\",
	Temperature = 6100,
	Tint = 8,
	Exposure2012 = 0.35,
	Contrast2012 = 12,
	HasCrop = true,
	CropLeft = 0.05,
	CropTop = 0.1,
	CropRight = 0.95,
	CropBottom = 0.9,
	CropAngle = 0,
	LensProfileEnable = 0,
	LuminanceSmoothing = 20,
	CircularGradientBasedCorrections = {
		{
			What = \"Correction\",
			CorrectionName = \"Glow\",
			CorrectionAmount = 1,
			CorrectionActive = true,
			LocalExposure2012 = 0.25,
			CorrectionMasks = {
				{
					What = \"Mask/CircularGradient\",
					Left = 0.3,
					Right = 0.7,
					Top = 0.3,
					Bottom = 0.7,
					Angle = 0,
					Feather = 50,
					Flipped = true,
				},
			},
		},
	},
	RetouchInfo = {
		\"centerX = 0.25, centerY = 0.5, radius = 0.02, sourceState = sourceSetExplicitly, sourceX = 0.3, sourceY = 0.55, spotType = heal\",
		\"centerX = 0.75, centerY = 0.4, radius = 0.015, sourceState = sourceSetExplicitly, sourceX = 0.7, sourceY = 0.45, spotType = heal\",
	},
}
";

/// Image 2's develop settings in [`create`]: an exposure, and an AI
/// Subject mask, which is never carried (no AI).
pub const BEACH_DEVELOP: &str = "s = {
	ProcessVersion = \"15.4\",
	Exposure2012 = -0.2,
	MaskGroupBasedCorrections = {
		{
			What = \"Correction\",
			CorrectionName = \"Subject\",
			CorrectionAmount = 1,
			CorrectionActive = true,
			LocalExposure2012 = 0.4,
			CorrectionMasks = {
				{
					What = \"Mask/Image\",
					MaskSubType = 1,
					MaskName = \"Subject 1\",
				},
			},
		},
	},
}
";

/// Lightroom's defaults: nothing to bring.
const DEFAULT_DEVELOP: &str = "s = {
	ProcessVersion = \"11.0\",
	Exposure2012 = 0,
	Sharpness = 40,
	ColorNoiseReduction = 25,
	WhiteBalance = \"As Shot\",
}
";

/// Adds develop settings for `image` (an `Adobe_images.id_local`) to the
/// synthetic catalog at `catalog`, as [`create`] and [`links_only`]
/// catalogs hold them: `adjusted` is `hasDevelopAdjustmentsEx` and
/// `stored` the stored frame in pixels.
pub fn add_develop(
    catalog: &Path,
    image: i64,
    text: &str,
    adjusted: bool,
    stored: Option<(u32, u32)>,
) -> rusqlite::Result<()> {
    let connection = Connection::open(catalog)?;
    insert_develop(
        &connection,
        image,
        text,
        if adjusted { 1.0 } else { 0.0 },
        stored,
    )
}

/// Sets Lightroom's orientation of `image` in the synthetic catalog at
/// `catalog` (two letters, as [`crate::previews::orientation_code`]).
pub fn set_orientation(catalog: &Path, image: i64, code: &str) -> rusqlite::Result<()> {
    Connection::open(catalog)?.execute(
        "UPDATE Adobe_images SET orientation = ?1 WHERE id_local = ?2",
        params![code, image],
    )?;
    Ok(())
}

fn insert_develop(
    connection: &Connection,
    image: i64,
    text: &str,
    adjusted: f64,
    stored: Option<(u32, u32)>,
) -> rusqlite::Result<()> {
    connection.execute(
        "INSERT INTO Adobe_imageDevelopSettings (fileWidth, fileHeight, hasDevelopAdjustmentsEx, image, processVersion, text)
         VALUES (?1, ?2, ?3, ?4, '11.0', ?5)",
        params![
            stored.map(|(width, _)| width),
            stored.map(|(_, height)| height),
            adjusted,
            image,
            text
        ],
    )?;
    Ok(())
}

/// How [`write_previews`] stores a preview's levels (see
/// [`crate::previews`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PreviewLayout {
    /// One `<uuid>-<digest>.lrprev`.
    #[default]
    Lrprev,
    /// One JPEG per level, `<uuid>-<digest>_<long edge>`.
    LevelFiles,
}

/// One preview for [`write_previews`].
#[derive(Clone, Debug)]
pub struct SyntheticPreview {
    /// The catalog's `Adobe_images.id_local`.
    pub image_id: i64,
    pub orientation: ExifOrientation,
    pub color_profile: String,
    pub quality: String,
    /// The largest level, in stored orientation; smaller ones are halves.
    pub image: RgbImage,
    /// Whether to write its files (else only `previews.db` lists it).
    pub file: bool,
    pub layout: PreviewLayout,
}

impl SyntheticPreview {
    /// A `width` x `height` (stored) test card: see [`test_card`].
    pub fn new(
        image_id: i64,
        orientation: ExifOrientation,
        color_profile: &str,
        width: u32,
        height: u32,
    ) -> Self {
        Self {
            image_id,
            orientation,
            color_profile: color_profile.to_owned(),
            quality: "standard".to_owned(),
            image: test_card(width, height),
            file: true,
            layout: PreviewLayout::Lrprev,
        }
    }

    /// The preview's uuid: fixed per image id.
    pub fn uuid(&self) -> String {
        format!("5E1F0000-0000-4000-8000-{:012X}", self.image_id)
    }
}

/// A test card: a warm-to-cool gradient with a red block in the stored
/// top-left corner and a white one in the top-right, so orientation can be
/// checked.
pub fn test_card(width: u32, height: u32) -> RgbImage {
    let block = (width.min(height) / 5).max(1);
    RgbImage::from_fn(width, height, |x, y| {
        if y < block && x < block {
            Rgb([220, 30, 30])
        } else if y < block && x >= width - block {
            Rgb([240, 240, 240])
        } else {
            let t = (x * 255 / width.max(1)) as u8;
            let v = (y * 160 / height.max(1)) as u8;
            Rgb([200 - t / 2, 90 + v / 2, 60 + t / 2])
        }
    })
}

const DIGEST: &str = "5e1f0000000000000000000000000001";

/// Writes `<catalog stem> Previews.lrdata` beside `catalog` with
/// `previews.db` and each preview's files in its [`PreviewLayout`] (levels
/// halving down to a long edge of at most 160).
pub fn write_previews(catalog: &Path, previews: &[SyntheticPreview]) -> rusqlite::Result<PathBuf> {
    let io = |error: std::io::Error| rusqlite::Error::ToSqlConversionFailure(Box::new(error));
    let folder = previews_beside(catalog);
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).map_err(io)?;
    let connection = Connection::open(folder.join("previews.db"))?;
    connection.execute_batch(
        "CREATE TABLE StoreInfo (version NOT NULL);
         INSERT INTO StoreInfo VALUES (13);
         CREATE TABLE Pyramid (uuid NOT NULL, digest NOT NULL, colorProfile NOT NULL, fileTimeStamp,
             quality NOT NULL, croppedWidth NOT NULL, croppedHeight NOT NULL, pyramidFileTimeStamp,
             fingerprint, fromProxy);
         CREATE TABLE PyramidLevel (uuid NOT NULL, digest NOT NULL, level NOT NULL,
             longDimension NOT NULL, lastAccess NOT NULL, width NOT NULL, height NOT NULL, fileSize);
         CREATE TABLE ImageCacheEntry (imageId NOT NULL, uuid NOT NULL, digest NOT NULL, orientation);
         CREATE UNIQUE INDEX index_ImageCacheEntry_imageId ON ImageCacheEntry (imageId);",
    )?;
    for preview in previews {
        let uuid = preview.uuid();
        let mut levels = Vec::new();
        let mut image = preview.image.clone();
        loop {
            levels.push(image.clone());
            let (width, height) = image.dimensions();
            if width.max(height) <= 160 {
                break;
            }
            image = image::imageops::thumbnail(&image, (width / 2).max(1), (height / 2).max(1));
        }
        levels.reverse();
        let mut encoded = Vec::new();
        for (index, level) in levels.iter().enumerate() {
            let mut jpeg = Vec::new();
            JpegEncoder::new_with_quality(&mut jpeg, 90)
                .encode(
                    level.as_raw(),
                    level.width(),
                    level.height(),
                    ExtendedColorType::Rgb8,
                )
                .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
            connection.execute(
                "INSERT INTO PyramidLevel VALUES (?1, ?2, ?3, ?4, 0.0, ?5, ?6, ?7)",
                params![
                    uuid,
                    DIGEST,
                    (index + 1) as f64,
                    f64::from(level.width().max(level.height())),
                    f64::from(level.width()),
                    f64::from(level.height()),
                    jpeg.len() as f64
                ],
            )?;
            encoded.push((level.width(), level.height(), jpeg));
        }
        let (width, height) = preview.image.dimensions();
        connection.execute(
            "INSERT INTO Pyramid VALUES (?1, ?2, ?3, NULL, ?4, ?5, ?6, NULL, NULL, NULL)",
            params![
                uuid,
                DIGEST,
                preview.color_profile,
                preview.quality,
                f64::from(width),
                f64::from(height)
            ],
        )?;
        // Lightroom stores the image id as a real.
        connection.execute(
            "INSERT INTO ImageCacheEntry VALUES (?1, ?2, ?3, ?4)",
            params![
                preview.image_id as f64,
                uuid,
                DIGEST,
                orientation_code(preview.orientation)
            ],
        )?;
        let dir = folder.join(&uuid[..1]).join(&uuid[..4]);
        match (preview.file, preview.layout) {
            (false, _) => {}
            (true, PreviewLayout::Lrprev) => write_lrprev(
                &dir.join(format!("{uuid}-{DIGEST}.lrprev")),
                &uuid,
                DIGEST,
                &preview.color_profile,
                &preview.quality,
                &encoded,
            )
            .map_err(io)?,
            (true, PreviewLayout::LevelFiles) => {
                fs::create_dir_all(&dir).map_err(io)?;
                for (width, height, jpeg) in &encoded {
                    let edge = width.max(height);
                    fs::write(dir.join(format!("{uuid}-{DIGEST}_{edge}")), jpeg).map_err(io)?;
                }
            }
        }
    }
    Ok(folder)
}

/// A catalog listing just `files` (paths under `root`, `/`-separated) with
/// no metadata: image `n` is `files[n - 1]`. For demos of the previews.
pub fn links_only(catalog: &Path, root: &Path, files: &[&str]) -> rusqlite::Result<()> {
    let _ = fs::remove_file(catalog);
    let connection = Connection::open(catalog)?;
    connection.execute_batch(SCHEMA)?;
    connection.execute(
        "INSERT INTO Adobe_variablesTable (id_local, id_global, name, value) VALUES (1, 'V1', 'Adobe_DBVersion', '1500000')",
        [],
    )?;
    connection.execute(
        "INSERT INTO AgLibraryRootFolder (id_local, id_global, absolutePath, name) VALUES (10, 'R10', ?1, 'Photos')",
        [format!("{}/", root.display())],
    )?;
    let mut folders: Vec<String> = Vec::new();
    for (index, file) in files.iter().enumerate() {
        let (directory, name) = match file.rsplit_once('/') {
            Some((directory, name)) => (format!("{directory}/"), name),
            None => (String::new(), *file),
        };
        let folder = match folders.iter().position(|known| *known == directory) {
            Some(position) => position,
            None => {
                folders.push(directory.clone());
                connection.execute(
                    "INSERT INTO AgLibraryFolder (id_local, id_global, pathFromRoot, rootFolder) VALUES (?1, ?2, ?3, 10)",
                    params![100 + folders.len() as i64, format!("F{}", folders.len()), directory],
                )?;
                folders.len() - 1
            }
        };
        let (base, extension) = name.rsplit_once('.').unwrap_or((name, ""));
        let id = index as i64 + 1;
        connection.execute(
            "INSERT INTO AgLibraryFile (id_local, id_global, baseName, extension, folder) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![1000 + id, format!("L{id}"), base, extension, 101 + folder as i64],
        )?;
        connection.execute(
            "INSERT INTO Adobe_images (id_local, id_global, pick, rootFile) VALUES (?1, ?2, 0.0, ?3)",
            params![id, format!("00000000-0000-4000-8000-{id:012}"), 1000 + id],
        )?;
    }
    Ok(())
}

/// What [`create_offline_large`] made.
#[derive(Clone, Debug)]
pub struct LargeOfflineFixture {
    pub catalog: PathBuf,
    /// The volume the large root is on: `/Volumes/<name>`, never mounted.
    pub volume: PathBuf,
    /// The large root as Lightroom recorded it: `<volume>/Archive/`.
    pub offline_root: String,
    /// The root on disk, with the local photos.
    pub local_root: PathBuf,
    /// The folders below the large root (`<year>/<month>`), in order.
    pub folders: Vec<String>,
}

/// Creates `Large.lrcat` under `directory`, like a large archive on a
/// network share that is not mounted (#518): `offline` photos spread over
/// `<year>/<month>` folders under `/Volumes/LYSARKIV-Large-<id>/Archive/`, and
/// `local` photos in `<directory>/Large Local/` (tiny files, not real
/// photos). Every photo has a preview in Lightroom (all share a few
/// preview files), a rating, some a pick, a label and one of a handful of
/// keywords. There are 8 smart collections (ratings, picks, a label, file
/// names). No real photo is involved.
pub fn create_offline_large(
    directory: &Path,
    offline: usize,
    local: usize,
) -> rusqlite::Result<LargeOfflineFixture> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static CALLS: AtomicU32 = AtomicU32::new(0);
    const PER_FOLDER: usize = 600;
    const KEYWORDS: [&str; 6] = ["Family", "Travel", "Garden", "Street", "Birds", "Work"];
    const SHARED_PREVIEWS: i64 = 6;
    let io = |error: std::io::Error| rusqlite::Error::ToSqlConversionFailure(Box::new(error));
    fs::create_dir_all(directory.join("Large Local")).map_err(io)?;
    let local_root = fs::canonicalize(directory.join("Large Local")).map_err(io)?;
    let volume = PathBuf::from(format!(
        "/Volumes/LYSARKIV-Large-{}-{}",
        std::process::id(),
        CALLS.fetch_add(1, Ordering::Relaxed)
    ));
    let offline_root = format!("{}/Archive/", volume.display());
    let catalog = directory.join("Large.lrcat");
    let _ = fs::remove_file(&catalog);
    let mut connection = Connection::open(&catalog)?;
    connection.execute_batch(SCHEMA)?;
    let transaction = connection.transaction()?;
    transaction.execute(
        "INSERT INTO Adobe_variablesTable (id_local, id_global, name, value) VALUES (1, 'V1', 'Adobe_DBVersion', '1500000')",
        [],
    )?;
    transaction.execute(
        "INSERT INTO AgLibraryRootFolder (id_local, id_global, absolutePath, name) VALUES (10, 'R10', ?1, 'Archive')",
        [&offline_root],
    )?;
    transaction.execute(
        "INSERT INTO AgLibraryRootFolder (id_local, id_global, absolutePath, name) VALUES (11, 'R11', ?1, 'Large Local')",
        [format!("{}/", local_root.display())],
    )?;
    for (index, name) in KEYWORDS.iter().enumerate() {
        transaction.execute(
            "INSERT INTO AgLibraryKeyword (id_local, id_global, lc_name, name, parent) VALUES (?1, ?2, ?3, ?4, NULL)",
            params![
                40 + index as i64,
                format!("K{index}"),
                name.to_lowercase(),
                name
            ],
        )?;
    }
    let mut folders = Vec::new();
    {
        let mut folder = transaction.prepare(
            "INSERT INTO AgLibraryFolder (id_local, id_global, pathFromRoot, rootFolder) VALUES (?1, ?2, ?3, ?4)",
        )?;
        let mut file = transaction.prepare(
            "INSERT INTO AgLibraryFile (id_local, id_global, baseName, extension, folder) VALUES (?1, ?2, ?3, 'raf', ?4)",
        )?;
        let mut image = transaction.prepare(
            "INSERT INTO Adobe_images (id_local, id_global, colorLabels, pick, rating, rootFile, orientation) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'AB')",
        )?;
        let mut keyword = transaction
            .prepare("INSERT INTO AgLibraryKeywordImage (image, tag) VALUES (?1, ?2)")?;
        let mut add = |id: i64, folder_id: i64, base: &str| -> rusqlite::Result<()> {
            file.execute(params![1_000_000 + id, format!("L{id}"), base, folder_id])?;
            let label = if id % 11 == 0 { "Red" } else { "" };
            let pick = if id % 7 == 0 { 1.0 } else { 0.0 };
            image.execute(params![
                id,
                format!("00000000-0000-4000-8000-{id:012}"),
                label,
                pick,
                (id % 6) as f64,
                1_000_000 + id
            ])?;
            keyword.execute(params![id, 40 + id % KEYWORDS.len() as i64])?;
            Ok(())
        };
        let mut id = 0_i64;
        let mut folder_id = 100_i64;
        let mut year = 2008;
        let mut month = 1;
        while (id as usize) < offline {
            let path = format!("{year}/{month:02}/");
            folder_id += 1;
            folder.execute(params![folder_id, format!("F{folder_id}"), path, 10])?;
            folders.push(path.trim_end_matches('/').to_owned());
            for _ in 0..PER_FOLDER.min(offline - id as usize) {
                id += 1;
                add(id, folder_id, &format!("DSCF{id:06}"))?;
            }
            month += 1;
            if month > 12 {
                month = 1;
                year += 1;
            }
        }
        folder_id += 1;
        folder.execute(params![folder_id, format!("F{folder_id}"), "", 11])?;
        for n in 0..local {
            id += 1;
            let base = format!("local{n:03}");
            fs::write(
                local_root.join(format!("{base}.raf")),
                b"synthetic original",
            )
            .map_err(io)?;
            add(id, folder_id, &base)?;
        }
    }
    let smart = [
        ("One Star", "rating", ">=", "1"),
        ("Two Stars", "rating", ">=", "2"),
        ("Three Stars", "rating", ">=", "3"),
        ("Four Stars", "rating", ">=", "4"),
        ("Five Stars", "rating", ">=", "5"),
        ("Picked", "pick", "==", "1"),
        ("Red", "labelColor", "==", "1"),
        ("Ones", "filename", "any", "\"1\""),
    ];
    for (index, (name, criteria, operation, value)) in smart.iter().enumerate() {
        let id = 50 + index as i64;
        transaction.execute(
            "INSERT INTO AgLibraryCollection (id_local, creationId, name, parent, systemOnly) VALUES (?1, 'com.adobe.ag.library.smart_collection', ?2, NULL, 0.0)",
            params![id, name],
        )?;
        transaction.execute(
            "INSERT INTO AgLibraryCollectionContent (collection, content, owningModule) VALUES (?1, ?2, 'ag.library.smart_collection')",
            params![
                id,
                format!(
                    "s = {{\n    {{\n        criteria = \"{criteria}\",\n        operation = \"{operation}\",\n        value = {value},\n    }},\n    combine = \"intersect\",\n}}"
                )
            ],
        )?;
    }
    transaction.commit()?;
    drop(connection);
    let previews: Vec<SyntheticPreview> = (1..=SHARED_PREVIEWS)
        .map(|image| SyntheticPreview::new(image, ExifOrientation::Normal, "sRGB", 640, 427))
        .collect();
    let folder = write_previews(&catalog, &previews)?;
    let mut connection = Connection::open(folder.join("previews.db"))?;
    let transaction = connection.transaction()?;
    {
        let mut entry = transaction.prepare(
            "INSERT INTO ImageCacheEntry (imageId, uuid, digest, orientation)
             SELECT ?1, uuid, digest, orientation FROM ImageCacheEntry WHERE imageId = ?2",
        )?;
        for image in SHARED_PREVIEWS + 1..=(offline + local) as i64 {
            entry.execute(params![image as f64, (image % SHARED_PREVIEWS + 1) as f64])?;
        }
    }
    transaction.commit()?;
    Ok(LargeOfflineFixture {
        catalog,
        volume,
        offline_root,
        local_root,
        folders,
    })
}

/// What [`create_offline`] made.
#[derive(Clone, Debug)]
pub struct OfflineFixture {
    pub catalog: PathBuf,
    /// The volume the first root is on: `/Volumes/<name>`, never mounted.
    pub volume: PathBuf,
    /// The first root as Lightroom recorded it: on [`Self::volume`].
    pub offline_root: String,
    /// Its originals, relative to the root (images 1 to 3).
    pub offline_files: Vec<String>,
    /// The second root: on disk, with one original (image 4).
    pub local_root: PathBuf,
    /// The third root: on this Mac's disk but gone (image 5, missing).
    pub gone_root: String,
}

/// The RAW fixtures in this repository (`fixtures/raw`) the offline root's
/// images are named after, so a test can put them where the volume mounts.
pub const OFFLINE_FILES: [&str; 3] = [
    "2019/fujifilm-gfx-50r-iso100-compressed.raf",
    "2019/fujifilm-x-pro2-iso500-compressed.raf",
    "2020/pentax-k10d-iso100.pef",
];

/// Creates `Offline.lrcat` under `directory` for the import of a volume
/// that is not connected (#227 step 5):
///
/// | Image | Root | Where | Lightroom |
/// |---|---|---|---|
/// | 1–3 | `/Volumes/LYSARKIV-Offline-<id>/Archive/` | a volume never mounted ([`OFFLINE_FILES`]) | 1 picked and 3★; previews for 1 and 2 |
/// | 4 | `<directory>/Offline Local/` | on disk (`local.raf`) | a preview |
/// | 5 | `<directory>/Offline Gone/` | gone from this Mac's disk | — |
///
/// `<id>` is unique to the process and call, so runs never share a volume.
pub fn create_offline(directory: &Path) -> rusqlite::Result<OfflineFixture> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static CALLS: AtomicU32 = AtomicU32::new(0);
    let io = |error: std::io::Error| rusqlite::Error::ToSqlConversionFailure(Box::new(error));
    fs::create_dir_all(directory.join("Offline Local")).map_err(io)?;
    let base = fs::canonicalize(directory).map_err(io)?;
    let local_root = base.join("Offline Local");
    fs::write(local_root.join("local.raf"), b"synthetic original").map_err(io)?;
    let volume = PathBuf::from(format!(
        "/Volumes/LYSARKIV-Offline-{}-{}",
        std::process::id(),
        CALLS.fetch_add(1, Ordering::Relaxed)
    ));
    let offline_root = format!("{}/Archive/", volume.display());
    let gone_root = format!("{}/Offline Gone/", base.display());
    let catalog = directory.join("Offline.lrcat");
    let _ = fs::remove_file(&catalog);
    let connection = Connection::open(&catalog)?;
    connection.execute_batch(SCHEMA)?;
    connection.execute(
        "INSERT INTO Adobe_variablesTable (id_local, id_global, name, value) VALUES (1, 'V1', 'Adobe_DBVersion', '1500000')",
        [],
    )?;
    let roots: [(&str, Vec<&str>); 3] = [
        (&offline_root, OFFLINE_FILES.to_vec()),
        (&format!("{}/", local_root.display()), vec!["local.raf"]),
        (&gone_root, vec!["gone.raf"]),
    ];
    let mut image = 0_i64;
    let mut folder = 100_i64;
    for (index, (path, files)) in roots.iter().enumerate() {
        let root = 10 + index as i64;
        let name = Path::new(path.trim_end_matches('/'))
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        connection.execute(
            "INSERT INTO AgLibraryRootFolder (id_local, id_global, absolutePath, name) VALUES (?1, ?2, ?3, ?4)",
            params![root, format!("R{root}"), path, name],
        )?;
        let mut folders: Vec<(String, i64)> = Vec::new();
        for file in files {
            let (directory, name) = match file.rsplit_once('/') {
                Some((directory, name)) => (format!("{directory}/"), name),
                None => (String::new(), *file),
            };
            let folder_id = match folders.iter().find(|(known, _)| *known == directory) {
                Some((_, id)) => *id,
                None => {
                    folder += 1;
                    connection.execute(
                        "INSERT INTO AgLibraryFolder (id_local, id_global, pathFromRoot, rootFolder) VALUES (?1, ?2, ?3, ?4)",
                        params![folder, format!("F{folder}"), directory, root],
                    )?;
                    folders.push((directory, folder));
                    folder
                }
            };
            image += 1;
            let (base, extension) = name.rsplit_once('.').unwrap_or((name, ""));
            connection.execute(
                "INSERT INTO AgLibraryFile (id_local, id_global, baseName, extension, folder) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![1000 + image, format!("L{image}"), base, extension, folder_id],
            )?;
            let (pick, rating) = if image == 1 {
                (1.0, Some(3.0))
            } else {
                (0.0, None)
            };
            connection.execute(
                "INSERT INTO Adobe_images (id_local, id_global, pick, rating, rootFile) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![image, format!("00000000-0000-4000-8000-{image:012}"), pick, rating, 1000 + image],
            )?;
        }
    }
    drop(connection);
    write_previews(
        &catalog,
        &[
            SyntheticPreview::new(1, ExifOrientation::Normal, "sRGB", 1024, 683),
            SyntheticPreview::new(2, ExifOrientation::Rotate90Cw, "AdobeRGB", 900, 600),
            SyntheticPreview::new(4, ExifOrientation::Normal, "sRGB", 640, 427),
        ],
    )?;
    Ok(OfflineFixture {
        catalog,
        volume,
        offline_root,
        offline_files: OFFLINE_FILES
            .iter()
            .map(|file| (*file).to_owned())
            .collect(),
        local_root,
        gone_root,
    })
}
