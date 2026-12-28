//! Lightroom's own previews of a catalog's images (#185, phase 2): the
//! reference for what an image looked like in Lightroom.
//!
//! The layout was learned from the files themselves (see
//! `docs/legal/technology-register.md`). Beside `<name>.lrcat` lies
//! `<name> Previews.lrdata`, a folder with:
//!
//! - `previews.db`, an SQLite index. `ImageCacheEntry` maps an image (the
//!   catalog's `Adobe_images.id_local`) to a preview `uuid` and `digest`,
//!   and records the image's orientation as two letters; `Pyramid` gives
//!   the preview's colour profile and quality; `PyramidLevel` its sizes.
//! - per preview, in folder `<U>/<UUUU>/` (`U…` the uuid's first
//!   characters), one of two layouts:
//!   - `<uuid>-<digest>.lrprev`: a sequence of sections, each a 32-byte
//!     header (`AgHg`, a big-endian `u16` header length, two flag bytes,
//!     `u64` data length, `u64` padding length, and a NUL-padded name)
//!     followed by its data and padding. Section `header` is a Lua-like
//!     text table describing the pyramid; sections `level_1`…`level_N` are
//!     baseline JPEGs, each twice the size of the one before, without ICC
//!     profiles: their colour space is the header's `colorProfile`.
//!   - `<uuid>-<digest>_<long edge>`, one plain baseline JPEG per level
//!     (named by `PyramidLevel.longDimension`), as recent Lightroom Classic
//!     versions write them. Their colour space is `Pyramid.colorProfile`
//!     (some also embed it as an ICC profile).
//!
//!   Either way the levels show Lightroom's crop and develop, in the
//!   original's stored (sensor) orientation.
//!
//! Everything is opened read-only: `previews.db` through SQLite's immutable
//! URI (no lock, journal or WAL), the `.lrprev` files with plain reads.

use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use image::{ImageFormat, RgbImage};
use moxcms::{ColorProfile, Layout, TransformOptions};
use raw_loader::ExifOrientation;
use rusqlite::{Connection, OpenFlags, OptionalExtension};

use crate::catalog::read_only_uri;

/// The previews folder Lightroom keeps beside `catalog`.
pub fn previews_beside(catalog: &Path) -> PathBuf {
    let stem = catalog
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    catalog.with_file_name(format!("{stem} Previews.lrdata"))
}

/// Why previews could not be read.
#[derive(Debug)]
pub enum PreviewsError {
    Cancelled,
    /// The folder or its `previews.db` does not exist.
    NotFound(PathBuf),
    /// The folder is not one this version understands.
    NotPreviews(String),
    Sqlite(rusqlite::Error),
}

impl fmt::Display for PreviewsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => write!(formatter, "Reading previews cancelled"),
            Self::NotFound(path) => write!(formatter, "{} not found", path.display()),
            Self::NotPreviews(reason) => {
                write!(formatter, "not a Lightroom previews folder: {reason}")
            }
            Self::Sqlite(error) => write!(formatter, "previews.db: {error}"),
        }
    }
}

impl std::error::Error for PreviewsError {}

impl From<rusqlite::Error> for PreviewsError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

/// One image's preview as `previews.db` records it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewEntry {
    /// The catalog's image id (`Adobe_images.id_local`).
    pub image_id: i64,
    pub uuid: String,
    pub digest: String,
    /// The image's orientation as Lightroom's two-letter code (`AB` is
    /// upright).
    pub orientation: Option<String>,
    /// `thumbnail`, `standard`, `final`, `full`, … (Lightroom's names).
    pub quality: Option<String>,
    pub color_profile: Option<String>,
    /// The long edge of the largest level `previews.db` lists.
    pub long_edge: Option<u32>,
}

impl PreviewEntry {
    /// The folder inside the previews folder that holds the preview's
    /// files, or `None` when the uuid or digest could name anything else.
    pub fn relative_dir(&self) -> Option<PathBuf> {
        let safe = |text: &str| {
            !text.is_empty()
                && text
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        };
        if !safe(&self.uuid) || !safe(&self.digest) || self.uuid.len() < 4 {
            return None;
        }
        Some(PathBuf::from(&self.uuid[..1]).join(&self.uuid[..4]))
    }

    /// `<uuid>-<digest>`, the start of every file name of the preview.
    pub fn stem(&self) -> String {
        format!("{}-{}", self.uuid, self.digest)
    }

    /// The `.lrprev` file's path inside the previews folder (see
    /// [`Self::relative_dir`]).
    pub fn relative_path(&self) -> Option<PathBuf> {
        self.relative_dir()
            .map(|dir| dir.join(format!("{}.lrprev", self.stem())))
    }

