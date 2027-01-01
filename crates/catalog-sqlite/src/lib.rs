//! The durable SQLite catalog: one database for the photo library and for
//! nondestructive editing.
//!
//! - [`Library`] owns volumes (the disks and shares folders live on, see
//!   [`Volume`]), library roots (opened folders, most recent first),
//!   folders, scans, and one row per photo with its file identity,
//!   present/missing state, index state, normalized capture metadata, cached
//!   thumbnail/preview index, and culling fields (flag, rating, colour
//!   label). Filters on culling run in SQL ([`PhotoFilter`]). The full
//!   read-only metadata (#191) is stored beside it and read on demand
//!   ([`Library::photo_details`]).
//! - [`EditCatalog`] owns each photo's committed develop settings and its
//!   bounded undo history.
//! - Collections (#228): sets, collections and the Quick Collection, and
//!   the photos each holds ([`Library::collections`],
//!   [`Library::add_to_collection`]).
//! - The catalogued folders and the folder tree with per-folder counts
//!   (#227, [`Library::catalogued_folders`], [`Library::folder_counts`]),
//!   and scans of a folder below a root ([`Library::begin_scan_at`]).
//! - The keyword tree (#228): keywords with parents, synonyms and export
//!   flags, and the keywords assigned to each photo, adopted from the file
//!   until changed here ([`Library::keyword_tree`],
//!   [`Library::assign_keywords`]).
//! - Missing photos and relinking (#227 step 4): Missing Photos, the
//!   relink transaction that keeps photo ids ([`Library::relink`]), the
//!   moves detected by scans ([`Library::move_proposals`]) and Remove from
//!   Catalog ([`Library::remove_photos`]), each undoable.
//! - A Lightroom catalog import (#185) is written by
//!   [`Library::import_lightroom`] in one transaction, logged, and linked
//!   per photo to the Lightroom image ([`Library::lightroom_links`]). Its
//!   keywords, sets and collections are placed in the trees with it
//!   (#228), and links stored by earlier imports can be applied the same
//!   way ([`Library::backfill_lightroom`]).
//! - Photo imports (#305): each File ▸ Import Photos… run and the photos
//!   it catalogued, for CATALOG's Previous Import ([`Library::begin_import`],
//!   [`Library::last_import`]).
//! - Versions (#320): a photo's named looks, one of them current
//!   ([`Library::versions`], [`Library::create_version`]). Develop
//!   settings, history, previews, collection places and Lightroom develop
//!   reports belong to a version ([`VersionId`]); calls that take a
//!   [`PhotoId`] for those act on the photo's current version.
//!
//! Both are handles onto the same file and the same stable [`PhotoId`]s, so
//! edits attach to the photo a library scan found. Any number of handles may
//! be open at once (WAL with a busy timeout); a background indexer typically
//! writes through its own [`Library`] while the UI reads and edits.
//!
//! Schema ownership is tracked per component in `catalog_components` (see
//! [`schema`](crate::catalog_backups)), not in SQLite's `user_version`.
//! Migrations are forward-only, a database written by a newer build is
//! rejected, and a catalog that already holds data is backed up with
//! `VACUUM INTO` before any migration changes it. Original image files are
//! never opened by this crate except to canonicalize a path.

mod collections;
mod edits;
mod folders;
mod imports;
mod inspect_catalog;
mod keywords;
mod library;
mod lightroom;
mod lightroom_roots;
mod lightroom_tree;
mod previews;
mod relink;
mod rule_inputs;
mod schema;
mod sidecars;
pub use sidecars::{PreviousSidecarWrite, SidecarSettings};
mod smart;
mod versions;
mod volumes;

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use develop_settings::SettingsError;
use rusqlite::{Connection, ErrorCode, TransactionBehavior};

