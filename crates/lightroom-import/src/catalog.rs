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
//! - `AgLibraryKeyword` (`id_local`, `name`, `parent`, `includeOnExport`,
//!   `includeParents`, `includeSynonyms`; the root keyword has no name),
//!   `AgLibraryKeywordSynonym` (`keyword`, `name`) and
//!   `AgLibraryKeywordImage` (`image`, `tag`).
//! - `AgLibraryCollection` (`id_local`, `name`, `parent`, `creationId`,
//!   `systemOnly`) and `AgLibraryCollectionImage`; a smart collection's
//!   rules are `AgLibraryCollectionContent.content` where `owningModule`
//!   is `ag.library.smart_collection` (see [`SmartRule`]).
//! - `AgLibraryIPTC` (`caption`, `copyright`), `AgHarvestedIptcMetadata`
//!   (`creatorRef`) with `AgInternedIptcCreator` (`value`).
//! - `Adobe_AdditionalMetadata.xmp`: the image's XMP packet (a 4-byte
//!   big-endian length and a zlib stream), read only for `dc:title`.
//! - `Adobe_variablesTable`: `Adobe_DBVersion`, `Adobe_storeProviderID`.
//! - `Adobe_imageDevelopSettings` and `Adobe_images.orientation`, for
//!   develop settings: see [`crate::develop`].
//!
//! The previews Lightroom keeps beside the catalog are read with it (see
//! [`crate::previews`]).

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, OptionalExtension};

use crate::previews::PreviewIndex;
use crate::smart::{SmartGroup, smart_group};
use crate::xmp;

/// Why a catalog could not be read.
#[derive(Debug)]
pub enum ReadError {
    Cancelled,
    Io(std::io::Error),
    /// The file is not an SQLite database with Lightroom's tables.
    NotLightroom(String),
    Sqlite(rusqlite::Error),
}

impl fmt::Display for ReadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => write!(formatter, "Reading cancelled"),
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
    /// The applied keywords: indices into [`Catalog::keywords`].
    pub keywords: Vec<usize>,
    /// The collections it is in (the Quick Collection included): indices
    /// into [`Catalog::sets_and_collections`].
    pub collections: Vec<usize>,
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

/// Lightroom's export flags of a keyword.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportFlags {
    /// `includeOnExport`.
    pub export: bool,
    /// `includeParents`.
    pub parents: bool,
    /// `includeSynonyms`.
    pub synonyms: bool,
}

/// One named keyword of Lightroom's tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keyword {
    /// `id_local`.
    pub id: i64,
    /// Index of its named parent in [`Catalog::keywords`]; `None` at the
    /// top (under Lightroom's unnamed root).
    pub parent: Option<usize>,
    /// As Lightroom stores it, trimmed.
    pub name: String,
    pub synonyms: Vec<String>,
    /// `None` when the catalog has no flag columns.
    pub flags: Option<ExportFlags>,
    /// Images it is applied to (any image, imported or not).
    pub images: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollectionKind {
    Set,
    Collection,
    /// Lightroom's own Quick Collection.
    Quick,
    Smart,
}

/// A smart collection's rule, as stored: `rating >= 5`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SmartRule {
    pub criteria: String,
    pub operation: String,
    /// As written, quotes removed: `5`, `VIDEO`, `true`; empty when the
    /// operation takes none.
    pub value: String,
    /// The end of a range (`in`), as written; often empty.
    pub value2: String,
    /// `days`, `months`, … for date rules.
    pub units: String,
}

impl fmt::Display for SmartRule {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} {}", self.criteria, self.operation)?;
        if !self.value.is_empty() {
            write!(formatter, " {}", self.value)?;
        }
        if !self.value2.is_empty() {
            write!(formatter, " to {}", self.value2)?;
        }
        if !self.units.is_empty() {
            write!(formatter, " {}", self.units)?;
        }
        Ok(())
    }
}