    /// The preview's files under `folder` in either layout, or `None` when
    /// there are none (or the name is unsafe). Only reads the directory.
    pub fn locate(&self, folder: &Path) -> Option<PreviewSource> {
        let dir = folder.join(self.relative_dir()?);
        let pyramid = dir.join(format!("{}.lrprev", self.stem()));
        if pyramid.is_file() {
            return Some(PreviewSource::Pyramid(pyramid));
        }
        let prefix = format!("{}_", self.stem());
        let mut levels: Vec<(u32, PathBuf)> = std::fs::read_dir(&dir)
            .ok()?
            .filter_map(Result::ok)
            .filter_map(|item| {
                let name = item.file_name();
                let edge = name.to_str()?.strip_prefix(&prefix)?;
                if edge.is_empty() || !edge.bytes().all(|byte| byte.is_ascii_digit()) {
                    return None;
                }
                let edge = edge.parse().ok().filter(|edge| *edge > 0)?;
                item.file_type()
                    .ok()
                    .filter(std::fs::FileType::is_file)
                    .map(|_| (edge, item.path()))
            })
            .collect();
        levels.sort();
        (!levels.is_empty()).then_some(PreviewSource::Levels(levels))
    }

    /// The orientation to apply to the stored-orientation levels.
    pub fn exif_orientation(&self) -> ExifOrientation {
        orientation_from_code(self.orientation.as_deref())
    }
}

/// Lightroom's two-letter orientation code as an EXIF orientation. The
/// letters name display corners (`A` top left, `B` top right, `C` bottom
/// right, `D` bottom left): where the stored image's top-left and top-right
/// corners end up. Unknown codes are upright.
pub fn orientation_from_code(code: Option<&str>) -> ExifOrientation {
    let exif = match code.map(str::trim) {
        Some("BA") => 2,
        Some("CD") => 3,
        Some("DC") => 4,
        Some("AD") => 5,
        Some("BC") => 6,
        Some("CB") => 7,
        Some("DA") => 8,
        _ => 1,
    };
    ExifOrientation::from_exif(exif)
}

/// The inverse of [`orientation_from_code`].
pub fn orientation_code(orientation: ExifOrientation) -> &'static str {
    match orientation {
        ExifOrientation::Normal => "AB",
        ExifOrientation::MirrorHorizontal => "BA",
        ExifOrientation::Rotate180 => "CD",
        ExifOrientation::MirrorVertical => "DC",
        ExifOrientation::Transpose => "AD",
        ExifOrientation::Rotate90Cw => "BC",
        ExifOrientation::Transverse => "CB",
        ExifOrientation::Rotate270Cw => "DA",
    }
}

/// Where a preview's levels are (see the module documentation).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewSource {
    /// One `.lrprev` holding every level.
    Pyramid(PathBuf),
    /// One JPEG per level as `(long edge, path)`, smallest first.
    Levels(Vec<(u32, PathBuf)>),
}

impl PreviewSource {
    /// The file to name in messages: the `.lrprev` or the largest level.
    pub fn path(&self) -> &Path {
        match self {
            Self::Pyramid(path) => path,
            Self::Levels(levels) => levels
                .last()
                .map(|(_, path)| path.as_path())
                .unwrap_or(Path::new("")),
        }
    }

    /// The level to show at `long_edge` of `(long edge, …)` pairs, smallest
    /// first: the smallest at least that large, else the largest. Returns
    /// its index.
    fn choose(edges: impl Iterator<Item = Option<u32>> + Clone, long_edge: u32) -> Option<usize> {
        let count = edges.clone().count();
        edges
            .enumerate()
            .find(|(_, edge)| edge.is_some_and(|edge| edge >= long_edge))
            .map(|(index, _)| index)
            .or_else(|| count.checked_sub(1))
    }
}

const REQUIRED_TABLES: [&str; 3] = ["ImageCacheEntry", "Pyramid", "PyramidLevel"];

/// A previews folder opened read-only.
pub struct Previews {
    folder: PathBuf,
    connection: Connection,
    /// `StoreInfo.version`.
    pub version: Option<String>,
}