pub use collections::{
    Collection, CollectionId, CollectionKind, DeletedCollections, Membership,
    QUICK_COLLECTION_NAME, compare_names, name_key,
};
pub use edits::{EditCatalog, GroupMember};
pub use folders::{CataloguedFolder, FolderCount, relative_within};
pub use imports::{
    GoneTwin, IMPORTS_KEPT, ImportChoice, ImportTwin, PhotoImport, PhotoImportId, PhotoImportMode,
};
pub use inspect_catalog::check_catalog;
pub use keywords::{
    Keyword, KeywordChange, KeywordEdit, KeywordId, KeywordLookupError, KeywordTarget, KeywordTree,
    KeywordsOrigin, PATH_SEPARATORS, PhotoKeywords, SHOWN_SEPARATOR, TYPED_SEPARATOR,
    checked_keyword_name, parse_keyword_path,
};
pub use library::{
    Availability, CacheEntry, CaptureFacts, ColorLabel, Culling, ExposureTime, FileIdentity, Flag,
    IndexOutcome, IndexState, IndexedPhoto, Library, LibraryPhoto, LibraryRoot, PhotoFilter,
    PhotoMetadata, PreviewKind, PreviewOrigin, Registered, RootId, RowFacts, ScanId, ScanOutcome,
    ScanRegistration, ScanSummary, SourceFile, Storage,
};
pub use lightroom::{
    BackfillCatalog, BackfillPhoto, DEVELOP_IMPORT_LABEL, DevelopDeltaE, DevelopImport,
    DevelopReport, ImportChange, ImportDecision, ImportId, ImportOutcome, ImportState,
    LightroomImage, LightroomImport, LightroomImportRecord, LightroomLink, LightroomPhoto,
    LinkedPath, PhotoState,
};
pub use lightroom::{LightroomCopy, lightroom_copy_name_matches};
pub use lightroom_roots::{ImportRoot, LightroomThumbnailWork};
pub use lightroom_tree::{
    AssignedKeyword, KeywordFlags, KeywordRef, LightroomTree, TreeChange, TreeCollection,
    TreeCounts, TreeKeyword, TreeUndone,
};
pub use photo_metadata::PhotoDetails;
pub use previews::{
    DEFAULT_PREVIEW_BUDGET, LocalPreviews, OfflineMark, PhotoFacts, PreviewCandidate, PreviewNeed,
    PreviewPolicy, PreviewRules, PreviewScope, PreviewUsage, StoredPreview, ThumbnailKeeping,
    UNLIMITED_PREVIEW_BUDGET, VolumePreviews, months_before, need_for,
};
pub use relink::{
    DestinationRow, MoveAlternative, MoveProposal, RelinkRecord, RelinkSource, RelinkSubject,
    RelinkTarget, RemovalSummary, RemovedPhotos, Restored,
};
pub use rule_inputs::{RULE_INPUT_TABLES, SCAN_BOOKKEEPING, trigger_name as rule_input_trigger};
pub use schema::{
    DEVELOP_COMPONENT_VERSION, LIBRARY_COMPONENT_VERSION, RETAINED_BACKUPS, catalog_backups,
};
pub use smart::{
    AVAILABILITY_VALUES, CollectionRule, CollectionRules, DateUnit, FLAG_VALUES, LABEL_VALUES,
    RULES_VERSION, RuleEntry, RuleField, RuleMatch, RuleOp, fold, is_date,
};
pub use versions::{DeletedVersion, NewVersion, ORIGINAL_VERSION_NAME, Version, VersionId};
pub use volumes::{
    ProbeSample, SYSTEM_MOUNT, SYSTEM_VOLUME_NAME, VOLUMES_DIR, Volume, VolumeCounts, VolumeId,
    VolumeIdentity, VolumeKind, VolumeState, share_host_and_name,
};

const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const BUSY_RETRY: Duration = Duration::from_millis(5);

static LONG_WRITES: LazyLock<Mutex<HashMap<PathBuf, usize>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