/// One set, collection or smart collection of Lightroom's tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Collection {
    /// `id_local`.
    pub id: i64,
    /// Index of its set in [`Catalog::sets_and_collections`].
    pub parent: Option<usize>,
    pub name: String,
    pub kind: CollectionKind,
    /// A smart collection's rules, in order, those in groups included.
    pub rules: Vec<SmartRule>,
    /// A smart collection's rules as stored, with their grouping; `None`
    /// for other kinds, or when the stored rules could not be read.
    pub smart: Option<SmartGroup>,
    /// Images in it (any image, imported or not).
    pub images: u64,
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
    /// The keyword tree, parents before children.
    pub keywords: Vec<Keyword>,
    /// Sets, collections, the Quick Collection and smart collections,
    /// parents before children.
    pub sets_and_collections: Vec<Collection>,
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
        Self::read_observed(
            path,
            &crate::ReadObserver::new(&std::sync::atomic::AtomicBool::new(false), &|_| {}),
        )
    }

    pub fn read_observed(
        path: &Path,
        progress: &crate::ReadObserver<'_>,
    ) -> Result<Self, ReadError> {
        progress.start("Opening the Lightroom catalog", None)?;
        let metadata = std::fs::metadata(path).map_err(ReadError::Io)?;
        if !metadata.is_file() {
            return Err(ReadError::NotLightroom("not a file".to_owned()));
        }
        let connection = open_read_only(path).map_err(not_a_database)?;
        let mut catalog = read_tables(&connection, progress).map_err(not_a_database)?;
        catalog.path = path.to_path_buf();
        catalog.warnings = open_warnings(path);
        catalog.previews = PreviewIndex::read_observed(path, progress)?;
        Ok(catalog)
    }

    /// Reads only the keyword and collection trees (no images), as
    /// read-only as [`Self::read`]: what the backfill needs to tell names
    /// containing `/` or `|` from nesting.
    pub fn read_trees(path: &Path) -> Result<Self, ReadError> {
        Self::read_trees_observed(
            path,
            &crate::ReadObserver::new(&std::sync::atomic::AtomicBool::new(false), &|_| {}),
        )
    }

    pub fn read_trees_observed(
        path: &Path,
        progress: &crate::ReadObserver<'_>,
    ) -> Result<Self, ReadError> {
        progress.start("Opening the Lightroom catalog", None)?;
        let connection = open_read_only(path).map_err(not_a_database)?;
        let tables = tables(&connection).map_err(not_a_database)?;
        let has = |table: &str| tables.iter().any(|name| name == table);
        if !has("AgLibraryKeyword") && !has("AgLibraryCollection") {
            return Err(ReadError::NotLightroom(
                "no keyword or collection tables".to_owned(),
            ));
        }
        let mut catalog = Catalog {
            path: path.to_path_buf(),
            ..Catalog::default()
        };
        read_keywords(&connection, &has, &mut catalog, &HashMap::new(), progress)?;
        read_collections(&connection, &has, &mut catalog, &HashMap::new(), progress)?;
        Ok(catalog)
    }

    /// A keyword's names from the top.
    pub fn keyword_path(&self, index: usize) -> Vec<String> {
        let mut path = Vec::new();
        let mut next = Some(index);
        while let Some(index) = next {
            let Some(keyword) = self.keywords.get(index) else {
                break;
            };
            path.push(keyword.name.clone());
            next = keyword.parent;
        }
        path.reverse();
        path
    }

    /// A set or collection's names from the top.
    pub fn collection_path(&self, index: usize) -> Vec<String> {
        let mut path = Vec::new();
        let mut next = Some(index);
        while let Some(index) = next {
            let Some(collection) = self.sets_and_collections.get(index) else {
                break;
            };
            path.push(collection.name.clone());
            next = collection.parent;
        }
        path.reverse();
        path
    }
}