impl fmt::Debug for Previews {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Previews")
            .field("folder", &self.folder)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

const ENTRY_QUERY: &str = "
    SELECT e.imageId, e.uuid, e.digest, e.orientation, p.quality, p.colorProfile,
           (SELECT MAX(l.longDimension) FROM PyramidLevel l
             WHERE l.uuid = e.uuid AND l.digest = e.digest)
    FROM ImageCacheEntry e
    LEFT JOIN Pyramid p ON p.uuid = e.uuid AND p.digest = e.digest";

impl Previews {
    /// Opens `folder` (a `… Previews.lrdata`) without writing anything.
    pub fn open(folder: &Path) -> Result<Self, PreviewsError> {
        let database = folder.join("previews.db");
        if !database.is_file() {
            return Err(PreviewsError::NotFound(folder.to_path_buf()));
        }
        let absolute = std::path::absolute(&database)
            .map_err(|error| PreviewsError::NotPreviews(error.to_string()))?;
        let connection = Connection::open_with_flags(
            read_only_uri(&absolute),
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_URI
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        connection.pragma_update(None, "query_only", true)?;
        let tables: Vec<String> = connection
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
            .and_then(|mut statement| {
                statement
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect()
            })
            .map_err(|error| match error {
                rusqlite::Error::SqliteFailure(failure, _)
                    if failure.code == rusqlite::ErrorCode::NotADatabase =>
                {
                    PreviewsError::NotPreviews("previews.db is not an SQLite database".to_owned())
                }
                error => PreviewsError::Sqlite(error),
            })?;
        if let Some(missing) = REQUIRED_TABLES
            .iter()
            .find(|table| !tables.iter().any(|name| name == *table))
        {
            return Err(PreviewsError::NotPreviews(format!("no {missing} table")));
        }
        let version = if tables.iter().any(|name| name == "StoreInfo") {
            connection
                .query_row("SELECT version FROM StoreInfo LIMIT 1", [], |row| {
                    row.get_ref(0).map(text_of)
                })
                .optional()?
                .flatten()
        } else {
            None
        };
        Ok(Self {
            folder: folder.to_path_buf(),
            connection,
            version,
        })
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// `entry`'s files, in either layout.
    pub fn locate(&self, entry: &PreviewEntry) -> Option<PreviewSource> {
        entry.locate(&self.folder)
    }

    /// Image `image_id`'s preview, if Lightroom recorded one.
    pub fn entry(&self, image_id: i64) -> Result<Option<PreviewEntry>, PreviewsError> {
        // `imageId` is stored as a real; compare numerically.
        let mut statement = self
            .connection
            .prepare_cached(&format!("{ENTRY_QUERY} WHERE e.imageId = ?1 LIMIT 1"))?;
        Ok(statement
            .query_row([image_id as f64], entry_from_row)
            .optional()?
            .flatten())
    }

    /// Every recorded preview by image id.
    pub fn entries(&self) -> Result<HashMap<i64, PreviewEntry>, PreviewsError> {
        Ok(self
            .entries_observed(None)?
            .into_iter()
            .map(|entry| (entry.image_id, entry))
            .collect())
    }

    /// Every recorded preview, by image id, one per image (the last
    /// listed, as with a map).
    fn entries_observed(
        &self,
        progress: Option<&crate::ReadObserver<'_>>,
    ) -> Result<Vec<PreviewEntry>, PreviewsError> {
        let mut statement = self.connection.prepare(ENTRY_QUERY)?;
        let mut entries = Vec::new();
        for entry in statement.query_map([], entry_from_row)? {
            if let Some(progress) = progress {
                progress
                    .advance(None)
                    .map_err(|_| PreviewsError::Cancelled)?;
            }
            if let Some(entry) = entry? {
                entries.push(entry);
            }
        }
        Ok(by_image_id(entries))
    }
}

/// `entries` sorted by image id, one per image: the last listed, as a map
/// would keep.
fn by_image_id(mut entries: Vec<PreviewEntry>) -> Vec<PreviewEntry> {
    // A stable sort keeps each image's entries in the order listed.
    entries.sort_by_key(|entry| entry.image_id);
    entries.dedup_by(|later, kept| {
        let same = later.image_id == kept.image_id;
        if same {
            std::mem::swap(later, kept);
        }
        same
    });
    entries.shrink_to_fit();
    entries
}

fn entry_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<PreviewEntry>> {
    let image_id = match row.get_ref(0)? {
        rusqlite::types::ValueRef::Integer(id) => id,
        rusqlite::types::ValueRef::Real(id) if id.fract() == 0.0 => id as i64,
        _ => return Ok(None),
    };
    let (Some(uuid), Some(digest)) = (text_of(row.get_ref(1)?), text_of(row.get_ref(2)?)) else {
        return Ok(None);
    };
    let long_edge = match row.get_ref(6)? {
        rusqlite::types::ValueRef::Integer(value) => u32::try_from(value).ok(),
        rusqlite::types::ValueRef::Real(value) if value >= 0.0 => Some(value as u32),
        _ => None,
    };
    Ok(Some(PreviewEntry {
        image_id,
        uuid,
        digest,
        orientation: text_of(row.get_ref(3)?),
        quality: text_of(row.get_ref(4)?),
        color_profile: text_of(row.get_ref(5)?),
        long_edge,
    }))
}

fn text_of(value: rusqlite::types::ValueRef<'_>) -> Option<String> {
    match value {
        rusqlite::types::ValueRef::Text(text) => {
            Some(String::from_utf8_lossy(text).trim().to_owned()).filter(|text| !text.is_empty())
        }
        rusqlite::types::ValueRef::Integer(value) => Some(value.to_string()),
        rusqlite::types::ValueRef::Real(value) => Some(value.to_string()),
        _ => None,
    }
}

/// A matched image's preview in the dry run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewState {
    Available,
    /// Lightroom never rendered one (or its previews were not found).
    NotRendered,
    /// `previews.db` lists one whose file is gone.
    FileMissing,
}

/// A catalog's previews as the dry run sees them: read once with the
/// catalog.
#[derive(Clone, Debug, Default)]
pub struct PreviewIndex {
    /// Where Lightroom keeps them (see [`previews_beside`]).
    pub folder: PathBuf,
    /// Whether `previews.db` was found and read.
    pub found: bool,
    /// Why it could not be read, when it exists.
    pub problem: Option<String>,
    pub version: Option<String>,
    /// Sorted by image id: an archive's previews are many, and a map would
    /// keep a quarter or more of its room empty.
    entries: Vec<PreviewEntry>,
}

impl PreviewIndex {
    /// Reads the previews beside `catalog`; never fails (a problem is
    /// recorded instead).
    pub fn read(catalog: &Path) -> Self {
        // This observer cannot be cancelled.
        Self::read_observed(
            catalog,
            &crate::ReadObserver::new(&std::sync::atomic::AtomicBool::new(false), &|_| {}),
        )
        .expect("an uncancellable preview read")
    }