thread_local! {
    static UI_CATALOG: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// Marks the UI thread's active catalog. A long write on that catalog
/// interrupts the normal busy wait; imports into other catalogs do not.
pub fn fail_fast_during_long_writes(path: &Path) {
    UI_CATALOG.replace(Some(catalog_key(path)));
}

/// What a write refused because of a long write says.
pub const LONG_WRITE_BUSY: &str = "Saving edits is paused while the Lightroom import saves";

fn catalog_key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Holds a catalog's marker while a long write transaction is open.
pub(crate) struct LongWrite(PathBuf);

impl LongWrite {
    pub(crate) fn start(connection: &Connection) -> Option<Self> {
        let key = catalog_key(Path::new(connection.path()?));
        *LONG_WRITES
            .lock()
            .expect("long writes")
            .entry(key.clone())
            .or_default() += 1;
        Some(Self(key))
    }
}

impl Drop for LongWrite {
    fn drop(&mut self) {
        let mut writes = LONG_WRITES.lock().expect("long writes");
        let count = writes.get_mut(&self.0).expect("registered long write");
        *count -= 1;
        if *count == 0 {
            writes.remove(&self.0);
        }
    }
}

fn fails_fast() -> bool {
    UI_CATALOG.with_borrow(|path| {
        path.as_ref()
            .is_some_and(|path| LONG_WRITES.lock().expect("long writes").contains_key(path))
    })
}

/// SQLite's busy handler: retries every [`BUSY_RETRY`] for up to
/// [`BUSY_TIMEOUT`], except on a fail-fast thread during a long write.
fn busy(attempt: i32) -> bool {
    if fails_fast() {
        return false;
    }
    let waited = BUSY_RETRY * u32::try_from(attempt).unwrap_or(0);
    if waited >= BUSY_TIMEOUT {
        return false;
    }
    std::thread::sleep(BUSY_RETRY);
    true
}

/// A stable catalog photo identity. New photos receive a random UUID; photos
/// imported from an earlier catalog/preview experiment keep its asset id.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PhotoId(String);

impl PhotoId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Wraps an id previously read from this catalog (for example one held
    /// by the UI). Unknown ids are reported by the operations that use them.
    pub fn from_catalog(id: impl Into<String>) -> Self {
        Self(id.into())
    }
}

impl fmt::Display for PhotoId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Opens (creating if needed) and migrates a catalog connection.
pub(crate) fn open_connection(path: &Path) -> Result<Connection, CatalogError> {
    let mut connection = Connection::open(path)?;
    connection.busy_handler(Some(busy))?;
    // Write transactions take the write lock up front. A deferred one that
    // reads first fails at once (without waiting) when another connection
    // commits before its first write.
    connection.set_transaction_behavior(TransactionBehavior::Immediate);
    connection.pragma_update(None, "foreign_keys", true)?;
    enable_wal(&connection)?;
    smart::register_functions(&connection)?;
    schema::migrate(&mut connection, path)?;
    Ok(connection)
}

/// Switches the catalog to WAL. Converting a new catalog needs an exclusive
/// lock, and SQLite reports a conflicting connection doing the same (for
/// example the indexer and the editor opening a new catalog together) as
/// busy without calling the busy handler, so retry until the busy timeout.
fn enable_wal(connection: &Connection) -> Result<(), CatalogError> {
    let deadline = Instant::now() + BUSY_TIMEOUT;
    loop {
        match connection
            .pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get::<_, String>(0))
        {
            Ok(_) => return Ok(()),
            Err(rusqlite::Error::SqliteFailure(error, _))
                if error.code == ErrorCode::DatabaseBusy && Instant::now() < deadline =>
            {
                std::thread::sleep(BUSY_RETRY);
            }
            Err(error) => return Err(error.into()),
        }
    }
}

