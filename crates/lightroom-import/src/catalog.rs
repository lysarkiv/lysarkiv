//! Reads a Lightroom Classic catalog (`.lrcat`, an SQLite database)
//! strictly read-only.
//!
//! The schema subset used here was learned clean-room, by inspecting the
//! SQLite schema and data of local catalog copies (see
//! `docs/legal/technology-register.md`). The tables and columns read:
//!
//! - `Adobe_images`: `id_local`, `id_global` (the image's UUID),
//!   `rootFile`, `masterImage` (set on virtual copies), `copyName`, `pick`
//!   (−1, 0 or 1), `rating` (stars or NULL), `colorLabels` (a label name).
//! - `AgLibraryFile` (`baseName`, `extension`, `folder`),
//!   `AgLibraryFolder` (`pathFromRoot`, `rootFolder`) and
//!   `AgLibraryRootFolder` (`absolutePath`, `name`): the original's path is
//!   `absolutePath + pathFromRoot + baseName + "." + extension`.
//! - `AgLibraryKeyword` (`name`, `parent`) and `AgLibraryKeywordImage`.
//! - `AgLibraryCollection` (`name`, `parent`, `creationId`, `systemOnly`)
//!   and `AgLibraryCollectionImage`.
//! - `AgLibraryIPTC` (`caption`, `copyright`), `AgHarvestedIptcMetadata`
//!   (`creatorRef`) with `AgInternedIptcCreator` (`value`).
//! - `Adobe_AdditionalMetadata.xmp`: the image's XMP packet (a 4-byte
//!   big-endian length and a zlib stream), read only for `dc:title`.
//! - `Adobe_variablesTable`: `Adobe_DBVersion`, `Adobe_storeProviderID`.
//!
//! The previews Lightroom keeps beside the catalog are read with it (see
//! [`crate::previews`]).

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, OptionalExtension};

use crate::previews::PreviewIndex;
use crate::xmp;

/// Why a catalog could not be read.
#[derive(Debug)]
pub enum ReadError {
    Io(std::io::Error),
    /// The file is not an SQLite database with Lightroom's tables.
    NotLightroom(String),
    Sqlite(rusqlite::Error),
}

impl fmt::Display for ReadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::NotLightroom(reason) => {
                write!(formatter, "Not a Lightroom Classic catalog ({reason})")
            }
            Self::Sqlite(error) => write!(formatter, "Could not read the catalog: {error}"),
        }
    }
}

impl std::error::Error for ReadError {}

impl From<rusqlite::Error> for ReadError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

/// A root folder as Lightroom recorded it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root {
    pub id: i64,
    pub name: String,
    /// With a trailing `/`, as Lightroom stores it.
    pub absolute_path: String,
}

/// One image (a master or a virtual copy) and its Lightroom metadata.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Image {
    pub id: i64,
    pub uuid: String,
    /// Index into [`Catalog::roots`].
    pub root: usize,
    /// Relative to the root: folder path plus file name.
    pub path_from_root: String,
    pub extension: String,
    /// The master's id when this is a virtual copy.
    pub master: Option<i64>,
    pub copy_name: Option<String>,
    /// −1 rejected, 0 none, 1 picked.
    pub pick: i8,
    /// 0 to 5.
    pub rating: u8,
    /// The label's name, as Lightroom stores it (empty for none).
    pub label: String,
    pub title: Option<String>,
    pub caption: Option<String>,
    pub creator: Option<String>,
    pub copyright: Option<String>,
    /// Each applied keyword's path from the top: `["Places", "Denmark"]`.
    pub keywords: Vec<Vec<String>>,
    /// Each collection's path, sets first: `"Trips/Copenhagen"`.
    pub collections: Vec<String>,
}

impl Image {
    pub fn is_virtual_copy(&self) -> bool {
        self.master.is_some()
    }

    /// The file name, as Lightroom recorded it.
    pub fn file_name(&self) -> &str {
        self.path_from_root
            .rsplit('/')
            .next()
            .unwrap_or(&self.path_from_root)
    }
}

/// Collection counts for the report.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CollectionCounts {
    /// Ordinary collections (including the Quick Collection).
    pub collections: u64,
    pub sets: u64,
    /// Smart collections are rules, not members: skipped.
    pub smart: u64,
    /// Print, slideshow, web and other output creations: skipped.
    pub other: u64,
}