    pub fn read_observed(
        catalog: &Path,
        progress: &crate::ReadObserver<'_>,
    ) -> Result<Self, crate::ReadError> {
        progress.start("Indexing Lightroom's previews", None)?;
        let folder = previews_beside(catalog);
        let opened = Previews::open(&folder).and_then(|previews| {
            let entries = previews.entries_observed(Some(progress))?;
            Ok((previews.version.clone(), entries))
        });
        progress.check()?;
        Ok(match opened {
            Ok((version, entries)) => Self {
                folder,
                found: true,
                problem: None,
                version,
                entries,
            },
            Err(PreviewsError::NotFound(_)) => Self {
                folder,
                ..Self::default()
            },
            Err(error) => Self {
                folder,
                problem: Some(error.to_string()),
                ..Self::default()
            },
        })
    }

    /// The previews `previews.db` lists.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entry(&self, image_id: i64) -> Option<&PreviewEntry> {
        self.entries
            .binary_search_by_key(&image_id, |entry| entry.image_id)
            .ok()
            .map(|at| &self.entries[at])
    }

    /// Image `image_id`'s preview state; checks that its files exist.
    pub fn state(&self, image_id: i64) -> PreviewState {
        let Some(entry) = self.entry(image_id) else {
            return PreviewState::NotRendered;
        };
        if entry.relative_dir().is_none() {
            return PreviewState::NotRendered;
        }
        if entry.locate(&self.folder).is_some() {
            PreviewState::Available
        } else {
            PreviewState::FileMissing
        }
    }
}

/// Why a preview file could not be used.
#[derive(Debug)]
pub enum ExtractError {
    /// The file does not exist (Lightroom lists a preview it no longer has).
    Missing(PathBuf),
    Io(io::Error),
    /// The file is not a preview this version understands.
    Format(String),
}

impl fmt::Display for ExtractError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(path) => write!(formatter, "{} is missing", path.display()),
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Format(reason) => write!(formatter, "unreadable preview: {reason}"),
        }
    }
}

impl std::error::Error for ExtractError {}

impl From<io::Error> for ExtractError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// The `header` section of a `.lrprev`, as far as it is used.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PyramidHeader {
    pub color_profile: Option<String>,
    pub quality: Option<String>,
    pub uuid: Option<String>,
    /// `(width, height)` of each level, smallest first, stored orientation.
    pub levels: Vec<(u32, u32)>,
}