pub(crate) fn unix_time_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[derive(Debug)]
pub enum CatalogError {
    Sqlite(rusqlite::Error),
    Settings(SettingsError),
    Io(std::io::Error),
    NonUtf8Path(PathBuf),
    UnknownPhoto(PhotoId),
    UnknownVersion(VersionId),
    UnknownScan(ScanId),
    UnknownRoot(RootId),
    UnknownVolume(VolumeId),
    NewerSchema {
        component: &'static str,
        found: i64,
        supported: i64,
    },
    Corrupt(&'static str),
    InvalidValue(&'static str),
    UnknownCollection(CollectionId),
    /// A sibling set or collection already has this name.
    CollectionNameTaken(String),
    /// A collection change the tree does not allow, said for the user.
    InvalidCollection(&'static str),
    UnknownKeyword(KeywordId),
    /// A sibling keyword already has this name.
    KeywordNameTaken(String),
    /// A keyword change the tree does not allow, said for the user.
    InvalidKeyword(&'static str),
    /// Smart collection rules that cannot be saved, said for the user.
    InvalidRules(String),
    /// Another version of the photo already has this name.
    VersionNameTaken(String),
    /// A version change the catalog does not allow, said for the user.
    InvalidVersion(&'static str),
}

impl fmt::Display for CatalogError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(rusqlite::Error::SqliteFailure(_, Some(message)))
                if message == LONG_WRITE_BUSY =>
            {
                formatter.write_str(LONG_WRITE_BUSY)
            }
            Self::Sqlite(error) => write!(formatter, "archive database error: {error}"),
            Self::Settings(error) => write!(formatter, "{error}"),
            Self::Io(error) => write!(formatter, "archive file error: {error}"),
            Self::NonUtf8Path(path) => {
                write!(formatter, "path is not valid UTF-8: {}", path.display())
            }
            Self::UnknownPhoto(photo) => write!(formatter, "photo {photo} is not in the archive"),
            Self::UnknownVersion(version) => {
                write!(formatter, "version {version} is not in the archive")
            }
            Self::UnknownScan(scan) => write!(formatter, "scan {} is not in the archive", scan.0),
            Self::UnknownRoot(root) => {
                write!(formatter, "folder {} is not in the archive", root.value())
            }
            Self::UnknownVolume(volume) => {
                write!(formatter, "volume {} is not in the archive", volume.value())
            }
            Self::NewerSchema {
                component,
                found,
                supported,
            } => write!(
                formatter,
                "archive {component} schema {found} is newer than supported version {supported}"
            ),
            Self::Corrupt(field) => write!(formatter, "archive is corrupt: {field}"),
            Self::InvalidValue(field) => write!(formatter, "invalid archive value: {field}"),
            Self::UnknownCollection(id) => {
                write!(formatter, "collection {} is not in the archive", id.value())
            }
            Self::CollectionNameTaken(name) => {
                write!(
                    formatter,
                    "there is already a collection named \"{name}\" here"
                )
            }
            Self::InvalidCollection(reason) => formatter.write_str(reason),
            Self::InvalidRules(reason) => formatter.write_str(reason),
            Self::UnknownKeyword(id) => {
                write!(formatter, "keyword {} is not in the archive", id.value())
            }
            Self::KeywordNameTaken(name) => {
                write!(
                    formatter,
                    "there is already a keyword named \"{name}\" here"
                )
            }
            Self::InvalidKeyword(reason) => formatter.write_str(reason),
            Self::VersionNameTaken(name) => {
                write!(
                    formatter,
                    "this photo already has a version named \"{name}\""
                )
            }
            Self::InvalidVersion(reason) => formatter.write_str(reason),
        }
    }
}

impl std::error::Error for CatalogError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(error) => Some(error),
            Self::Settings(error) => Some(error),
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl CatalogError {
    pub fn is_write_busy(&self) -> bool {
        matches!(self, Self::Sqlite(rusqlite::Error::SqliteFailure(error, _))
            if matches!(error.code, ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked))
    }
}

impl From<rusqlite::Error> for CatalogError {
    fn from(error: rusqlite::Error) -> Self {
        match error {
            rusqlite::Error::SqliteFailure(failure, _)
                if failure.code == ErrorCode::DatabaseBusy && fails_fast() =>
            {
                Self::Sqlite(rusqlite::Error::SqliteFailure(
                    failure,
                    Some(LONG_WRITE_BUSY.to_owned()),
                ))
            }
            error => Self::Sqlite(error),
        }
    }
}

impl From<SettingsError> for CatalogError {
    fn from(error: SettingsError) -> Self {
        Self::Settings(error)
    }
}

impl From<std::io::Error> for CatalogError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}