/// A catalog's contents, read once.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    /// As given (the dialog shows it).
    pub path: PathBuf,
    /// `Adobe_storeProviderID`, when present.
    pub id: Option<String>,
    /// `Adobe_DBVersion`, e.g. `1500000`.
    pub version: Option<String>,
    pub roots: Vec<Root>,
    pub images: Vec<Image>,
    pub collections: CollectionCounts,
    /// Files beside the catalog that say Lightroom may have it open.
    pub warnings: Vec<String>,
    /// Lightroom's previews of the images (#185, phase 2).
    pub previews: PreviewIndex,
}

impl Catalog {
    /// Reads the catalog at `path` without writing anything: SQLite opens it
    /// read-only and `immutable`, so it takes no locks, never creates a
    /// journal, WAL or shared-memory file, and leaves Lightroom's
    /// `.lrcat.lock` alone.
    pub fn read(path: &Path) -> Result<Self, ReadError> {
        let metadata = std::fs::metadata(path).map_err(ReadError::Io)?;
        if !metadata.is_file() {
            return Err(ReadError::NotLightroom("not a file".to_owned()));
        }
        let connection = open_read_only(path).map_err(not_a_database)?;
        let mut catalog = read_tables(&connection).map_err(not_a_database)?;
        catalog.path = path.to_path_buf();
        catalog.warnings = open_warnings(path);
        catalog.previews = PreviewIndex::read(path);
        Ok(catalog)
    }
}

/// The SQLite URI for `path`: `file:` with the path percent-encoded, and
/// `immutable=1` (read-only, no locking, no change detection).
pub fn read_only_uri(path: &Path) -> String {
    let mut uri = String::from("file:");
    for byte in path.as_os_str().as_encoded_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                uri.push(char::from(*byte));
            }
            _ => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    uri.push_str("?immutable=1");
    uri
}

fn open_read_only(path: &Path) -> Result<Connection, ReadError> {
    let path = std::path::absolute(path).map_err(ReadError::Io)?;
    let connection = Connection::open_with_flags(
        read_only_uri(&path),
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    connection.pragma_update(None, "query_only", true)?;
    Ok(connection)
}

/// Lightroom's lock file, or a rollback journal or WAL beside the catalog,
/// means Lightroom may be running or did not close cleanly; the snapshot
/// read may then miss its latest changes.
fn open_warnings(path: &Path) -> Vec<String> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    let Some(name) = name else {
        return Vec::new();
    };
    [".lock", "-journal", "-wal"]
        .into_iter()
        .filter_map(|suffix| {
            let beside = path.with_file_name(format!("{name}{suffix}"));
            beside.exists().then(|| {
                format!(
                    "{} exists: Lightroom may have this catalog open. Its latest changes may be missing; the catalog is not touched.",
                    beside
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default()
                )
            })
        })
        .collect()
}

const REQUIRED_TABLES: [&str; 4] = [
    "Adobe_images",
    "AgLibraryFile",
    "AgLibraryFolder",
    "AgLibraryRootFolder",
];

fn tables(connection: &Connection) -> Result<Vec<String>, ReadError> {
    let mut statement =
        connection.prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?;
    let names = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<_, _>>()?;
    Ok(names)
}

fn not_a_database(error: ReadError) -> ReadError {
    match error {
        ReadError::Sqlite(rusqlite::Error::SqliteFailure(failure, _))
            if failure.code == rusqlite::ErrorCode::NotADatabase =>
        {
            ReadError::NotLightroom("not an SQLite database".to_owned())
        }
        error => error,
    }
}