impl PyramidHeader {
    /// Reads the Lua-like `pyramid = { … }` text. Only plain `key = value,`
    /// lines are looked at; `height`/`width` pairs are the levels in order.
    pub fn parse(text: &str) -> Self {
        let mut header = Self::default();
        let mut pending: (Option<u32>, Option<u32>) = (None, None);
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let value = value.trim().trim_end_matches(',').trim();
            let quoted = || {
                value
                    .strip_prefix('"')
                    .and_then(|value| value.strip_suffix('"'))
                    .map(str::to_owned)
            };
            match key {
                "colorProfile" => header.color_profile = quoted(),
                "quality" => header.quality = quoted(),
                "uuid" => header.uuid = quoted(),
                "width" => pending.0 = value.parse().ok(),
                "height" => pending.1 = value.parse().ok(),
                _ => {}
            }
            if let (Some(width), Some(height)) = pending {
                header.levels.push((width, height));
                pending = (None, None);
            }
        }
        header
    }
}

/// A section of a `.lrprev` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    /// Where its data starts in the file.
    pub offset: u64,
    pub length: u64,
}

const MAGIC: &[u8; 4] = b"AgHg";
const MAX_SECTIONS: usize = 64;
const MAX_HEADER_BYTES: u64 = 1 << 20;
const MAX_LEVEL_BYTES: u64 = 256 << 20;

/// A `.lrprev`'s sections and parsed header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewFile {
    pub header: PyramidHeader,
    pub sections: Vec<Section>,
    pub byte_size: u64,
}

impl PreviewFile {
    /// Reads the section table (seeking past the levels) and the header.
    pub fn read(file: &mut File) -> Result<Self, ExtractError> {
        let byte_size = file.metadata()?.len();
        let mut sections = Vec::new();
        let mut header = None;
        let mut position = 0_u64;
        while position < byte_size {
            if sections.len() == MAX_SECTIONS {
                return Err(ExtractError::Format("too many sections".to_owned()));
            }
            file.seek(SeekFrom::Start(position))?;
            let mut bytes = [0_u8; 32];
            file.read_exact(&mut bytes)
                .map_err(|_| ExtractError::Format("truncated section header".to_owned()))?;
            if &bytes[..4] != MAGIC {
                return Err(ExtractError::Format("no AgHg section marker".to_owned()));
            }
            let header_length = u64::from(u16::from_be_bytes([bytes[4], bytes[5]]));
            let length = u64::from_be_bytes(bytes[8..16].try_into().expect("8 bytes"));
            let padding = u64::from_be_bytes(bytes[16..24].try_into().expect("8 bytes"));
            if header_length < 32 {
                return Err(ExtractError::Format("short section header".to_owned()));
            }
            let name_end = bytes[24..32]
                .iter()
                .position(|byte| *byte == 0)
                .unwrap_or(8);
            let name = String::from_utf8_lossy(&bytes[24..24 + name_end]).into_owned();
            let offset = position + header_length;
            let end = offset
                .checked_add(length)
                .filter(|end| *end <= byte_size)
                .ok_or_else(|| ExtractError::Format(format!("section {name} runs past the end")))?;
            if name == "header" {
                if length > MAX_HEADER_BYTES {
                    return Err(ExtractError::Format("oversized header".to_owned()));
                }
                let mut text = vec![0_u8; length as usize];
                file.seek(SeekFrom::Start(offset))?;
                file.read_exact(&mut text)?;
                header = Some(PyramidHeader::parse(&String::from_utf8_lossy(&text)));
            }
            sections.push(Section {
                name,
                offset,
                length,
            });
            position = end.saturating_add(padding);
        }
        Ok(Self {
            header: header.unwrap_or_default(),
            sections,
            byte_size,
        })
    }

    /// The `level_N` sections as `(N, section)`, smallest first.
    pub fn levels(&self) -> Vec<(u32, &Section)> {
        let mut levels: Vec<(u32, &Section)> = self
            .sections
            .iter()
            .filter_map(|section| {
                section
                    .name
                    .strip_prefix("level_")
                    .and_then(|level| level.parse().ok())
                    .map(|level| (level, section))
            })
            .collect();
        levels.sort_by_key(|(level, _)| *level);
        levels
    }

    /// The level to show at `long_edge`: the smallest at least that large,
    /// else the largest. Sizes come from the header (stored orientation).
    pub fn choose_level(&self, long_edge: u32) -> Option<(u32, &Section)> {
        let levels = self.levels();
        let size = |level: u32| {
            self.header
                .levels
                .get(level.checked_sub(1)? as usize)
                .map(|(width, height)| (*width).max(*height))
        };
        let index = PreviewSource::choose(levels.iter().map(|(level, _)| size(*level)), long_edge)?;
        levels.get(index).copied()
    }
}