/// Lightroom's develop settings for the image `image` (its `id_local`)
/// of the catalog at `path`, converted to Lysarkiv controls by the mapping
/// Lightroom presets are imported with ([`preset_import::convert`],
/// #175), with a report on every field; `None` when Lightroom has none
/// for it. Opened as read-only as [`Catalog::read`].
pub fn develop_settings(
    path: &Path,
    image: i64,
) -> Result<Option<preset_import::Conversion>, ReadError> {
    let connection = open_read_only(path).map_err(not_a_database)?;
    let text: Option<String> = connection
        .query_row(
            "SELECT text FROM Adobe_imageDevelopSettings WHERE image = ?1 \
             ORDER BY id_local DESC LIMIT 1",
            [image],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
        return Ok(None);
    };
    let settings = preset_import::read_develop_text(&text).map_err(|error| {
        ReadError::NotLightroom(format!("image {image}'s develop settings: {error}"))
    })?;
    Ok(Some(preset_import::convert(
        &format!("Lightroom image {image}"),
        &settings,
    )))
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

pub(crate) fn open_read_only(path: &Path) -> Result<Connection, ReadError> {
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

pub(crate) fn not_a_database(error: ReadError) -> ReadError {
    match error {
        ReadError::Sqlite(rusqlite::Error::SqliteFailure(failure, _))
            if failure.code == rusqlite::ErrorCode::NotADatabase =>
        {
            ReadError::NotLightroom("not an SQLite database".to_owned())
        }
        error => error,
    }
}

fn read_tables(
    connection: &Connection,
    progress: &crate::ReadObserver<'_>,
) -> Result<Catalog, ReadError> {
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

    progress.start("Reading folders and volumes", None)?;
    let mut root_index = HashMap::new();
    {
        let mut statement = connection.prepare(
            "SELECT id_local, name, absolutePath FROM AgLibraryRootFolder ORDER BY absolutePath",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            progress.advance(None)?;
            let id: i64 = row.get(0)?;
            root_index.insert(id, catalog.roots.len());
            catalog.roots.push(Root {
                id,
                name: text(row.get_ref(1)?)?.unwrap_or_default(),
                absolute_path: text(row.get_ref(2)?)?.unwrap_or_default(),
            });
        }
    }

    // Copies can inherit a file from their master rather than name it.
    const IMAGE_FILES: &str = "FROM Adobe_images i
         LEFT JOIN Adobe_images master ON master.id_local = i.masterImage
         JOIN AgLibraryFile f ON f.id_local = COALESCE(master.rootFile, i.rootFile)
         JOIN AgLibraryFolder fo ON fo.id_local = f.folder";
    // Count the same join, including rows whose root is no longer recorded.
    let total = connection.query_row(&format!("SELECT COUNT(*) {IMAGE_FILES}"), [], |row| {
        row.get::<_, i64>(0)
    })?;
    progress.start("Reading photos and virtual copies", Some(total as u64))?;
    let mut image_index = HashMap::new();
    {
        let mut statement = connection.prepare(&format!(
            "SELECT i.id_local, i.id_global, i.masterImage, i.copyName, i.pick, i.rating,
                    i.colorLabels, f.baseName, f.extension, fo.pathFromRoot, fo.rootFolder
             {IMAGE_FILES}
             ORDER BY i.id_local",
        ))?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            progress.advance(None)?;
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

    read_keywords(connection, &has, &mut catalog, &image_index, progress)?;
    read_collections(connection, &has, &mut catalog, &image_index, progress)?;

    progress.start("Reading captions and copyright", None)?;
    if has("AgLibraryIPTC") {
        let mut statement =
            connection.prepare("SELECT image, caption, copyright FROM AgLibraryIPTC")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            progress.advance(None)?;
            if let Some(index) = image(row.get(0)?) {
                let image = &mut catalog.images[index];
                image.caption = non_empty(text(row.get_ref(1)?)?);
                image.copyright = non_empty(text(row.get_ref(2)?)?);
            }
        }
    }

    progress.start("Reading creators", None)?;
    if has("AgHarvestedIptcMetadata") && has("AgInternedIptcCreator") {
        let mut statement = connection.prepare(
            "SELECT h.image, c.value FROM AgHarvestedIptcMetadata h
             JOIN AgInternedIptcCreator c ON c.id_local = h.creatorRef",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            progress.advance(None)?;
            if let Some(index) = image(row.get(0)?) {
                catalog.images[index].creator = non_empty(text(row.get_ref(1)?)?);
            }
        }
    }

    progress.start("Reading photo titles", None)?;
    if has("Adobe_AdditionalMetadata") {
        let mut statement =
            connection.prepare("SELECT image, xmp FROM Adobe_AdditionalMetadata")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            progress.advance(None)?;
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

/// Nodes `(id, name, parent id)` in an order with every named node after
/// its nearest named ancestor, and that ancestor: unnamed nodes (Lightroom's
/// root keyword) are skipped through. Nodes in cycles are left out.
fn order_tree(nodes: &[(i64, Option<String>, Option<i64>)]) -> Vec<(usize, Option<i64>)> {
    type Context = Option<(Option<i64>, usize)>;
    let by_id: HashMap<i64, usize> = nodes
        .iter()
        .enumerate()
        .map(|(index, (id, _, _))| (*id, index))
        .collect();
    // What a node's children sit under: its nearest named ancestor (itself
    // when named) and how many named ancestors that makes.
    let below = |index: usize, (ancestor, depth): (Option<i64>, usize)| {
        if nodes[index].1.is_some() {
            (Some(nodes[index].0), depth + 1)
        } else {
            (ancestor, depth)
        }
    };
    // Per node, once known: what it sits under (`None` inside a cycle).
    let mut above: Vec<Option<Context>> = vec![None; nodes.len()];
    for start in 0..nodes.len() {
        if above[start].is_some() {
            continue;
        }
        let mut chain = vec![start];
        let mut base: Context;
        loop {
            let current = *chain.last().expect("chain");
            match nodes[current]
                .2
                .and_then(|parent| by_id.get(&parent).copied())
            {
                None => {
                    base = Some((None, 0));
                    break;
                }
                Some(parent) => match above[parent] {
                    Some(context) => {
                        base = context.map(|context| below(parent, context));
                        break;
                    }
                    None if chain.contains(&parent) || chain.len() > 64 => {
                        base = None;
                        break;
                    }
                    None => chain.push(parent),
                },
            }
        }
        for &index in chain.iter().rev() {
            above[index] = Some(base);
            base = base.map(|context| below(index, context));
        }
    }
    let mut order: Vec<(usize, Option<i64>, usize)> = above
        .iter()
        .enumerate()
        .filter(|(index, _)| nodes[*index].1.is_some())
        .filter_map(|(index, context)| {
            context
                .flatten()
                .map(|(parent, depth)| (index, parent, depth))
        })
        .collect();
    order.sort_by_key(|(index, _, depth)| (*depth, nodes[*index].0));
    order
        .into_iter()
        .map(|(index, parent, _)| (index, parent))
        .collect()
}

/// `AgLibraryKeyword` as a tree, with synonyms, flags and the images each
/// is applied to (`image_index` maps image ids to [`Catalog::images`]).
fn read_keywords(
    connection: &Connection,
    has: &dyn Fn(&str) -> bool,
    catalog: &mut Catalog,
    image_index: &HashMap<i64, usize>,
    progress: &crate::ReadObserver<'_>,
) -> Result<(), ReadError> {
    progress.start("Reading keywords", None)?;
    if !has("AgLibraryKeyword") {
        return Ok(());
    }
    let columns = columns(connection, "AgLibraryKeyword")?;
    let flags = ["includeOnExport", "includeParents", "includeSynonyms"]
        .iter()
        .all(|column| columns.iter().any(|name| name == column));
    let sql = if flags {
        "SELECT id_local, name, parent, includeOnExport, includeParents, includeSynonyms
         FROM AgLibraryKeyword"
    } else {
        "SELECT id_local, name, parent, NULL, NULL, NULL FROM AgLibraryKeyword"
    };
    let mut nodes = Vec::new();
    let mut node_flags = Vec::new();
    {
        let mut statement = connection.prepare(sql)?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            progress.advance(None)?;
            let name = non_empty(text(row.get_ref(1)?)?);
            nodes.push((row.get::<_, i64>(0)?, name, row.get::<_, Option<i64>>(2)?));
            let flag = |index: usize| -> rusqlite::Result<Option<bool>> {
                Ok(number(row.get_ref(index)?).map(|value| value != 0.0))
            };
            node_flags.push(match (flag(3)?, flag(4)?, flag(5)?) {
                (Some(export), Some(parents), Some(synonyms)) => Some(ExportFlags {
                    export,
                    parents,
                    synonyms,
                }),
                _ => None,
            });
        }
    }
    let mut index_of: HashMap<i64, usize> = HashMap::new();
    for (node, parent) in order_tree(&nodes) {
        progress.check()?;
        let (id, name, _) = &nodes[node];
        index_of.insert(*id, catalog.keywords.len());
        catalog.keywords.push(Keyword {
            id: *id,
            parent: parent.and_then(|parent| index_of.get(&parent).copied()),
            name: name.clone().unwrap_or_default(),
            synonyms: Vec::new(),
            flags: node_flags[node],
            images: 0,
        });
    }
    progress.start("Reading keyword synonyms", None)?;
    if has("AgLibraryKeywordSynonym") {
        let mut statement = connection
            .prepare("SELECT keyword, name FROM AgLibraryKeywordSynonym ORDER BY id_local")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            progress.advance(None)?;
            if let (Some(&index), Some(name)) = (
                row.get::<_, Option<i64>>(0)?
                    .and_then(|id| index_of.get(&id)),
                non_empty(text(row.get_ref(1)?)?),
            ) {
                let synonyms = &mut catalog.keywords[index].synonyms;
                if !synonyms.contains(&name) {
                    synonyms.push(name);
                }
            }
        }
    }
    progress.start("Reading photo keywords", None)?;
    if has("AgLibraryKeywordImage") {
        let mut statement =
            connection.prepare("SELECT image, tag FROM AgLibraryKeywordImage ORDER BY id_local")?;
        let mut rows = statement.query([])?;
        let mut seen = std::collections::HashSet::new();
        while let Some(row) = rows.next()? {
            progress.advance(None)?;
            let (image, tag): (i64, i64) = (row.get(0)?, row.get(1)?);
            let Some(&keyword) = index_of.get(&tag) else {
                continue;
            };
            if !seen.insert((image, keyword)) {
                continue;
            }
            catalog.keywords[keyword].images += 1;
            if let Some(&index) = image_index.get(&image) {
                catalog.images[index].keywords.push(keyword);
            }
        }
    }
    Ok(())
}

/// `AgLibraryCollection` as a tree: sets, collections, the Quick
/// Collection and smart collections with their rules, and the images in
/// each. Output creations (print, slideshow, web) are counted and left out.
fn read_collections(
    connection: &Connection,
    has: &dyn Fn(&str) -> bool,
    catalog: &mut Catalog,
    image_index: &HashMap<i64, usize>,
    progress: &crate::ReadObserver<'_>,
) -> Result<(), ReadError> {
    progress.start("Reading collections and smart collections", None)?;
    if !has("AgLibraryCollection") {
        return Ok(());
    }
    let mut nodes = Vec::new();
    let mut kinds = Vec::new();
    {
        let mut statement = connection.prepare(
            "SELECT id_local, name, parent, creationId, systemOnly FROM AgLibraryCollection",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            progress.advance(None)?;
            let id: i64 = row.get(0)?;
            let name = non_empty(text(row.get_ref(1)?)?);
            let creation = text(row.get_ref(3)?)?.unwrap_or_default();
            let system = number(row.get_ref(4)?).is_some_and(|value| value != 0.0);
            let kind = match creation.as_str() {
                "com.adobe.ag.library.collection"
                    if system && name.as_deref() == Some("quick collection") =>
                {
                    catalog.collections.collections += 1;
                    Some(CollectionKind::Quick)
                }
                "com.adobe.ag.library.collection" if !system => {
                    catalog.collections.collections += 1;
                    Some(CollectionKind::Collection)
                }
                "com.adobe.ag.library.group" => {
                    catalog.collections.sets += 1;
                    Some(CollectionKind::Set)
                }
                "com.adobe.ag.library.smart_collection" => {
                    catalog.collections.smart += 1;
                    Some(CollectionKind::Smart)
                }
                _ if system => None,
                _ => {
                    catalog.collections.other += 1;
                    None
                }
            };
            if let Some(kind) = kind {
                let parent = if kind == CollectionKind::Quick {
                    None
                } else {
                    row.get::<_, Option<i64>>(2)?
                };
                // Unnamed ones are kept (as "Untitled") rather than dropped.
                let name = name.or_else(|| Some("Untitled".to_owned()));
                nodes.push((id, name, parent));
                kinds.push(kind);
            }
        }
    }
    let mut index_of: HashMap<i64, usize> = HashMap::new();
    for (node, parent) in order_tree(&nodes) {
        progress.check()?;
        let (id, name, _) = &nodes[node];
        // Only sets hold others; anything under something else goes to the
        // top.
        let parent = parent
            .and_then(|parent| index_of.get(&parent).copied())
            .filter(|&parent| catalog.sets_and_collections[parent].kind == CollectionKind::Set);
        index_of.insert(*id, catalog.sets_and_collections.len());
        catalog.sets_and_collections.push(Collection {
            id: *id,
            parent,
            name: if kinds[node] == CollectionKind::Quick {
                "Quick Collection".to_owned()
            } else {
                name.clone().unwrap_or_default()
            },
            kind: kinds[node],
            rules: Vec::new(),
            smart: None,
            images: 0,
        });
    }
    progress.start("Reading smart collection rules", None)?;
    if has("AgLibraryCollectionContent") {
        let mut statement = connection.prepare(
            "SELECT collection, content FROM AgLibraryCollectionContent
             WHERE owningModule = 'ag.library.smart_collection'",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            progress.advance(None)?;
            if let (Some(&index), Some(content)) = (
                row.get::<_, Option<i64>>(0)?
                    .and_then(|id| index_of.get(&id)),
                text(row.get_ref(1)?)?,
            ) {
                let collection = &mut catalog.sets_and_collections[index];
                collection.smart = smart_group(&content);
                collection.rules = collection
                    .smart
                    .as_ref()
                    .map(|group| group.rules().into_iter().cloned().collect())
                    .unwrap_or_default();
            }
        }
    }
    progress.start("Reading photo collections", None)?;
    if has("AgLibraryCollectionImage") {
        let mut statement = connection
            .prepare("SELECT image, collection FROM AgLibraryCollectionImage ORDER BY id_local")?;
        let mut rows = statement.query([])?;
        let mut seen = std::collections::HashSet::new();
        while let Some(row) = rows.next()? {
            progress.advance(None)?;
            let (image, collection): (i64, i64) = (row.get(0)?, row.get(1)?);
            let Some(&index) = index_of.get(&collection) else {
                continue;
            };
            if !catalog.sets_and_collections[index].kind.holds_photos()
                || !seen.insert((image, index))
            {
                continue;
            }
            catalog.sets_and_collections[index].images += 1;
            if let Some(&image) = image_index.get(&image) {
                catalog.images[image].collections.push(index);
            }
        }
    }
    Ok(())
}

impl CollectionKind {
    /// Whether it lists photos (a collection or the Quick Collection).
    pub const fn holds_photos(self) -> bool {
        matches!(self, Self::Collection | Self::Quick)
    }
}

/// A smart collection's rules, in order, those in groups included, from
/// its stored content (a Lua table: `s = { { criteria = "rating", … }, … }`).
pub fn smart_rules(content: &str) -> Vec<SmartRule> {
    smart_group(content)
        .map(|group| group.rules().into_iter().cloned().collect())
        .unwrap_or_default()
}

pub(crate) fn columns(connection: &Connection, table: &str) -> Result<Vec<String>, ReadError> {
    let mut statement = connection.prepare(&format!("PRAGMA table_info({table})"))?;
    let names = statement
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<_, _>>()?;
    Ok(names)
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