fn read_tables(connection: &Connection) -> Result<Catalog, ReadError> {
    let tables = tables(connection)?;
    let has = |table: &str| tables.iter().any(|name| name == table);
    if let Some(missing) = REQUIRED_TABLES.iter().find(|table| !has(table)) {
        return Err(ReadError::NotLightroom(format!("no {missing} table")));
    }
    let variable = |name: &str| -> Result<Option<String>, ReadError> {
        if !has("Adobe_variablesTable") {
            return Ok(None);
        }
        Ok(connection
            .query_row(
                "SELECT value FROM Adobe_variablesTable WHERE name = ?1",
                [name],
                |row| text(row.get_ref(0)?),
            )
            .optional()?
            .flatten())
    };
    let mut catalog = Catalog {
        id: variable("Adobe_storeProviderID")?,
        version: variable("Adobe_DBVersion")?,
        ..Catalog::default()
    };

    let mut root_index = HashMap::new();
    {
        let mut statement = connection.prepare(
            "SELECT id_local, name, absolutePath FROM AgLibraryRootFolder ORDER BY absolutePath",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            root_index.insert(id, catalog.roots.len());
            catalog.roots.push(Root {
                id,
                name: text(row.get_ref(1)?)?.unwrap_or_default(),
                absolute_path: text(row.get_ref(2)?)?.unwrap_or_default(),
            });
        }
    }

    let mut image_index = HashMap::new();
    {
        let mut statement = connection.prepare(
            "SELECT i.id_local, i.id_global, i.masterImage, i.copyName, i.pick, i.rating,
                    i.colorLabels, f.baseName, f.extension, fo.pathFromRoot, fo.rootFolder
             FROM Adobe_images i
             JOIN AgLibraryFile f ON f.id_local = i.rootFile
             JOIN AgLibraryFolder fo ON fo.id_local = f.folder
             ORDER BY i.id_local",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let Some(&root) = root_index.get(&row.get::<_, i64>(10)?) else {
                continue;
            };
            let base = text(row.get_ref(7)?)?.unwrap_or_default();
            let extension = text(row.get_ref(8)?)?.unwrap_or_default();
            let folder = text(row.get_ref(9)?)?.unwrap_or_default();
            let file = if extension.is_empty() {
                base
            } else {
                format!("{base}.{extension}")
            };
            let id: i64 = row.get(0)?;
            image_index.insert(id, catalog.images.len());
            catalog.images.push(Image {
                id,
                uuid: text(row.get_ref(1)?)?.unwrap_or_default(),
                root,
                path_from_root: format!("{folder}{file}"),
                extension,
                master: row.get::<_, Option<i64>>(2)?,
                copy_name: text(row.get_ref(3)?)?.filter(|name| !name.is_empty()),
                pick: number(row.get_ref(4)?).map_or(0, |pick| {
                    if pick > 0.5 {
                        1
                    } else if pick < -0.5 {
                        -1
                    } else {
                        0
                    }
                }),
                rating: number(row.get_ref(5)?)
                    .map_or(0, |rating| rating.round().clamp(0.0, 5.0) as u8),
                label: text(row.get_ref(6)?)?.unwrap_or_default().trim().to_owned(),
                ..Image::default()
            });
        }
    }
    let image = |id: i64| image_index.get(&id).copied();

    if has("AgLibraryKeyword") && has("AgLibraryKeywordImage") {
        let mut keywords: HashMap<i64, (Option<String>, Option<i64>)> = HashMap::new();
        let mut statement =
            connection.prepare("SELECT id_local, name, parent FROM AgLibraryKeyword")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            keywords.insert(
                row.get(0)?,
                (text(row.get_ref(1)?)?, row.get::<_, Option<i64>>(2)?),
            );
        }
        let paths: HashMap<i64, Vec<String>> = keywords
            .keys()
            .map(|&id| (id, ancestry(id, &keywords)))
            .filter(|(_, path)| !path.is_empty())
            .collect();
        let mut statement =
            connection.prepare("SELECT image, tag FROM AgLibraryKeywordImage ORDER BY id_local")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            if let (Some(index), Some(path)) =
                (image(row.get(0)?), paths.get(&row.get::<_, i64>(1)?))
            {
                let keywords = &mut catalog.images[index].keywords;
                if !keywords.contains(path) {
                    keywords.push(path.clone());
                }
            }
        }
    }

    if has("AgLibraryCollection") && has("AgLibraryCollectionImage") {
        let mut collections: HashMap<i64, (Option<String>, Option<i64>)> = HashMap::new();
        let mut members = HashMap::new();
        let mut statement = connection.prepare(
            "SELECT id_local, name, parent, creationId, systemOnly FROM AgLibraryCollection",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let mut name = text(row.get_ref(1)?)?;
            let creation = text(row.get_ref(3)?)?.unwrap_or_default();
            let system = number(row.get_ref(4)?).is_some_and(|value| value != 0.0);
            collections.insert(id, (name.clone(), row.get::<_, Option<i64>>(2)?));
            match creation.as_str() {
                "com.adobe.ag.library.collection" => {
                    if system && name.as_deref() == Some("quick collection") {
                        name = Some("Quick Collection".to_owned());
                        collections.insert(id, (name.clone(), None));
                    }
                    catalog.collections.collections += 1;
                    members.insert(id, ());
                }
                "com.adobe.ag.library.group" => catalog.collections.sets += 1,
                "com.adobe.ag.library.smart_collection" => catalog.collections.smart += 1,
                _ if system => {}
                _ => catalog.collections.other += 1,
            }
        }
        let paths: HashMap<i64, String> = members
            .keys()
            .map(|&id| (id, ancestry(id, &collections).join("/")))
            .filter(|(_, path)| !path.is_empty())
            .collect();
        let mut statement = connection
            .prepare("SELECT image, collection FROM AgLibraryCollectionImage ORDER BY id_local")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            if let (Some(index), Some(path)) =
                (image(row.get(0)?), paths.get(&row.get::<_, i64>(1)?))
            {
                let collections = &mut catalog.images[index].collections;
                if !collections.contains(path) {
                    collections.push(path.clone());
                }
            }
        }
        for image in &mut catalog.images {
            image.collections.sort();
        }
    }

    if has("AgLibraryIPTC") {
        let mut statement =
            connection.prepare("SELECT image, caption, copyright FROM AgLibraryIPTC")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            if let Some(index) = image(row.get(0)?) {
                let image = &mut catalog.images[index];
                image.caption = non_empty(text(row.get_ref(1)?)?);
                image.copyright = non_empty(text(row.get_ref(2)?)?);
            }
        }
    }

    if has("AgHarvestedIptcMetadata") && has("AgInternedIptcCreator") {
        let mut statement = connection.prepare(
            "SELECT h.image, c.value FROM AgHarvestedIptcMetadata h
             JOIN AgInternedIptcCreator c ON c.id_local = h.creatorRef",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            if let Some(index) = image(row.get(0)?) {
                catalog.images[index].creator = non_empty(text(row.get_ref(1)?)?);
            }
        }
    }

    if has("Adobe_AdditionalMetadata") {
        let mut statement =
            connection.prepare("SELECT image, xmp FROM Adobe_AdditionalMetadata")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let Some(index) = image(row.get(0)?) else {
                continue;
            };
            let title = match row.get_ref(1)? {
                ValueRef::Blob(blob) => xmp::title(blob),
                ValueRef::Text(packet) => xmp::title_of_packet(packet),
                _ => None,
            };
            catalog.images[index].title = title;
        }
    }
    Ok(catalog)
}