/// A preview read out of Lightroom's files, ready to show.
#[derive(Clone, Debug)]
pub struct Extracted {
    /// sRGB, display orientation, long edge at most the requested one.
    pub image: RgbImage,
    /// The level used (`level_N`, or the N-th smallest file, from 1) and
    /// its stored size.
    pub level: u32,
    pub level_size: (u32, u32),
    pub quality: Option<String>,
    /// The profile the JPEG was in (converted to sRGB).
    pub color_profile: String,
    pub orientation: ExifOrientation,
    pub file_bytes: u64,
    pub elapsed: Duration,
}

/// Lightroom's colour profile names this version converts; anything else
/// is taken as sRGB.
fn profile(name: &str) -> Option<ColorProfile> {
    match name
        .to_ascii_lowercase()
        .replace([' ', '-', '_'], "")
        .as_str()
    {
        "adobergb" | "adobergb1998" => Some(ColorProfile::new_adobe_rgb()),
        "displayp3" | "p3" => Some(ColorProfile::new_display_p3()),
        "prophotorgb" | "prophoto" | "melissargb" => Some(ColorProfile::new_pro_photo_rgb()),
        _ => None,
    }
}

/// Converts 8-bit RGB pixels in Lightroom profile `name` to sRGB in place.
pub fn to_srgb(image: &mut RgbImage, name: &str) -> Result<(), ExtractError> {
    let Some(source) = profile(name) else {
        return Ok(());
    };
    let transform = source
        .create_transform_8bit(
            Layout::Rgb,
            &ColorProfile::new_srgb(),
            Layout::Rgb,
            TransformOptions::default(),
        )
        .map_err(|error| ExtractError::Format(format!("colour transform: {error:?}")))?;
    let source = image.as_raw().clone();
    transform
        .transform(&source, image.as_mut())
        .map_err(|error| ExtractError::Format(format!("colour transform: {error:?}")))
}

/// Reads `source`, decodes the level for `long_edge`, converts it to sRGB
/// (from the `.lrprev` header's profile, else `fallback_profile`, the
/// `Pyramid` table's, else sRGB), scales it to at most `long_edge` and
/// applies `orientation`. Only reads the files.
pub fn extract(
    source: &PreviewSource,
    orientation: ExifOrientation,
    fallback_profile: Option<&str>,
    long_edge: u32,
) -> Result<Extracted, ExtractError> {
    let started = Instant::now();
    let open = |path: &Path| match File::open(path) {
        Ok(file) => Ok(file),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Err(ExtractError::Missing(path.to_path_buf()))
        }
        Err(error) => Err(ExtractError::from(error)),
    };
    let (level, bytes, header, file_bytes) = match source {
        PreviewSource::Pyramid(path) => {
            let mut file = open(path)?;
            let preview = PreviewFile::read(&mut file)?;
            let (level, section) = preview
                .choose_level(long_edge)
                .ok_or_else(|| ExtractError::Format("no levels".to_owned()))?;
            if section.length > MAX_LEVEL_BYTES {
                return Err(ExtractError::Format("oversized level".to_owned()));
            }
            let mut bytes = vec![0_u8; section.length as usize];
            file.seek(SeekFrom::Start(section.offset))?;
            file.read_exact(&mut bytes)?;
            (level, bytes, preview.header, preview.byte_size)
        }
        PreviewSource::Levels(levels) => {
            let index =
                PreviewSource::choose(levels.iter().map(|(edge, _)| Some(*edge)), long_edge)
                    .ok_or_else(|| ExtractError::Format("no levels".to_owned()))?;
            let path = &levels[index].1;
            let file = open(path)?;
            let length = file.metadata()?.len();
            if length > MAX_LEVEL_BYTES {
                return Err(ExtractError::Format("oversized level".to_owned()));
            }
            let mut bytes = Vec::with_capacity(length as usize);
            file.take(MAX_LEVEL_BYTES).read_to_end(&mut bytes)?;
            (index as u32 + 1, bytes, PyramidHeader::default(), length)
        }
    };
    let decoded = image::load_from_memory_with_format(&bytes, ImageFormat::Jpeg)
        .map_err(|error| ExtractError::Format(format!("level {level}: {error}")))?
        .into_rgb8();
    drop(bytes);
    let level_size = decoded.dimensions();
    let (width, height) = level_size;
    let scale = f64::from(long_edge.max(1)) / f64::from(width.max(height).max(1));
    let mut scaled = if scale < 1.0 {
        let target_width = ((f64::from(width) * scale).round() as u32).max(1);
        let target_height = ((f64::from(height) * scale).round() as u32).max(1);
        image::imageops::thumbnail(&decoded, target_width, target_height)
    } else {
        decoded
    };
    let color_profile = header
        .color_profile
        .clone()
        .or_else(|| fallback_profile.map(str::to_owned))
        .unwrap_or_else(|| "sRGB".to_owned());
    to_srgb(&mut scaled, &color_profile)?;
    let image = library_index::orient(&scaled, orientation);
    Ok(Extracted {
        image,
        level,
        level_size,
        quality: header.quality,
        color_profile,
        orientation,
        file_bytes,
        elapsed: started.elapsed(),
    })
}

