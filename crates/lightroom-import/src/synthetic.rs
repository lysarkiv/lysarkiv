//! A small synthetic Lightroom catalog for tests and demos: just the tables
//! and columns this crate reads (see [`crate::catalog`]), with project-made
//! data. No Lightroom-written file is involved.

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, params};

/// What [`create`] made.
#[derive(Clone, Debug)]
pub struct Fixture {
    pub catalog: PathBuf,
    /// The on-disk root folder Lightroom recorded (canonical).
    pub root: PathBuf,
    /// Where the second root's photos really are: the folder to choose in
    /// place of [`Self::moved_root`].
    pub moved: PathBuf,
    /// The second root as Lightroom recorded it; it does not exist.
    pub moved_root: String,
}

const SCHEMA: &str = "
CREATE TABLE Adobe_variablesTable (id_local INTEGER PRIMARY KEY, id_global UNIQUE NOT NULL, name, type, value NOT NULL DEFAULT '');
CREATE TABLE AgLibraryRootFolder (id_local INTEGER PRIMARY KEY, id_global UNIQUE NOT NULL, absolutePath UNIQUE NOT NULL DEFAULT '', name NOT NULL DEFAULT '', relativePathFromCatalog);
CREATE TABLE AgLibraryFolder (id_local INTEGER PRIMARY KEY, id_global UNIQUE NOT NULL, parentId INTEGER, pathFromRoot NOT NULL DEFAULT '', rootFolder INTEGER NOT NULL DEFAULT 0);
CREATE TABLE AgLibraryFile (id_local INTEGER PRIMARY KEY, id_global UNIQUE NOT NULL, baseName NOT NULL DEFAULT '', extension NOT NULL DEFAULT '', folder INTEGER NOT NULL DEFAULT 0, originalFilename NOT NULL DEFAULT '');
CREATE TABLE Adobe_images (id_local INTEGER PRIMARY KEY, id_global UNIQUE NOT NULL, colorLabels NOT NULL DEFAULT '', copyName, masterImage INTEGER, pick NOT NULL DEFAULT 0, rating, rootFile INTEGER NOT NULL DEFAULT 0);
CREATE TABLE AgLibraryKeyword (id_local INTEGER PRIMARY KEY, id_global UNIQUE NOT NULL, lc_name, name, parent INTEGER);
CREATE TABLE AgLibraryKeywordImage (id_local INTEGER PRIMARY KEY, image INTEGER NOT NULL DEFAULT 0, tag INTEGER NOT NULL DEFAULT 0);
CREATE TABLE AgLibraryCollection (id_local INTEGER PRIMARY KEY, creationId NOT NULL DEFAULT '', name NOT NULL DEFAULT '', parent INTEGER, systemOnly NOT NULL DEFAULT '');
CREATE TABLE AgLibraryCollectionImage (id_local INTEGER PRIMARY KEY, collection INTEGER NOT NULL DEFAULT 0, image INTEGER NOT NULL DEFAULT 0);
CREATE TABLE AgLibraryIPTC (id_local INTEGER PRIMARY KEY, caption, copyright, image INTEGER NOT NULL DEFAULT 0);
CREATE TABLE AgInternedIptcCreator (id_local INTEGER PRIMARY KEY, searchIndex, value);
CREATE TABLE AgHarvestedIptcMetadata (id_local INTEGER PRIMARY KEY, image INTEGER, creatorRef INTEGER);
CREATE TABLE Adobe_AdditionalMetadata (id_local INTEGER PRIMARY KEY, id_global UNIQUE NOT NULL, image INTEGER, xmp NOT NULL DEFAULT '');
";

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
/// | 2 `2024/beach.raf` | on disk | rejected, label "Good to Use" (Green), keyword `Holiday` |
/// | 3 `2024/forest.pef` | on disk | 5★, label "Client A" (unmapped), caption |
/// | 4 `2024/gone.raf` | missing | 4★ |
/// | 5 `2024/scan.jpg` | on disk | unsupported format, 1★ |
/// | 6 virtual copy of 1 | — | Purple |
/// | 7 `2023/old.raf` | moved root | picked, 2★, Blue, title (plain-text XMP), caption |
///
/// plus a smart collection with no members.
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
        "/Volumes/PWL-Synthetic-Missing-{}/Photos/",
        std::process::id()
    );

    let connection = Connection::open(&catalog)?;
    connection.execute_batch(SCHEMA)?;
    for (id, name, value) in [
        (1, "Adobe_DBVersion", "1500000"),
        (2, "Adobe_storeProviderID", "PWL-SYNTHETIC-CATALOG"),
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
             (6, '00000000-0000-4000-8000-000000000006', 'Purple', 'Copy 1', 1, 0.0, NULL, 30),
             (7, '00000000-0000-4000-8000-000000000007', 'Blue', NULL, NULL, 1.0, 2.0, 35);
         INSERT INTO AgLibraryKeyword (id_local, id_global, lc_name, name, parent) VALUES
             (40, 'K40', NULL, NULL, NULL), (41, 'K41', 'places', 'Places', 40),
             (42, 'K42', 'denmark', 'Denmark', 41), (43, 'K43', 'copenhagen', 'Copenhagen', 42),
             (44, 'K44', 'holiday', 'Holiday', 40);
         INSERT INTO AgLibraryKeywordImage (image, tag) VALUES (1, 43), (1, 44), (2, 44), (6, 44);
         INSERT INTO AgLibraryCollection (id_local, creationId, name, parent, systemOnly) VALUES
             (50, 'com.adobe.ag.library.group', 'Trips', NULL, 0.0),
             (51, 'com.adobe.ag.library.collection', 'Copenhagen', 50, 0.0),
             (52, 'com.adobe.ag.library.collection', 'quick collection', NULL, 1.0),
             (53, 'com.adobe.ag.library.smart_collection', 'Five Stars', NULL, 0.0),
             (54, 'com.adobe.ag.print.unsaved', '', NULL, 1.0);
         INSERT INTO AgLibraryCollectionImage (collection, image) VALUES (51, 1), (52, 1), (51, 6);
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
    drop(connection);
    Ok(Fixture {
        catalog,
        root,
        moved,
        moved_root,
    })
}