/// The names from the top-most named ancestor down to `id`; Lightroom's
/// unnamed root keyword is left out. Stops at cycles.
fn ancestry(id: i64, nodes: &HashMap<i64, (Option<String>, Option<i64>)>) -> Vec<String> {
    let mut path = Vec::new();
    let mut next = Some(id);
    while let Some(id) = next {
        let Some((name, parent)) = nodes.get(&id) else {
            break;
        };
        if path.len() > 64 {
            return Vec::new();
        }
        if let Some(name) = name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            path.push(name.to_owned());
        }
        next = *parent;
    }
    path.reverse();
    path
}

fn text(value: ValueRef<'_>) -> rusqlite::Result<Option<String>> {
    Ok(match value {
        ValueRef::Null => None,
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            Some(String::from_utf8_lossy(bytes).into_owned())
        }
        ValueRef::Integer(value) => Some(value.to_string()),
        ValueRef::Real(value) => Some(value.to_string()),
    })
}

fn number(value: ValueRef<'_>) -> Option<f64> {
    match value {
        ValueRef::Integer(value) => Some(value as f64),
        ValueRef::Real(value) => Some(value).filter(|value| value.is_finite()),
        ValueRef::Text(text) => std::str::from_utf8(text).ok()?.trim().parse().ok(),
        _ => None,
    }
}

fn non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}