/// Writes a `.lrprev` with the given levels (JPEG bytes, smallest first)
/// in the layout above; for tests and the synthetic fixture.
pub fn write_lrprev(
    path: &Path,
    uuid: &str,
    digest: &str,
    color_profile: &str,
    quality: &str,
    levels: &[(u32, u32, Vec<u8>)],
) -> io::Result<()> {
    let mut text = String::from("pyramid = {\n");
    text.push_str(&format!("\tcolorProfile = \"{color_profile}\",\n"));
    if let Some((width, height, _)) = levels.last() {
        text.push_str(&format!(
            "\tcroppedHeight = {height},\n\tcroppedWidth = {width},\n"
        ));
    }
    text.push_str(&format!(
        "\tdigest = \"{digest}\",\n\tformatVersion = 3,\n\tlevels = {{\n"
    ));
    for (width, height, _) in levels {
        text.push_str(&format!(
            "\t\t{{\n\t\t\theight = {height},\n\t\t\twidth = {width},\n\t\t}},\n"
        ));
    }
    text.push_str(&format!(
        "\t}},\n\tquality = \"{quality}\",\n\tuuid = \"{uuid}\",\n}}\n"
    ));
    let mut bytes = Vec::new();
    let mut section = |name: &str, flags: [u8; 2], data: &[u8]| {
        let padding = (16 - data.len() % 16) % 16;
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&32_u16.to_be_bytes());
        bytes.extend_from_slice(&flags);
        bytes.extend_from_slice(&(data.len() as u64).to_be_bytes());
        bytes.extend_from_slice(&(padding as u64).to_be_bytes());
        let mut name_bytes = [0_u8; 8];
        name_bytes[..name.len().min(8)].copy_from_slice(&name.as_bytes()[..name.len().min(8)]);
        bytes.extend_from_slice(&name_bytes);
        bytes.extend_from_slice(data);
        bytes.extend(std::iter::repeat_n(0_u8, padding));
    };
    section("header", [0, 0], text.as_bytes());
    for (index, (_, _, jpeg)) in levels.iter().enumerate() {
        section(&format!("level_{}", index + 1), [1, 0], jpeg);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_previews_folder_sits_beside_the_catalog() {
        assert_eq!(
            previews_beside(Path::new("/x/LR v13.lrcat")),
            PathBuf::from("/x/LR v13 Previews.lrdata")
        );
    }

    #[test]
    fn orientation_codes_round_trip() {
        for exif in 1..=8 {
            let orientation = ExifOrientation::from_exif(exif);
            assert_eq!(
                orientation_from_code(Some(orientation_code(orientation))),
                orientation
            );
        }
        assert_eq!(
            orientation_from_code(Some("BC")),
            ExifOrientation::Rotate90Cw
        );
        assert_eq!(
            orientation_from_code(Some("DA")),
            ExifOrientation::Rotate270Cw
        );
        assert_eq!(orientation_from_code(Some("??")), ExifOrientation::Normal);
        assert_eq!(orientation_from_code(None), ExifOrientation::Normal);
    }

    #[test]
    fn the_index_finds_each_image_and_keeps_the_last_entry_listed() {
        let entry = |image_id, digest: &str| PreviewEntry {
            image_id,
            uuid: format!("U{image_id}"),
            digest: digest.to_owned(),
            orientation: None,
            quality: None,
            color_profile: None,
            long_edge: None,
        };
        let index = PreviewIndex {
            entries: by_image_id(vec![
                entry(9, "a"),
                entry(2, "a"),
                entry(9, "b"),
                entry(5, "a"),
                entry(9, "c"),
            ]),
            ..PreviewIndex::default()
        };
        assert_eq!(index.len(), 3);
        let digest = |image_id| index.entry(image_id).map(|entry| entry.digest.as_str());
        assert_eq!(digest(2), Some("a"));
        assert_eq!(digest(5), Some("a"));
        assert_eq!(digest(9), Some("c"));
        assert_eq!(digest(3), None);
    }

    #[test]
    fn a_hostile_uuid_names_no_file() {
        let entry = PreviewEntry {
            image_id: 1,
            uuid: "../../etc".to_owned(),
            digest: "00".to_owned(),
            orientation: None,
            quality: None,
            color_profile: None,
            long_edge: None,
        };
        assert_eq!(entry.relative_path(), None);
        let entry = PreviewEntry {
            uuid: "ABCD1234-0000".to_owned(),
            ..entry
        };
        assert_eq!(
            entry.relative_path(),
            Some(PathBuf::from("A/ABCD/ABCD1234-0000-00.lrprev"))
        );
    }

    #[test]
    fn a_preview_is_found_as_an_lrprev_or_as_one_file_per_level() {
        let folder = std::env::temp_dir().join(format!(
            "lysarkiv-lightroom-locate-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&folder);
        let entry = PreviewEntry {
            image_id: 1,
            uuid: "ABCD1234".to_owned(),
            digest: "00".to_owned(),
            orientation: None,
            quality: None,
            color_profile: None,
            long_edge: None,
        };
        let dir = folder.join("A/ABCD");
        std::fs::create_dir_all(dir.join("ABCD1234-00_99")).expect("dir");
        assert_eq!(entry.locate(&folder), None, "a folder is not a level");
        for name in [
            "ABCD1234-00_1440",
            "ABCD1234-00_320",
            "ABCD1234-00_",
            "ABCD1234-00_0",
            "ABCD1234-00_2880.tmp",
            "ABCD1234-01_720",
        ] {
            std::fs::write(dir.join(name), b"").expect("file");
        }
        assert_eq!(
            entry.locate(&folder),
            Some(PreviewSource::Levels(vec![
                (320, dir.join("ABCD1234-00_320")),
                (1440, dir.join("ABCD1234-00_1440")),
            ]))
        );
        std::fs::write(dir.join("ABCD1234-00.lrprev"), b"").expect("file");
        assert_eq!(
            entry.locate(&folder),
            Some(PreviewSource::Pyramid(dir.join("ABCD1234-00.lrprev")))
        );
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_level_is_the_smallest_large_enough_else_the_largest() {
        let edges = [Some(320), Some(1440), Some(2880)];
        assert_eq!(PreviewSource::choose(edges.into_iter(), 1000), Some(1));
        assert_eq!(PreviewSource::choose(edges.into_iter(), 1440), Some(1));
        assert_eq!(PreviewSource::choose(edges.into_iter(), 4000), Some(2));
        assert_eq!(PreviewSource::choose(std::iter::empty(), 4000), None);
    }

    #[test]
    fn the_header_lists_profile_quality_and_levels() {
        let header = PyramidHeader::parse(
            "pyramid = {\n\tcolorProfile = \"AdobeRGB\",\n\tcroppedHeight = 960,\n\tcroppedWidth = 1280,\n\
             \tlevels = {\n\t\t{\n\t\t\theight = 60,\n\t\t\twidth = 80,\n\t\t},\n\t\t{\n\t\t\theight = 120,\n\t\t\twidth = 160,\n\t\t},\n\t},\n\
             \tquality = \"final\",\n\tuuid = \"00FA\",\n}\n",
        );
        assert_eq!(header.color_profile.as_deref(), Some("AdobeRGB"));
        assert_eq!(header.quality.as_deref(), Some("final"));
        assert_eq!(header.uuid.as_deref(), Some("00FA"));
        assert_eq!(header.levels, vec![(80, 60), (160, 120)]);
    }

    #[test]
    fn adobe_rgb_green_is_more_saturated_than_srgb_can_show() {
        let mut image = RgbImage::from_pixel(1, 1, image::Rgb([0, 255, 0]));
        to_srgb(&mut image, "AdobeRGB").expect("convert");
        // Clipped to sRGB's gamut: full green, with no red to spare.
        let pixel = image.get_pixel(0, 0).0;
        assert!(pixel[1] >= 250 && pixel[0] <= 5, "{pixel:?}");
        let mut image = RgbImage::from_pixel(1, 1, image::Rgb([128, 64, 32]));
        to_srgb(&mut image, "AdobeRGB").expect("convert");
        let pixel = image.get_pixel(0, 0).0;
        assert!(
            pixel[0] > 128,
            "AdobeRGB orange is more saturated: {pixel:?}"
        );
        let mut image = RgbImage::from_pixel(1, 1, image::Rgb([128, 64, 32]));
        to_srgb(&mut image, "sRGB").expect("no-op");
        assert_eq!(image.get_pixel(0, 0).0, [128, 64, 32]);
    }
}
