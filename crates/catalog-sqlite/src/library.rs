//! Library roots, folders, scans, photos, capture metadata, the preview-cache
//! index, and culling state.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use photo_metadata::{
    Descriptive, DescriptiveEdits, DescriptiveRecord, PhotoDetails, normalize_keywords,
};
use rusqlite::types::ToSql;
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Row, Transaction, params, params_from_iter,
};

use crate::keywords::{
    KeywordId, KeywordsOrigin, PhotoKeywords, adopt_file_keywords, annotate_rows,
    keyword_subtree_sql, read_tree,
};
use crate::schema::{LIBRARY_COMPONENT, component_version, file_name_text, format_of};
use crate::volumes::{
    Located, ROOT_COLUMNS, VolumeId, candidates, folder_row, join_relative, locate_or_create,
    photo_at, relative_subtree_bounds, relative_to, root_from_row, upsert_root,
};
use crate::{CatalogError, PhotoId, open_connection, unix_time_ms};

/// The `library_settings` key recording `version:unix_ms` for
/// [`Library::support_epoch`].
const SUPPORT_KEY: &str = "index.support_version";

/// A folder the user opened as a library root.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct RootId(pub(crate) i64);

impl RootId {
    pub const fn value(self) -> i64 {
        self.0
    }

    /// The root with catalog id `value` (from `value`).
    pub const fn from_catalog(value: i64) -> Self {
        Self(value)
    }
}

/// One indexing pass over a root.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ScanId(pub(crate) i64);

impl ScanId {
    pub const fn value(self) -> i64 {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibraryRoot {
    pub id: RootId,
    /// Derived from its volume's current mount path.
    pub path: PathBuf,
    pub last_opened_unix_ms: i64,
    pub volume: VolumeId,
}

/// Whether a photo's original can be read, derived from its volume's state
/// and what the last scan of it saw (#227). Offline and missing photos keep
/// their metadata, cached thumbnail, culling, and edits.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Availability {
    Online,
    /// Its volume is not connected (or not responding, or macOS refuses
    /// access). Nothing about the photo was written when it went away.
    Offline,
    /// Its volume is here, but the last scan did not find the file.
    Missing,
}

impl Availability {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Online => "online",
            Self::Offline => "offline",
            Self::Missing => "missing",
        }
    }

    fn from_sql(value: &str) -> Result<Self, CatalogError> {
        Ok(match value {
            "online" => Self::Online,
            "offline" => Self::Offline,
            "missing" => Self::Missing,
            _ => return Err(CatalogError::Corrupt("photos.availability")),
        })
    }
}

/// A photo's derived availability in SQL (see [`Availability`]), over the
/// row query's `p` (photos) and `v` (volumes).
pub(crate) const AVAILABILITY_SQL: &str =
    "(CASE WHEN v.state = 'online' THEN p.availability ELSE 'offline' END)";

/// How far indexing got for the photo's current file identity.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IndexState {
    /// Discovered (or changed) but metadata and thumbnail are not current.
    Pending,
    Indexed,
    /// The file is of a listed format the indexer cannot read (for example an
    /// unsupported camera); it is shown, not hidden.
    Unsupported,
    /// Reading the file failed; the message says why.
    Failed,
}

impl IndexState {
    const fn as_sql(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Indexed => "indexed",
            Self::Unsupported => "unsupported",
            Self::Failed => "failed",
        }
    }

    fn from_sql(value: &str) -> Result<Self, CatalogError> {
        Ok(match value {
            "pending" => Self::Pending,
            "indexed" => Self::Indexed,
            "unsupported" => Self::Unsupported,
            "failed" => Self::Failed,
            _ => return Err(CatalogError::Corrupt("photos.index_state")),
        })
    }
}

/// The cheap identity of one version of a file: size, modification time,
/// and an OS change token (device, inode and change time on Unix).
/// Content fingerprints are stored separately and are not part of identity.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FileIdentity {
    pub byte_size: u64,
    pub modified_ns: i64,
    pub change_token: String,
}

fn same_file_id(left: &str, right: &str) -> bool {
    fn file_id(token: &str) -> Option<(u64, u64)> {
        let (device, rest) = token.split_once(':')?;
        let (inode, _) = rest.split_once(':')?;
        Some((device.parse().ok()?, inode.parse().ok()?))
    }
    file_id(left).is_some_and(|id| Some(id) == file_id(right))
}

impl FileIdentity {
    fn differs_only_in_change_time(&self, other: &Self) -> bool {
        self.byte_size == other.byte_size
            && self.modified_ns == other.modified_ns
            && self.change_token != other.change_token
            && same_file_id(&self.change_token, &other.change_token)
    }
}

/// A supported file found by a scan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFile {
    /// Absolute, canonical, UTF-8 path.
    pub path: PathBuf,
    pub identity: FileIdentity,
}

type ScanFingerprints<'a> = HashMap<(&'a Path, &'a FileIdentity), String>;

/// Which files a scan can add to the catalog.
pub enum ScanRegistration<'a> {
    /// Add new files unless left out by an earlier import.
    All,
    /// Only check known files, except for new paths matched to moved photos.
    Known(&'a HashSet<PathBuf>),
    /// Add all explicitly chosen files, including ones left out earlier.
    Chosen,
}

/// A discovered file's catalog row, and whether it needs (re-)indexing.
#[derive(Clone, Debug, PartialEq)]
pub struct Registered {
    pub photo: LibraryPhoto,
    pub needs_index: bool,
    /// The extractor version of the stored metadata, if any. The indexer
    /// re-reads an indexed photo whose metadata an older extractor wrote,
    /// keeping it indexed meanwhile.
    pub extractor_version: Option<u32>,
    /// When the photo was last indexed, Unix ms. The indexer retries an
    /// unsupported photo indexed before the decoder's support grew; see
    /// [`Library::support_epoch`].
    pub indexed_unix_ms: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExposureTime {
    pub numerator: u32,
    pub denominator: u32,
}

/// Normalized capture metadata. Absent values are `None`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhotoMetadata {
    /// Camera-local capture time, `YYYY-MM-DDTHH:MM:SS`, so text order is
    /// time order.
    pub capture_time: Option<String>,
    pub capture_utc_offset: Option<String>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens: Option<String>,
    pub iso: Option<u32>,
    pub f_number: Option<f32>,
    pub exposure_time: Option<ExposureTime>,
    pub focal_length_mm: Option<f32>,
    /// EXIF orientation, 1..=8.
    pub orientation: u16,
    /// Stored (unrotated) pixel dimensions of the original.
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// The aspect ratio set in the camera, `(width, height)` in stored
    /// orientation (RAF `RawImageAspectRatio`); the default crop.
    pub in_camera_aspect: Option<(u32, u32)>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PreviewKind {
    /// A small grid image.
    Thumbnail,
    /// A larger quick preview for single-image display.
    Preview,
    /// Lightroom's rendering of the photo (#185): a read-only reference of
    /// its old develop state, not a version of the photo.
    Reference,
}

impl PreviewKind {
    pub(crate) const fn as_sql(self) -> &'static str {
        match self {
            Self::Thumbnail => "thumbnail",
            Self::Preview => "preview",
            Self::Reference => "reference",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PreviewOrigin {
    /// Derived from the camera's embedded preview.
    Embedded,
    /// Rendered by the project's develop pipeline.
    Developed,
    /// Extracted from a Lightroom catalog's preview cache (#185).
    Lightroom,
}

impl PreviewOrigin {
    pub(crate) const fn as_sql(self) -> &'static str {
        match self {
            Self::Embedded => "embedded",
            Self::Developed => "developed",
            Self::Lightroom => "lightroom",
        }
    }

    pub(crate) fn from_sql(value: &str) -> Result<Self, CatalogError> {
        match value {
            "embedded" => Ok(Self::Embedded),
            "developed" => Ok(Self::Developed),
            "lightroom" => Ok(Self::Lightroom),
            _ => Err(CatalogError::Corrupt("preview_cache.origin")),
        }
    }
}

/// Where a cached image's file lives (#227, step 3).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Storage {
    /// The purgeable cache in `~/Library/Caches`, which the system or a
    /// cleaning tool may empty.
    #[default]
    Cache,
    /// The durable store beside the catalog: thumbnails of photos on
    /// network and external volumes, and every offline preview.
    Durable,
}

impl Storage {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cache => "cache",
            Self::Durable => "durable",
        }
    }

    pub(crate) fn from_sql(value: &str) -> Result<Self, CatalogError> {
        match value {
            "cache" => Ok(Self::Cache),
            "durable" => Ok(Self::Durable),
            _ => Err(CatalogError::Corrupt("preview_cache.store")),
        }
    }
}

/// The catalog's record of one cached derivative. The encoded bytes live
/// outside the database (keyed by `cache_key`) and may disappear at any
/// time; the entry says what a valid file would contain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheEntry {
    pub kind: PreviewKind,
    /// Which store holds the file.
    pub storage: Storage,
    pub cache_key: String,
    pub pipeline_version: u32,
    pub origin: PreviewOrigin,
    pub width: u32,
    pub height: u32,
    pub byte_size: u64,
    /// The file version the derivative was made from.
    pub source_fingerprint: String,
    /// The develop render key for developed previews; `None` for embedded.
    pub edit_revision: Option<String>,
}

/// What indexing one file produced.
#[derive(Clone, Debug, PartialEq)]
pub enum IndexOutcome {
    Indexed {
        extractor_version: u32,
        metadata: Box<PhotoMetadata>,
        /// The full read-only metadata (#191), stored apart from
        /// [`PhotoMetadata`] and loaded with [`Library::photo_details`].
        /// `None` when the extractor read none.
        details: Option<Box<PhotoDetails>>,
        /// `None` when the file has no usable embedded preview.
        thumbnail: Option<CacheEntry>,
    },
    /// The file cannot be developed, with the reason, and the thumbnail of
    /// its embedded preview, if it has one (#282); without one, the photo
    /// keeps the thumbnail it had.
    Unsupported {
        message: String,
        thumbnail: Option<CacheEntry>,
    },
    Failed(String),
}

/// An indexing result for the file version `identity`. It is applied only if
/// the photo still has that identity, so a result for a file that changed
/// again meanwhile is dropped rather than recorded against the new version.
#[derive(Clone, Debug, PartialEq)]
pub struct IndexedPhoto {
    pub id: PhotoId,
    pub identity: FileIdentity,
    /// Content fingerprint (see the library docs for the hash policy).
    pub fingerprint: Option<String>,
    pub outcome: IndexOutcome,
}

/// Pick/reject state.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Flag {
    Rejected,
    #[default]
    Unflagged,
    Picked,
}

impl Flag {
    pub(crate) const fn as_sql(self) -> i64 {
        match self {
            Self::Rejected => -1,
            Self::Unflagged => 0,
            Self::Picked => 1,
        }
    }

    fn from_sql(value: i64) -> Result<Self, CatalogError> {
        Ok(match value {
            -1 => Self::Rejected,
            0 => Self::Unflagged,
            1 => Self::Picked,
            _ => return Err(CatalogError::Corrupt("photos.flag")),
        })
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ColorLabel {
    #[default]
    None,
    Red,
    Yellow,
    Green,
    Blue,
    Purple,
}

impl ColorLabel {
    pub const ALL: [Self; 6] = [
        Self::None,
        Self::Red,
        Self::Yellow,
        Self::Green,
        Self::Blue,
        Self::Purple,
    ];

    pub(crate) const fn as_sql(self) -> i64 {
        match self {
            Self::None => 0,
            Self::Red => 1,
            Self::Yellow => 2,
            Self::Green => 3,
            Self::Blue => 4,
            Self::Purple => 5,
        }
    }

    fn from_sql(value: i64) -> Result<Self, CatalogError> {
        usize::try_from(value)
            .ok()
            .and_then(|index| Self::ALL.get(index).copied())
            .ok_or(CatalogError::Corrupt("photos.color_label"))
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Culling {
    pub flag: Flag,
    /// 0 (unrated) to 5 stars.
    pub rating: u8,
    pub color_label: ColorLabel,
    /// Whether any culling decision was ever recorded, even one that was
    /// later cleared. Never-reviewed photos match "unreviewed" filters.
    pub reviewed: bool,
}

/// A photo's capture time and camera model as the catalog keeps them, for
/// export file names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CaptureFacts {
    pub capture_time: Option<String>,
    pub camera: Option<String>,
}

/// One photo as the library shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct LibraryPhoto {
    pub id: PhotoId,
    /// Derived from its volume's current mount path.
    pub path: PathBuf,
    pub volume: VolumeId,
    pub file_name: String,
    /// Lower-cased file extension.
    pub format: String,
    pub availability: Availability,
    /// Whether the last scan of its volume did not find the file, also while
    /// the volume is offline (then `availability` says offline).
    pub missing_when_scanned: bool,
    pub index_state: IndexState,
    pub index_message: Option<String>,
    /// `None` for photos opened directly (not yet seen by a scan).
    pub identity: Option<FileIdentity>,
    pub fingerprint: Option<String>,
    pub metadata: Option<PhotoMetadata>,
    pub thumbnail: Option<CacheEntry>,
    /// Its offline preview (#227, step 3): 2048 px, embedded or developed,
    /// in the durable store.
    pub preview: Option<CacheEntry>,
    pub culling: Culling,
    /// Whether develop settings have been saved for this photo.
    pub has_develop_state: bool,
    /// The file's descriptive metadata and the catalog's edits of it
    /// (#191); `None` when there is neither.
    pub descriptive: Option<Box<DescriptiveRecord>>,
    /// Its keywords in the tree (#228): assigned, implied and searchable.
    pub keywords: PhotoKeywords,
    /// How many versions it has (#320), at least one.
    pub version_count: u32,
}

impl LibraryPhoto {
    /// The descriptive metadata to show, search and export: the catalog's
    /// edits over the file's own.
    pub fn effective_descriptive(&self) -> Option<&Descriptive> {
        self.descriptive
            .as_deref()
            .map(DescriptiveRecord::effective)
    }
}

/// What filters, and the Library's checks of a photo, read of it: kept for
/// every photo of a source even when the rest of its row is not (#520).
pub trait RowFacts {
    fn photo_id(&self) -> &PhotoId;
    fn file_name(&self) -> &str;
    fn availability(&self) -> Availability;
    fn index_state(&self) -> IndexState;
    fn index_message(&self) -> Option<&str>;
    fn culling(&self) -> &Culling;
    fn keywords(&self) -> &PhotoKeywords;
    /// The catalog's edits over the file's own descriptive metadata.
    fn effective_descriptive(&self) -> Option<&Descriptive>;
}

impl RowFacts for LibraryPhoto {
    fn photo_id(&self) -> &PhotoId {
        &self.id
    }

    fn file_name(&self) -> &str {
        &self.file_name
    }

    fn availability(&self) -> Availability {
        self.availability
    }

    fn index_state(&self) -> IndexState {
        self.index_state
    }

    fn index_message(&self) -> Option<&str> {
        self.index_message.as_deref()
    }

    fn culling(&self) -> &Culling {
        &self.culling
    }

    fn keywords(&self) -> &PhotoKeywords {
        &self.keywords
    }

    fn effective_descriptive(&self) -> Option<&Descriptive> {
        LibraryPhoto::effective_descriptive(self)
    }
}

impl<T: RowFacts + ?Sized> RowFacts for &T {
    fn photo_id(&self) -> &PhotoId {
        (**self).photo_id()
    }

    fn file_name(&self) -> &str {
        (**self).file_name()
    }

    fn availability(&self) -> Availability {
        (**self).availability()
    }

    fn index_state(&self) -> IndexState {
        (**self).index_state()
    }

    fn index_message(&self) -> Option<&str> {
        (**self).index_message()
    }

    fn culling(&self) -> &Culling {
        (**self).culling()
    }

    fn keywords(&self) -> &PhotoKeywords {
        (**self).keywords()
    }

    fn effective_descriptive(&self) -> Option<&Descriptive> {
        (**self).effective_descriptive()
    }
}

/// Culling filters, combined with AND. The default matches every photo.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhotoFilter {
    /// Any of these flags; empty means any flag.
    pub flags: Vec<Flag>,
    pub min_rating: u8,
    /// Any of these labels; empty means any label.
    pub color_labels: Vec<ColorLabel>,
    pub unreviewed_only: bool,
    pub availability: Option<Availability>,
    /// Whitespace-separated search terms; every one must appear (ignoring
    /// case) in the file name, title, headline, caption, creators,
    /// copyright, location fields, or a keyword's name, its ancestors'
    /// names or its synonyms.
    pub text: String,
    /// Every one of these keywords, or a keyword below it; empty means any.
    pub keywords: Vec<KeywordId>,
}

impl PhotoFilter {
    /// Whether this filter matches every photo.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Whether `photo` passes, exactly as [`Library::photos_under`]
    /// decides it in SQL: for a list the UI already holds, so it can follow
    /// culling changes without a query.
    pub fn matches(&self, photo: &(impl RowFacts + ?Sized)) -> bool {
        let culling = photo.culling();
        (self.flags.is_empty() || self.flags.contains(&culling.flag))
            && culling.rating >= self.min_rating
            && (self.color_labels.is_empty() || self.color_labels.contains(&culling.color_label))
            && (!self.unreviewed_only || !culling.reviewed)
            && self
                .availability
                .is_none_or(|availability| availability == photo.availability())
            && self
                .keywords
                .iter()
                .all(|keyword| photo.keywords().within(*keyword))
            && self.matches_description(photo)
    }

    /// The text part of [`Self::matches`]. The catalog applies it after
    /// its SQL query, so both decide it with this one function.
    fn matches_description(&self, photo: &(impl RowFacts + ?Sized)) -> bool {
        let terms: Vec<String> = self
            .text
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        if terms.is_empty() {
            return true;
        }
        let mut haystack = photo.file_name().to_lowercase();
        if let Some(descriptive) = photo.effective_descriptive() {
            let location = &descriptive.location;
            for text in [
                &descriptive.title,
                &descriptive.headline,
                &descriptive.caption,
                &descriptive.copyright,
                &location.sublocation,
                &location.city,
                &location.state,
                &location.country,
                &location.country_code,
            ]
            .into_iter()
            .flatten()
            .chain(&descriptive.creators)
            {
                haystack.push('\n');
                haystack.push_str(&text.to_lowercase());
            }
        }
        haystack.push('\n');
        haystack.push_str(&photo.keywords().text);
        terms.iter().all(|term| haystack.contains(term.as_str()))
    }
}

/// How a scan ended. Only a scan that walked folders of an online volume
/// writes availability, and only for the folders it walked.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ScanOutcome {
    /// Every folder under the root was listed: unseen photos are missing.
    Completed,
    /// Every folder that could be listed was: unseen photos in those are
    /// missing; nothing under a folder that could not be listed changes.
    Partial,
    /// Stopped early: no availability is written, and pending photos are
    /// picked up again by the next scan.
    Cancelled,
    Failed,
    /// The root's volume is not connected (or not responding, or another
    /// volume holds its mount path). Writes nothing: the volume's state
    /// already shows its photos as offline.
    VolumeOffline,
    /// The volume is here but the root folder is gone: every photo under it
    /// is missing.
    FolderMissing,
    /// macOS refused access to the root. Never read as missing.
    NoAccess,
}

impl ScanOutcome {
    const fn as_sql(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Partial => "partial",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
            Self::VolumeOffline => "volume-offline",
            Self::FolderMissing => "folder-missing",
            Self::NoAccess => "no-access",
        }
    }
}

/// Counters recorded for a scan.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScanSummary {
    pub discovered: u64,
    pub indexed: u64,
    pub failed: u64,
}

/// A handle onto the library tables of a catalog.
pub struct Library {
    pub(crate) connection: Connection,
}

pub(crate) const PHOTO_COLUMNS: &str = "
    p.id, p.source_path, p.file_name, p.format,
    (CASE WHEN v.state = 'online' THEN p.availability ELSE 'offline' END), p.index_state,
    p.index_message, p.byte_size, p.modified_ns, p.change_token, p.fingerprint,
    p.flag, p.rating, p.color_label, p.culled_unix_ms,
    m.photo_id, m.capture_time, m.capture_utc_offset, m.make, m.model, m.lens,
    m.iso, m.f_number, m.exposure_time_num, m.exposure_time_den,
    m.focal_length_mm, m.orientation, m.width, m.height,
    c.cache_key, c.pipeline_version, c.origin, c.width, c.height, c.byte_size,
    c.source_fingerprint, c.edit_revision,
    EXISTS (SELECT 1 FROM develop_state d WHERE d.version_id = p.current_version),
    m.aspect_width, m.aspect_height, m.descriptive_json, e.edits_json,
    f.volume_id, p.availability, c.store,
    r.cache_key, r.pipeline_version, r.origin, r.width, r.height, r.byte_size,
    r.source_fingerprint, r.edit_revision, r.store,
    p.keywords_origin,
    (SELECT group_concat(pk.keyword_id) FROM photo_keywords pk WHERE pk.photo_id = p.id),
    (SELECT COUNT(*) FROM versions vc WHERE vc.photo_id = p.id)
    FROM photos p
    JOIN folders f ON f.id = p.folder_id
    JOIN volumes v ON v.id = f.volume_id
    LEFT JOIN photo_metadata m ON m.photo_id = p.id
    LEFT JOIN photo_descriptive_edits e ON e.photo_id = p.id
    LEFT JOIN preview_cache c ON c.version_id = p.current_version AND c.kind = 'thumbnail'
    LEFT JOIN preview_cache r ON r.version_id = p.current_version AND r.kind = 'preview'";

impl Library {
    /// Opens or creates a catalog and migrates every component.
    pub fn open(path: &Path) -> Result<Self, CatalogError> {
        Ok(Self {
            connection: open_connection(path)?,
        })
    }

    /// The distinct camera makes and models of the photos in an open catalog,
    /// including offline photos. Uses a read-only connection for background work.
    pub fn camera_models(path: &Path) -> Result<Vec<(String, String)>, CatalogError> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let mut query = connection.prepare(
            "SELECT DISTINCT trim(coalesce(make, '')), trim(model)
             FROM photo_metadata WHERE trim(model) <> '' ORDER BY 1, 2",
        )?;
        Ok(query
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?)
    }

    /// The migrated version of the `library` component.
    pub fn library_component_version(&self) -> Result<i64, CatalogError> {
        component_version(&self.connection, LIBRARY_COMPONENT).map_err(Into::into)
    }

    /// Records `path` as a library root (or touches an existing one) and
    /// moves it to the front of the recent list. A reachable path is
    /// canonicalized; an unreachable one (an unmounted volume) is kept as
    /// given so its photos can still be browsed offline. The root is filed
    /// under the volume that holds it (see [`crate::volumes`]); a
    /// `/Volumes/<name>` the catalog does not know yet becomes a volume of
    /// kind `unknown`, which the volume monitor identifies. Touches the file
    /// system (to canonicalize), so it must not run on the UI thread.
    pub fn open_root(&mut self, path: &Path) -> Result<LibraryRoot, CatalogError> {
        let (path, reachable) = match std::fs::canonicalize(path) {
            Ok(canonical) => (canonical, true),
            Err(_) => (path.to_path_buf(), false),
        };
        self.open_root_at(&path, reachable)
    }

    /// [`Library::open_root`] for a path the caller already resolved (for
    /// example with a deadline), without touching the file system.
    /// `reachable` says whether it was found: a new volume for it starts
    /// online if so.
    pub fn open_root_at(
        &mut self,
        path: &Path,
        reachable: bool,
    ) -> Result<LibraryRoot, CatalogError> {
        let text = utf8(path)?.trim_end_matches('/').to_owned();
        let text = if text.is_empty() {
            "/".to_owned()
        } else {
            text
        };
        let transaction = self.connection.transaction()?;
        let located = locate_or_create(&transaction, &text, reachable)?;
        let root = upsert_root(&transaction, &located)?;
        transaction.commit()?;
        Ok(root)
    }

    /// Library roots, most recently opened first. Roots a Lightroom import
    /// recorded and that were never opened are not among them.
    pub fn recent_roots(&self, limit: usize) -> Result<Vec<LibraryRoot>, CatalogError> {
        let mut statement = self.connection.prepare_cached(&format!(
            "SELECT {ROOT_COLUMNS} FROM library_roots WHERE last_opened_unix_ms > 0
             ORDER BY last_opened_unix_ms DESC, id DESC LIMIT ?1"
        ))?;
        let rows =
            statement.query_map([i64::try_from(limit).unwrap_or(i64::MAX)], root_from_row)?;
        rows.collect::<Result<_, _>>().map_err(Into::into)
    }

    /// Starts recording a scan of `root`.
    pub fn begin_scan(&mut self, root: RootId) -> Result<ScanId, CatalogError> {
        let transaction = self.connection.transaction()?;
        let located = root_location(&transaction, root)?;
        let folder = folder_row(&transaction, &mut HashMap::new(), &located)?;
        transaction.execute(
            "INSERT INTO scans (root_id, folder_id, started_unix_ms) VALUES (?1, ?2, ?3)",
            params![root.0, folder, unix_time_ms()],
        )?;
        let scan = ScanId(transaction.last_insert_rowid());
        transaction.commit()?;
        Ok(scan)
    }

    /// The time from which the decoder has supported what `version` names:
    /// unsupported photos indexed earlier deserve another read. The first
    /// call with a newer version records it with the current time; later
    /// calls return that time, so each photo is retried once per version.
    pub fn support_epoch(&mut self, version: u32) -> Result<i64, CatalogError> {
        let stored = self.library_setting(SUPPORT_KEY)?.and_then(|value| {
            let (stored, since) = value.split_once(':')?;
            Some((stored.parse::<u32>().ok()?, since.parse::<i64>().ok()?))
        });
        if let Some((stored, since)) = stored
            && stored >= version
        {
            return Ok(since);
        }
        let now = unix_time_ms();
        self.set_library_setting(SUPPORT_KEY, &format!("{version}:{now}"))?;
        Ok(now)
    }

    /// Records files found by `scan` in one transaction. New paths get new
    /// photo ids; known paths keep theirs (with culling and edits) and are
    /// marked present and seen. Paths are filed under the scanned root's
    /// volume, so a photo is found by `(folder, file name)` on that volume
    /// even when another volume shares its mount path. A changed file identity
    /// resets the photo to pending; its previous metadata and thumbnail stay
    /// in the catalog until the new results replace them.
    ///
    /// A file an Add import left out (see [`Library::record_import_choice`])
    /// is skipped while the catalog does not have it.
    pub fn register(
        &mut self,
        scan: ScanId,
        files: &[SourceFile],
    ) -> Result<Vec<Registered>, CatalogError> {
        Ok(self
            .register_files(scan, files, ScanRegistration::All, &HashMap::new())?
            .0)
    }

    /// Like [`Library::register`], but keep a photo indexed if only its
    /// change time differs and its fingerprint still matches. The callback
    /// must sample the discovered file version, and runs outside the write
    /// transaction. The count is how many new files a check left unregistered
    /// (not counting files already excluded by an import).
    pub fn register_scanned(
        &mut self,
        scan: ScanId,
        files: &[SourceFile],
        registration: ScanRegistration<'_>,
        fingerprint: impl FnMut(&SourceFile) -> Option<String>,
    ) -> Result<(Vec<Registered>, u64), CatalogError> {
        let fingerprints = self.sample_change_times(scan, files, fingerprint)?;
        self.register_files(scan, files, registration, &fingerprints)
    }

    fn sample_change_times<'a>(
        &self,
        scan: ScanId,
        files: &'a [SourceFile],
        mut fingerprint: impl FnMut(&SourceFile) -> Option<String>,
    ) -> Result<ScanFingerprints<'a>, CatalogError> {
        let root = scan_root(&self.connection, scan)?;
        let mut select = self.connection.prepare_cached(
            "SELECT p.change_token FROM photos p JOIN folders f ON f.id = p.folder_id
             WHERE f.volume_id = ?1 AND f.relative_path = ?2 AND p.file_name = ?3
               AND p.byte_size = ?4 AND p.modified_ns = ?5 AND p.change_token != ?6
               AND p.index_state = 'indexed' AND p.fingerprint IS NOT NULL",
        )?;
        let mut fingerprints = HashMap::new();
        for file in files {
            let parent = file
                .path
                .parent()
                .and_then(Path::to_str)
                .unwrap_or_default();
            let Some(relative) = relative_to(&root.mount, parent) else {
                continue;
            };
            let size = i64::try_from(file.identity.byte_size)
                .map_err(|_| CatalogError::InvalidValue("byte_size"))?;
            let token: Option<String> = select
                .query_row(
                    params![
                        root.volume.0,
                        relative,
                        file_name_text(&file.path),
                        size,
                        file.identity.modified_ns,
                        file.identity.change_token
                    ],
                    |row| row.get(0),
                )
                .optional()?;
            if token.is_some_and(|token| same_file_id(&token, &file.identity.change_token))
                && let Some(sample) = fingerprint(file)
            {
                fingerprints.insert((file.path.as_path(), &file.identity), sample);
            }
        }
        Ok(fingerprints)
    }

    /// Deletes the photos among `ids` that `scan` itself just created and
    /// that are still waiting to be indexed: rows for files that went away
    /// between the walk listing them and registering them. Move to Trash
    /// and the share holding folder move a file first and remove its photo
    /// after, so a walk that listed the file before the move must not bring
    /// it back as a new photo. Returns how many went.
    pub fn forget_vanished(
        &mut self,
        scan: ScanId,
        ids: &[PhotoId],
    ) -> Result<usize, CatalogError> {
        let transaction = self.connection.transaction()?;
        let mut forgotten = 0;
        for id in ids {
            forgotten += transaction.execute(
                "DELETE FROM photos
                 WHERE id = ?1 AND seen_scan = ?2 AND index_state = 'pending'
                   AND created_unix_ms >= (SELECT started_unix_ms FROM scans WHERE id = ?2)",
                params![id.as_str(), scan.0],
            )?;
        }
        transaction.commit()?;
        Ok(forgotten)
    }

    fn register_files(
        &mut self,
        scan: ScanId,
        files: &[SourceFile],
        registration: ScanRegistration<'_>,
        fingerprints: &ScanFingerprints<'_>,
    ) -> Result<(Vec<Registered>, u64), CatalogError> {
        let transaction = self.connection.transaction()?;
        let now = unix_time_ms();
        let root = scan_root(&transaction, scan)?;
        let mut folders = HashMap::new();
        let mut registered = Vec::with_capacity(files.len());
        let mut exclusions = (!matches!(registration, ScanRegistration::Chosen)
            && crate::imports::any_excluded(&transaction)?)
        .then(crate::imports::ExclusionCache::default);
        let mut new = 0_u64;
        for file in files {
            let text = utf8(&file.path)?;
            let parent = file
                .path
                .parent()
                .and_then(Path::to_str)
                .unwrap_or_default();
            let located = match relative_to(&root.mount, parent) {
                Some(relative) => Located {
                    relative,
                    ..root.clone()
                },
                None => locate_or_create(&transaction, parent, true)?,
            };
            let name = file_name_text(&file.path);
            let excluded = match exclusions.as_mut() {
                Some(cache) => cache
                    .get(&transaction, located.volume)?
                    .file(&join_relative(&located.relative, name)),
                None => false,
            };
            if (excluded
                || matches!(registration, ScanRegistration::Known(moved) if !moved.contains(&file.path)))
                && photo_at(&transaction, &file.path)?.is_none()
            {
                if !excluded {
                    new += 1;
                }
                continue;
            }
            let folder = folder_row(&transaction, &mut folders, &located)?;
            let existing = transaction
                .prepare_cached(
                    "SELECT id, byte_size, modified_ns, change_token, index_state, fingerprint
                     FROM photos WHERE folder_id = ?1 AND file_name = ?2",
                )?
                .query_row(params![folder, name], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        identity_columns(row, 1)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, Option<String>>(5)?,
                    ))
                })
                .optional()?;
            let byte_size = i64::try_from(file.identity.byte_size)
                .map_err(|_| CatalogError::InvalidValue("byte_size"))?;
            let (id, needs_index) = match existing {
                None => {
                    let id = uuid::Uuid::new_v4().to_string();
                    transaction.execute(
                        "INSERT INTO photos (
                             id, source_path, folder_id, file_name, format, byte_size,
                             modified_ns, change_token, availability, index_state,
                             seen_scan, created_unix_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'online', 'pending', ?9, ?10)",
                        params![
                            id,
                            text,
                            folder,
                            name,
                            format_of(&file.path),
                            byte_size,
                            file.identity.modified_ns,
                            file.identity.change_token,
                            scan.0,
                            now
                        ],
                    )?;
                    (id, true)
                }
                Some((id, Some(identity), state, fingerprint))
                    if identity == file.identity
                        || (state == IndexState::Indexed.as_sql()
                            && identity.differs_only_in_change_time(&file.identity)
                            && fingerprint.as_ref().is_some_and(|stored| {
                                fingerprints.get(&(file.path.as_path(), &file.identity))
                                    == Some(stored)
                            })) =>
                {
                    transaction.execute(
                        "UPDATE photos SET
                             availability = 'online', missing_unix_ms = NULL,
                             seen_scan = MAX(COALESCE(seen_scan, 0), ?2),
                             change_token = ?3
                         WHERE id = ?1",
                        params![id, scan.0, file.identity.change_token],
                    )?;
                    let pending = state == IndexState::Pending.as_sql();
                    (id, pending)
                }
                Some((id, _, _, _)) => {
                    transaction.execute(
                        "UPDATE photos SET
                             byte_size = ?2, modified_ns = ?3, change_token = ?4,
                             fingerprint = NULL, availability = 'online', missing_unix_ms = NULL,
                             index_state = 'pending', index_message = NULL,
                             seen_scan = MAX(COALESCE(seen_scan, 0), ?5)
                         WHERE id = ?1",
                        params![
                            id,
                            byte_size,
                            file.identity.modified_ns,
                            file.identity.change_token,
                            scan.0
                        ],
                    )?;
                    (id, true)
                }
            };
            registered.push((PhotoId(id), needs_index));
        }
        for folder in folders.values() {
            transaction.execute(
                "UPDATE folders SET missing_unix_ms = NULL
                 WHERE id = ?1 AND missing_unix_ms IS NOT NULL",
                [folder],
            )?;
        }
        transaction.execute(
            "UPDATE scans SET discovered = discovered + ?2 WHERE id = ?1",
            params![scan.0, i64::try_from(registered.len()).unwrap_or(i64::MAX)],
        )?;
        let mut result = Vec::with_capacity(registered.len());
        for (id, needs_index) in registered {
            let extractor_version = transaction
                .query_row(
                    "SELECT extractor_version FROM photo_metadata WHERE photo_id = ?1",
                    [id.as_str()],
                    |row| row.get::<_, i64>(0),
                )
                .optional()?
                .and_then(|version| u32::try_from(version).ok());
            let indexed_unix_ms = transaction.query_row(
                "SELECT indexed_unix_ms FROM photos WHERE id = ?1",
                [id.as_str()],
                |row| row.get::<_, Option<i64>>(0),
            )?;
            let photo = query_photo(&transaction, &id)?.ok_or(CatalogError::UnknownPhoto(id))?;
            result.push(Registered {
                photo,
                needs_index,
                extractor_version,
                indexed_unix_ms,
            });
        }
        transaction.commit()?;
        Ok((result, new))
    }

    /// Applies indexing results in one transaction and returns the photos
    /// that changed. Results whose identity no longer matches are skipped.
    pub fn record_indexed(
        &mut self,
        scan: ScanId,
        results: &[IndexedPhoto],
    ) -> Result<Vec<LibraryPhoto>, CatalogError> {
        let transaction = self.connection.transaction()?;
        let now = unix_time_ms();
        let mut applied = Vec::with_capacity(results.len());
        let (mut indexed, mut failed) = (0_i64, 0_i64);
        for result in results {
            let (state, message) = match &result.outcome {
                IndexOutcome::Indexed { .. } => (IndexState::Indexed, None),
                IndexOutcome::Unsupported { message, .. } => {
                    (IndexState::Unsupported, Some(message.as_str()))
                }
                IndexOutcome::Failed(message) => (IndexState::Failed, Some(message.as_str())),
            };
            let changed = transaction.execute(
                "UPDATE photos SET
                     fingerprint = ?5, index_state = ?6, index_message = ?7, indexed_unix_ms = ?8
                 WHERE id = ?1 AND byte_size = ?2 AND modified_ns = ?3 AND change_token = ?4",
                params![
                    result.id.as_str(),
                    i64::try_from(result.identity.byte_size)
                        .map_err(|_| CatalogError::InvalidValue("byte_size"))?,
                    result.identity.modified_ns,
                    result.identity.change_token,
                    result.fingerprint,
                    state.as_sql(),
                    message,
                    now
                ],
            )?;
            if changed == 0 {
                continue;
            }
            if let IndexOutcome::Indexed {
                extractor_version,
                metadata,
                details,
                thumbnail,
            } = &result.outcome
            {
                let previous: Option<Option<String>> = transaction
                    .prepare_cached(
                        "SELECT descriptive_json FROM photo_metadata WHERE photo_id = ?1",
                    )?
                    .query_row([result.id.as_str()], |row| row.get(0))
                    .optional()?;
                let fallback;
                let details = match details.as_deref() {
                    Some(details)
                        if crate::sidecars::is_catalog_output(
                            &transaction,
                            &result.id,
                            details,
                        )? =>
                    {
                        // Rebuilding a preview or re-extracting the original
                        // must not turn our own sidecar into the undo baseline.
                        fallback = PhotoDetails {
                            sidecar: query_photo_details(&transaction, &result.id)?
                                .and_then(|previous| previous.sidecar),
                            ..details.clone()
                        };
                        Some(&fallback)
                    }
                    details => details,
                };
                let file = details.map(PhotoDetails::descriptive);
                if previous.is_none()
                    && let Some(file) = &file
                {
                    crate::sidecars::adopt_culling(&transaction, &result.id, file)?;
                }
                adopt_file_keywords(
                    &transaction,
                    &result.id,
                    previous
                        .as_ref()
                        .and_then(|json| json.as_deref().and_then(Descriptive::decode))
                        .as_ref(),
                    file.as_ref(),
                    previous.is_none(),
                )?;
                upsert_metadata(
                    &transaction,
                    &result.id,
                    *extractor_version,
                    metadata,
                    details,
                )?;
                crate::sidecars::record_stamps(
                    &transaction,
                    &result.id,
                    details.map_or(&[], |details| details.sidecar_stamps.as_slice()),
                )?;
                record_thumbnail(&transaction, &result.id, thumbnail.as_ref(), now)?;
                indexed += 1;
            } else {
                // An unsupported file's embedded preview replaces its
                // thumbnail; without one, a thumbnail it has (Lightroom's)
                // stays.
                if let IndexOutcome::Unsupported {
                    thumbnail: Some(entry),
                    ..
                } = &result.outcome
                {
                    upsert_cache_entry(&transaction, &result.id, entry, now)?;
                }
                failed += 1;
            }
            applied.push(result.id.clone());
        }
        // The other half of a move (#227 step 4): a missing photo with the
        // same name, size, fingerprint and capture time.
        crate::relink::detect_found(&transaction, &applied)?;
        transaction.execute(
            "UPDATE scans SET indexed = indexed + ?2, failed = failed + ?3 WHERE id = ?1",
            params![scan.0, indexed, failed],
        )?;
        let mut photos = Vec::with_capacity(applied.len());
        for id in applied {
            if let Some(photo) = query_photo(&transaction, &id)? {
                photos.push(photo);
            }
        }
        transaction.commit()?;
        Ok(photos)
    }

    /// Records `entry` as the thumbnail of `id`'s current version, made
    /// again from its file because the cached one was gone. Applied only if
    /// the photo still has that file: the same `identity` and the
    /// fingerprint `entry` was made from. Returns the photo as it is now,
    /// or `None` when nothing was recorded.
    pub fn replace_thumbnail(
        &mut self,
        id: &PhotoId,
        identity: &FileIdentity,
        entry: &CacheEntry,
    ) -> Result<Option<LibraryPhoto>, CatalogError> {
        let transaction = self.connection.transaction()?;
        let same_file = transaction
            .query_row(
                "SELECT 1 FROM photos
                 WHERE id = ?1 AND byte_size = ?2 AND modified_ns = ?3 AND change_token = ?4
                     AND fingerprint = ?5",
                params![
                    id.as_str(),
                    i64::try_from(identity.byte_size)
                        .map_err(|_| CatalogError::InvalidValue("byte_size"))?,
                    identity.modified_ns,
                    identity.change_token,
                    entry.source_fingerprint,
                ],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !same_file {
            return Ok(None);
        }
        record_thumbnail(&transaction, id, Some(entry), unix_time_ms())?;
        let photo = query_photo(&transaction, id)?;
        transaction.commit()?;
        Ok(photo)
    }

    /// Records how `scan` ended and returns the photos that became missing.
    /// Same as [`Self::finish_scan_skipping`] with no unlisted folders.
    pub fn finish_scan(
        &mut self,
        scan: ScanId,
        outcome: ScanOutcome,
    ) -> Result<Vec<LibraryPhoto>, CatalogError> {
        self.finish_scan_skipping(scan, outcome, &[])
    }

    /// Records how `scan` ended and returns the photos that became missing:
    /// after a completed or partial scan, every present photo under the
    /// root that the scan did not see, except under `unlisted` (folders the
    /// scan could not list, for any reason); after a folder-missing scan,
    /// every photo under the root. Every other outcome writes no
    /// availability, so an interrupted scan or an absent volume never hides
    /// photos; neither does any outcome while the root's volume is not
    /// online (it is recorded as volume-offline).
    pub fn finish_scan_skipping(
        &mut self,
        scan: ScanId,
        outcome: ScanOutcome,
        unlisted: &[PathBuf],
    ) -> Result<Vec<LibraryPhoto>, CatalogError> {
        let transaction = self.connection.transaction()?;
        let root = scan_root(&transaction, scan)?;
        let now = unix_time_ms();
        let (lower, upper) = relative_subtree_bounds(&root.relative);
        // A volume that went away during the walk (the monitor already
        // marked it) is not evidence of anything missing.
        let volume_online: bool = transaction.query_row(
            "SELECT state = 'online' FROM volumes WHERE id = ?1",
            [root.volume.value()],
            |row| row.get(0),
        )?;
        let outcome = match outcome {
            ScanOutcome::Completed | ScanOutcome::Partial | ScanOutcome::FolderMissing
                if !volume_online =>
            {
                ScanOutcome::VolumeOffline
            }
            outcome => outcome,
        };
        let missing: Vec<String> = match outcome {
            ScanOutcome::Completed | ScanOutcome::Partial | ScanOutcome::FolderMissing => {
                let only_unseen = outcome != ScanOutcome::FolderMissing;
                let skipped: Vec<String> = unlisted
                    .iter()
                    .filter_map(|path| relative_to(&root.mount, path.to_str()?))
                    .collect();
                let candidates: Vec<(String, String)> = {
                    let mut statement = transaction.prepare(
                        "SELECT p.id, f.relative_path FROM photos p
                         JOIN folders f ON f.id = p.folder_id
                         WHERE f.volume_id = ?1
                           AND (?2 = '' OR f.relative_path = ?2
                                OR (f.relative_path > ?3 AND f.relative_path < ?4))
                           AND p.availability = 'online'
                           AND (?6 = 0 OR p.seen_scan IS NULL OR p.seen_scan < ?5)",
                    )?;
                    statement
                        .query_map(
                            params![
                                root.volume.value(),
                                root.relative,
                                lower,
                                upper,
                                scan.0,
                                only_unseen
                            ],
                            |row| Ok((row.get(0)?, row.get(1)?)),
                        )?
                        .collect::<Result<_, _>>()?
                };
                let mut statement = transaction.prepare(
                    "UPDATE photos SET availability = 'missing', missing_unix_ms = ?2
                     WHERE id = ?1",
                )?;
                let mut missing = Vec::new();
                for (id, folder) in candidates {
                    if skipped.iter().any(|skipped| within(&folder, skipped)) {
                        continue;
                    }
                    statement.execute(params![id, now])?;
                    missing.push(id);
                }
                if outcome == ScanOutcome::FolderMissing {
                    transaction.execute(
                        "UPDATE folders SET missing_unix_ms = ?5
                         WHERE volume_id = ?1 AND missing_unix_ms IS NULL
                           AND (?2 = '' OR relative_path = ?2
                                OR (relative_path > ?3 AND relative_path < ?4))",
                        params![root.volume.value(), root.relative, lower, upper, now],
                    )?;
                }
                crate::relink::detect_missing(&transaction, &missing)?;
                missing
            }
            ScanOutcome::Cancelled
            | ScanOutcome::Failed
            | ScanOutcome::VolumeOffline
            | ScanOutcome::NoAccess => Vec::new(),
        };
        transaction.execute(
            "UPDATE scans SET finished_unix_ms = ?2, outcome = ?3 WHERE id = ?1",
            params![scan.0, now, outcome.as_sql()],
        )?;
        let mut photos = Vec::with_capacity(missing.len());
        for id in missing {
            if let Some(photo) = query_photo(&transaction, &PhotoId(id))? {
                photos.push(photo);
            }
        }
        transaction.commit()?;
        Ok(photos)
    }

    /// The recorded counters and outcome of a scan.
    pub fn scan_summary(
        &self,
        scan: ScanId,
    ) -> Result<(ScanSummary, Option<String>), CatalogError> {
        self.connection
            .query_row(
                "SELECT discovered, indexed, failed, outcome FROM scans WHERE id = ?1",
                [scan.0],
                |row| {
                    Ok((
                        ScanSummary {
                            discovered: row.get::<_, i64>(0)?.max(0) as u64,
                            indexed: row.get::<_, i64>(1)?.max(0) as u64,
                            failed: row.get::<_, i64>(2)?.max(0) as u64,
                        },
                        row.get(3)?,
                    ))
                },
            )
            .optional()?
            .ok_or(CatalogError::UnknownScan(scan))
    }

    /// Every photo at or below `root` matching `filter`, in path order
    /// (component-wise, so a folder's photos stay together). `root` is
    /// looked up on the volume that holds it (an online one, if two share
    /// its mount path). Reads only the catalog, never the originals.
    pub fn photos_under(
        &self,
        root: &Path,
        filter: &PhotoFilter,
    ) -> Result<Vec<LibraryPhoto>, CatalogError> {
        match candidates(&self.connection, utf8(root)?)?
            .into_iter()
            .next()
        {
            Some((located, _)) => self.photos_in(&located, filter),
            None => Ok(Vec::new()),
        }
    }

    /// Every photo under a catalogued folder matching `filter`, as
    /// [`Self::photos_under`] orders them.
    pub fn photos_in_root(
        &self,
        root: RootId,
        filter: &PhotoFilter,
    ) -> Result<Vec<LibraryPhoto>, CatalogError> {
        let located = root_location(&self.connection, root)?;
        self.photos_in(&located, filter)
    }

    fn photos_in(
        &self,
        located: &Located,
        filter: &PhotoFilter,
    ) -> Result<Vec<LibraryPhoto>, CatalogError> {
        let (lower, upper) = relative_subtree_bounds(&located.relative);
        self.photos_where(
            "f.volume_id = ?1
             AND (?2 = '' OR f.relative_path = ?2
                  OR (f.relative_path > ?3 AND f.relative_path < ?4))",
            vec![
                Box::new(located.volume.value()),
                Box::new(located.relative.clone()),
                Box::new(lower),
                Box::new(upper),
            ],
            filter,
        )
    }

    /// Every photo in the catalog matching `filter`, in path order: the
    /// All Photos source (#228).
    pub fn all_photos(&self, filter: &PhotoFilter) -> Result<Vec<LibraryPhoto>, CatalogError> {
        self.photos_where("1", Vec::new(), filter)
    }

    /// How many photos the catalog has: All Photos' count in the sidebar.
    pub fn photo_count(&self) -> Result<u64, CatalogError> {
        let count: i64 = self
            .connection
            .prepare_cached("SELECT COUNT(*) FROM photos")?
            .query_row([], |row| row.get(0))?;
        Ok(count.max(0) as u64)
    }

    /// The photos for which `condition` (SQL over `p`, `f` and `v`, with
    /// `values` bound as ?1, ?2, …) holds and that match `filter`, in path
    /// order.
    pub(crate) fn photos_where(
        &self,
        condition: &str,
        mut values: Vec<Box<dyn ToSql>>,
        filter: &PhotoFilter,
    ) -> Result<Vec<LibraryPhoto>, CatalogError> {
        let mut sql = format!("SELECT {PHOTO_COLUMNS} WHERE ({condition})");
        if !filter.flags.is_empty() {
            sql.push_str(" AND p.flag IN (");
            push_placeholders(&mut sql, values.len(), filter.flags.len());
            values.extend(
                filter
                    .flags
                    .iter()
                    .map(|flag| Box::new(flag.as_sql()) as Box<dyn ToSql>),
            );
        }
        if filter.min_rating > 0 {
            values.push(Box::new(i64::from(filter.min_rating)));
            sql.push_str(&format!(" AND p.rating >= ?{}", values.len()));
        }
        if !filter.color_labels.is_empty() {
            sql.push_str(" AND p.color_label IN (");
            push_placeholders(&mut sql, values.len(), filter.color_labels.len());
            values.extend(
                filter
                    .color_labels
                    .iter()
                    .map(|label| Box::new(label.as_sql()) as Box<dyn ToSql>),
            );
        }
        if filter.unreviewed_only {
            sql.push_str(" AND p.culled_unix_ms IS NULL");
        }
        if let Some(availability) = filter.availability {
            values.push(Box::new(availability.as_str()));
            sql.push_str(&format!(" AND {AVAILABILITY_SQL} = ?{}", values.len()));
        }
        for keyword in &filter.keywords {
            values.push(Box::new(keyword.value()));
            sql.push_str(&format!(
                " AND p.id IN (SELECT photo_id FROM photo_keywords WHERE keyword_id IN ({}))",
                keyword_subtree_sql(values.len())
            ));
        }
        let tree = read_tree(&self.connection)?;
        let mut statement = self.connection.prepare(&sql)?;
        let mut rows = statement.query(params_from_iter(values.iter()))?;
        let mut photos = Vec::new();
        while let Some(row) = rows.next()? {
            let mut photo = photo_from_row(row)?;
            tree.annotate(&mut photo);
            if filter.matches_description(&photo) {
                photos.push(photo);
            }
        }
        photos.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(photos)
    }

    /// The current row of each known id, in the given order (once each),
    /// read a few hundred at a time.
    pub fn photos(&self, ids: &[PhotoId]) -> Result<Vec<LibraryPhoto>, CatalogError> {
        const CHUNK: usize = 500;
        let mut read: HashMap<PhotoId, LibraryPhoto> = HashMap::with_capacity(ids.len());
        for chunk in ids.chunks(CHUNK) {
            let marks = vec!["?"; chunk.len()].join(", ");
            let mut statement = self
                .connection
                .prepare_cached(&format!("SELECT {PHOTO_COLUMNS} WHERE p.id IN ({marks})"))?;
            let mut rows = statement.query(params_from_iter(chunk.iter().map(PhotoId::as_str)))?;
            while let Some(row) = rows.next()? {
                let photo = photo_from_row(row)?;
                read.insert(photo.id.clone(), photo);
            }
        }
        let mut photos: Vec<LibraryPhoto> = ids.iter().filter_map(|id| read.remove(id)).collect();
        annotate_rows(&self.connection, &mut photos)?;
        Ok(photos)
    }

    pub fn photo(&self, id: &PhotoId) -> Result<Option<LibraryPhoto>, CatalogError> {
        query_photo(&self.connection, id)
    }

    /// The capture facts of each id whose metadata has been read, a few
    /// hundred at a time: far less to read than [`Self::photos`].
    pub fn capture_facts(
        &self,
        ids: &[PhotoId],
    ) -> Result<HashMap<PhotoId, CaptureFacts>, CatalogError> {
        const CHUNK: usize = 500;
        let mut facts = HashMap::with_capacity(ids.len());
        for chunk in ids.chunks(CHUNK) {
            let marks = vec!["?"; chunk.len()].join(", ");
            let mut statement = self.connection.prepare_cached(&format!(
                "SELECT photo_id, capture_time, model FROM photo_metadata \
                 WHERE photo_id IN ({marks})"
            ))?;
            let mut rows = statement.query(params_from_iter(chunk.iter().map(PhotoId::as_str)))?;
            while let Some(row) = rows.next()? {
                facts.insert(
                    PhotoId::from_catalog(row.get::<_, String>(0)?),
                    CaptureFacts {
                        capture_time: row.get(1)?,
                        camera: row.get(2)?,
                    },
                );
            }
        }
        Ok(facts)
    }

    /// The shared photo data with the thumbnail and preview of one exact version.
    pub fn version_photo(
        &self,
        version: &crate::VersionId,
    ) -> Result<Option<LibraryPhoto>, CatalogError> {
        let columns = PHOTO_COLUMNS.replace("p.current_version", "?1");
        let mut statement = self.connection.prepare_cached(&format!(
            "SELECT {columns} WHERE p.id = (SELECT photo_id FROM versions WHERE id = ?1)"
        ))?;
        let mut rows = statement.query([version.as_str()])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let mut photo = [photo_from_row(row)?];
        annotate_rows(&self.connection, &mut photo)?;
        let [photo] = photo;
        Ok(Some(photo))
    }

    /// The full read-only metadata (#191) the indexer stored for `id`, read
    /// on demand (the Info panel) rather than with every grid row. `None`
    /// when there is none yet (not indexed, or indexed by an extractor
    /// before version 3) or the stored document cannot be decoded.
    pub fn photo_details(&self, id: &PhotoId) -> Result<Option<PhotoDetails>, CatalogError> {
        query_photo_details(&self.connection, id)
    }

    /// Writes each photo's complete descriptive edits atomically (#191):
    /// for an edit applied to a selection, and for undo and redo. Empty edits
    /// remove the photo's row, so it shows the file's values again. Nothing
    /// is ever written into the originals.
    pub fn set_descriptive_edits(
        &mut self,
        edits: &[(PhotoId, DescriptiveEdits)],
    ) -> Result<(), CatalogError> {
        let transaction = self.connection.transaction()?;
        let now = unix_time_ms();
        {
            let mut exists = transaction.prepare("SELECT 1 FROM photos WHERE id = ?1")?;
            let mut upsert = transaction.prepare(
                "INSERT INTO photo_descriptive_edits (photo_id, edits_json, updated_unix_ms)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(photo_id) DO UPDATE SET
                     edits_json = excluded.edits_json,
                     updated_unix_ms = excluded.updated_unix_ms",
            )?;
            let mut delete =
                transaction.prepare("DELETE FROM photo_descriptive_edits WHERE photo_id = ?1")?;
            for (id, photo_edits) in edits {
                if !exists.exists([id.as_str()])? {
                    return Err(CatalogError::UnknownPhoto(id.clone()));
                }
                // Keywords live in the tree (#228), never in the edits.
                let mut photo_edits = photo_edits.clone();
                photo_edits.keywords = None;
                if photo_edits.is_empty() {
                    delete.execute([id.as_str()])?;
                } else {
                    upsert.execute(params![id.as_str(), photo_edits.encode(), now])?;
                }
            }
        }
        crate::sidecars::mark_edited(&transaction, edits.iter().map(|(id, _)| id))?;
        transaction.commit()?;
        Ok(())
    }

    /// The name of every keyword in the tree, once each ignoring case,
    /// sorted ignoring case.
    pub fn descriptive_keywords(&self) -> Result<Vec<String>, CatalogError> {
        let tree = read_tree(&self.connection)?;
        let mut keywords =
            normalize_keywords(tree.keywords().iter().map(|keyword| keyword.name.as_str()));
        keywords.sort_by_cached_key(|keyword| keyword.to_lowercase());
        Ok(keywords)
    }

    /// Sets the flag of every photo in `ids` atomically.
    pub fn set_flag(&mut self, ids: &[PhotoId], flag: Flag) -> Result<(), CatalogError> {
        self.set_culling_column(ids, "flag", flag.as_sql())
    }

    /// Sets a 0..=5 star rating (0 clears it) on every photo in `ids`.
    pub fn set_rating(&mut self, ids: &[PhotoId], rating: u8) -> Result<(), CatalogError> {
        if rating > 5 {
            return Err(CatalogError::InvalidValue("rating"));
        }
        self.set_culling_column(ids, "rating", i64::from(rating))
    }

    pub fn set_color_label(
        &mut self,
        ids: &[PhotoId],
        label: ColorLabel,
    ) -> Result<(), CatalogError> {
        self.set_culling_column(ids, "color_label", label.as_sql())
    }

    /// Writes each photo's complete culling state atomically, for undo and
    /// redo. A state that was never reviewed clears the review time, so an
    /// undone first decision makes the photo unreviewed again; a reviewed one
    /// keeps its recorded time (or gets the current one).
    pub fn restore_culling(&mut self, states: &[(PhotoId, Culling)]) -> Result<(), CatalogError> {
        if states.iter().any(|(_, culling)| culling.rating > 5) {
            return Err(CatalogError::InvalidValue("rating"));
        }
        let transaction = self.connection.transaction()?;
        let now = unix_time_ms();
        {
            let mut statement = transaction.prepare(
                "UPDATE photos SET flag = ?2, rating = ?3, color_label = ?4,
                     culled_unix_ms = CASE WHEN ?5 THEN COALESCE(culled_unix_ms, ?6) END
                 WHERE id = ?1",
            )?;
            for (id, culling) in states {
                let changed = statement.execute(params![
                    id.as_str(),
                    culling.flag.as_sql(),
                    i64::from(culling.rating),
                    culling.color_label.as_sql(),
                    culling.reviewed,
                    now,
                ])?;
                if changed != 1 {
                    return Err(CatalogError::UnknownPhoto(id.clone()));
                }
            }
        }
        transaction.commit()?;
        Ok(())
    }

    fn set_culling_column(
        &mut self,
        ids: &[PhotoId],
        column: &'static str,
        value: i64,
    ) -> Result<(), CatalogError> {
        let transaction = self.connection.transaction()?;
        let now = unix_time_ms();
        {
            let mut statement = transaction.prepare(&format!(
                "UPDATE photos SET {column} = ?2, culled_unix_ms = ?3 WHERE id = ?1"
            ))?;
            for id in ids {
                if statement.execute(params![id.as_str(), value, now])? != 1 {
                    return Err(CatalogError::UnknownPhoto(id.clone()));
                }
            }
        }
        transaction.commit()?;
        Ok(())
    }
}

fn push_placeholders(sql: &mut String, existing: usize, count: usize) {
    let placeholders: Vec<String> = (1..=count)
        .map(|offset| format!("?{}", existing + offset))
        .collect();
    sql.push_str(&placeholders.join(", "));
    sql.push(')');
}

/// Whether the relative folder path `folder` is `ancestor` or below it.
fn within(folder: &str, ancestor: &str) -> bool {
    ancestor.is_empty()
        || folder == ancestor
        || folder
            .strip_prefix(ancestor)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// A catalogued folder's volume, mount path and relative path.
pub(crate) fn root_location(
    connection: &Connection,
    root: RootId,
) -> Result<Located, CatalogError> {
    connection
        .query_row(
            "SELECT r.volume_id, v.mount_path, r.relative_path
             FROM library_roots r JOIN volumes v ON v.id = r.volume_id WHERE r.id = ?1",
            [root.0],
            |row| {
                Ok(Located {
                    volume: VolumeId(row.get(0)?),
                    mount: row.get(1)?,
                    relative: row.get(2)?,
                })
            },
        )
        .optional()?
        .ok_or(CatalogError::UnknownRoot(root))
}

/// The location of the folder subtree `scan` covers: its root, or the
/// folder below it the scan was started at.
pub(crate) fn scan_root(connection: &Connection, scan: ScanId) -> Result<Located, CatalogError> {
    let (root, folder): (i64, Option<String>) = connection
        .query_row(
            "SELECT s.root_id, f.relative_path FROM scans s
             LEFT JOIN folders f ON f.id = s.folder_id WHERE s.id = ?1",
            [scan.0],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(CatalogError::UnknownScan(scan))?;
    let located = root_location(connection, RootId(root))?;
    Ok(match folder {
        Some(relative) => Located {
            relative,
            ..located
        },
        None => located,
    })
}

pub(crate) fn utf8(path: &Path) -> Result<&str, CatalogError> {
    path.to_str()
        .ok_or_else(|| CatalogError::NonUtf8Path(path.to_path_buf()))
}

fn identity_columns(row: &Row<'_>, start: usize) -> rusqlite::Result<Option<FileIdentity>> {
    let byte_size: Option<i64> = row.get(start)?;
    let modified_ns: Option<i64> = row.get(start + 1)?;
    let change_token: Option<String> = row.get(start + 2)?;
    Ok(match (byte_size, modified_ns, change_token) {
        (Some(byte_size), Some(modified_ns), Some(change_token)) => Some(FileIdentity {
            byte_size: byte_size.max(0) as u64,
            modified_ns,
            change_token,
        }),
        _ => None,
    })
}

pub(crate) fn query_photo(
    connection: &Connection,
    id: &PhotoId,
) -> Result<Option<LibraryPhoto>, CatalogError> {
    let Some(photo) = query_photo_unannotated(connection, id)? else {
        return Ok(None);
    };
    let mut photos = [photo];
    annotate_rows(connection, &mut photos)?;
    let [photo] = photos;
    Ok(Some(photo))
}

/// A photo row with its assigned keyword ids, before
/// [`KeywordTree::annotate`](crate::KeywordTree::annotate).
fn query_photo_unannotated(
    connection: &Connection,
    id: &PhotoId,
) -> Result<Option<LibraryPhoto>, CatalogError> {
    let mut statement =
        connection.prepare_cached(&format!("SELECT {PHOTO_COLUMNS} WHERE p.id = ?1"))?;
    let mut rows = statement.query([id.as_str()])?;
    match rows.next()? {
        Some(row) => Ok(Some(photo_from_row(row)?)),
        None => Ok(None),
    }
}

pub(crate) fn photo_from_row(row: &Row<'_>) -> Result<LibraryPhoto, CatalogError> {
    let availability = Availability::from_sql(&row.get::<_, String>(4)?)?;
    let metadata = if row.get::<_, Option<String>>(15)?.is_some() {
        let exposure_time = match (
            row.get::<_, Option<u32>>(23)?,
            row.get::<_, Option<u32>>(24)?,
        ) {
            (Some(numerator), Some(denominator)) => Some(ExposureTime {
                numerator,
                denominator,
            }),
            _ => None,
        };
        Some(PhotoMetadata {
            capture_time: row.get(16)?,
            capture_utc_offset: row.get(17)?,
            make: row.get(18)?,
            model: row.get(19)?,
            lens: row.get(20)?,
            iso: row.get(21)?,
            f_number: row.get::<_, Option<f64>>(22)?.map(|value| value as f32),
            exposure_time,
            focal_length_mm: row.get::<_, Option<f64>>(25)?.map(|value| value as f32),
            orientation: row.get(26)?,
            width: row.get(27)?,
            height: row.get(28)?,
            in_camera_aspect: match (row.get(38)?, row.get(39)?) {
                (Some(width), Some(height)) => Some((width, height)),
                _ => None,
            },
        })
    } else {
        None
    };
    let thumbnail = cache_entry_columns(row, PreviewKind::Thumbnail, 29, 44)?;
    let preview = cache_entry_columns(row, PreviewKind::Preview, 45, 53)?;
    let rating: i64 = row.get(12)?;
    Ok(LibraryPhoto {
        id: PhotoId(row.get(0)?),
        path: PathBuf::from(row.get::<_, String>(1)?),
        volume: VolumeId(row.get(42)?),
        file_name: row.get(2)?,
        format: row.get(3)?,
        availability,
        missing_when_scanned: row.get::<_, String>(43)? == "missing",
        index_state: IndexState::from_sql(&row.get::<_, String>(5)?)?,
        index_message: row.get(6)?,
        identity: identity_columns(row, 7)?,
        fingerprint: row.get(10)?,
        metadata,
        thumbnail,
        preview,
        culling: Culling {
            flag: Flag::from_sql(row.get(11)?)?,
            rating: u8::try_from(rating).map_err(|_| CatalogError::Corrupt("photos.rating"))?,
            color_label: ColorLabel::from_sql(row.get(13)?)?,
            reviewed: row.get::<_, Option<i64>>(14)?.is_some(),
        },
        has_develop_state: row.get(37)?,
        descriptive: descriptive_record(row.get(40)?, row.get(41)?).map(Box::new),
        keywords: PhotoKeywords {
            origin: KeywordsOrigin::from_sql(&row.get::<_, String>(54)?)?,
            assigned: row
                .get::<_, Option<String>>(55)?
                .map(|ids| {
                    ids.split(',')
                        .filter_map(|id| id.parse().ok().map(KeywordId::from_catalog))
                        .collect()
                })
                .unwrap_or_default(),
            ..PhotoKeywords::default()
        },
        version_count: u32::try_from(row.get::<_, i64>(56)?).unwrap_or(1).max(1),
    })
}

/// A cache entry from eight consecutive columns starting at `start`
/// (key, pipeline version, origin, width, height, size, fingerprint, edit
/// revision) and its store at `store`; `None` when the key is NULL.
fn cache_entry_columns(
    row: &Row<'_>,
    kind: PreviewKind,
    start: usize,
    store: usize,
) -> Result<Option<CacheEntry>, CatalogError> {
    let Some(cache_key) = row.get::<_, Option<String>>(start)? else {
        return Ok(None);
    };
    Ok(Some(CacheEntry {
        kind,
        storage: Storage::from_sql(&row.get::<_, String>(store)?)?,
        cache_key,
        pipeline_version: row.get(start + 1)?,
        origin: PreviewOrigin::from_sql(&row.get::<_, String>(start + 2)?)?,
        width: row.get(start + 3)?,
        height: row.get(start + 4)?,
        byte_size: row.get::<_, i64>(start + 5)?.max(0) as u64,
        source_fingerprint: row.get(start + 6)?,
        edit_revision: row.get(start + 7)?,
    }))
}

/// A photo's descriptive record from its two catalog documents. A document
/// that cannot be decoded reads as absent.
fn descriptive_record(
    file_json: Option<String>,
    edits_json: Option<String>,
) -> Option<DescriptiveRecord> {
    let file = file_json.as_deref().and_then(Descriptive::decode);
    let edits = edits_json.as_deref().and_then(DescriptiveEdits::decode);
    if file.is_none() && edits.is_none() {
        return None;
    }
    Some(DescriptiveRecord::new(
        file.unwrap_or_default(),
        edits.unwrap_or_default(),
    ))
}

pub(crate) fn query_photo_details(
    connection: &Connection,
    id: &PhotoId,
) -> Result<Option<PhotoDetails>, CatalogError> {
    let json: Option<Option<String>> = connection
        .query_row(
            "SELECT details_json FROM photo_metadata WHERE photo_id = ?1",
            [id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(json.flatten().as_deref().and_then(PhotoDetails::decode))
}

fn upsert_metadata(
    transaction: &Transaction<'_>,
    id: &PhotoId,
    extractor_version: u32,
    metadata: &PhotoMetadata,
    details: Option<&PhotoDetails>,
) -> Result<(), CatalogError> {
    if !(1..=8).contains(&metadata.orientation) {
        return Err(CatalogError::InvalidValue("orientation"));
    }
    let positive = |value: Option<f32>| value.filter(|value| value.is_finite() && *value > 0.0);
    let aspect = metadata
        .in_camera_aspect
        .filter(|(width, height)| *width > 0 && *height > 0);
    transaction.execute(
        "INSERT INTO photo_metadata (
             photo_id, extractor_version, capture_time, capture_utc_offset, make, model, lens,
             iso, f_number, exposure_time_num, exposure_time_den, focal_length_mm,
             orientation, width, height, aspect_width, aspect_height, details_json,
             descriptive_json
         ) VALUES (
             ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
             ?19
         )
         ON CONFLICT(photo_id) DO UPDATE SET
             extractor_version = excluded.extractor_version,
             capture_time = excluded.capture_time,
             capture_utc_offset = excluded.capture_utc_offset,
             make = excluded.make,
             model = excluded.model,
             lens = excluded.lens,
             iso = excluded.iso,
             f_number = excluded.f_number,
             exposure_time_num = excluded.exposure_time_num,
             exposure_time_den = excluded.exposure_time_den,
             focal_length_mm = excluded.focal_length_mm,
             orientation = excluded.orientation,
             width = excluded.width,
             height = excluded.height,
             aspect_width = excluded.aspect_width,
             aspect_height = excluded.aspect_height,
             details_json = excluded.details_json,
             descriptive_json = excluded.descriptive_json",
        params![
            id.as_str(),
            extractor_version,
            metadata.capture_time,
            metadata.capture_utc_offset,
            metadata.make,
            metadata.model,
            metadata.lens,
            metadata.iso.filter(|iso| *iso > 0),
            positive(metadata.f_number).map(f64::from),
            metadata
                .exposure_time
                .filter(|time| time.numerator > 0 && time.denominator > 0)
                .map(|time| time.numerator),
            metadata
                .exposure_time
                .filter(|time| time.numerator > 0 && time.denominator > 0)
                .map(|time| time.denominator),
            positive(metadata.focal_length_mm).map(f64::from),
            metadata.orientation,
            metadata.width.filter(|width| *width > 0),
            metadata.height.filter(|height| *height > 0),
            aspect.map(|(width, _)| width),
            aspect.map(|(_, height)| height),
            details
                .filter(|details| !details.is_empty())
                .map(PhotoDetails::encode),
            details
                .map(PhotoDetails::descriptive)
                .filter(|descriptive| !descriptive.is_empty())
                .map(|descriptive| descriptive.encode()),
        ],
    )?;
    Ok(())
}

/// Records the thumbnail of `photo`'s current version, or that it has none.
fn record_thumbnail(
    transaction: &Transaction<'_>,
    photo: &PhotoId,
    thumbnail: Option<&CacheEntry>,
    now: i64,
) -> Result<(), CatalogError> {
    match thumbnail {
        Some(entry) => upsert_cache_entry(transaction, photo, entry, now),
        None => {
            transaction.execute(
                "DELETE FROM preview_cache WHERE kind = 'thumbnail'
                     AND version_id = (SELECT current_version FROM photos WHERE id = ?1)",
                [photo.as_str()],
            )?;
            Ok(())
        }
    }
}

/// Records a cache entry of `id`'s current version.
pub(crate) fn upsert_cache_entry(
    transaction: &Transaction<'_>,
    id: &PhotoId,
    entry: &CacheEntry,
    now: i64,
) -> Result<(), CatalogError> {
    let version = crate::versions::current_version(transaction, id)?;
    upsert_version_cache_entry(transaction, &version, entry, now)
}

pub(crate) fn upsert_version_cache_entry(
    transaction: &Transaction<'_>,
    id: &crate::VersionId,
    entry: &CacheEntry,
    now: i64,
) -> Result<(), CatalogError> {
    if entry.width == 0 || entry.height == 0 || entry.pipeline_version == 0 {
        return Err(CatalogError::InvalidValue("preview_cache dimensions"));
    }
    transaction.execute(
        "INSERT INTO preview_cache (
             version_id, kind, cache_key, pipeline_version, origin, encoding, width, height,
             byte_size, source_fingerprint, edit_revision, created_unix_ms, store, stale
         ) VALUES (?1, ?2, ?3, ?4, ?5, 'jpeg', ?6, ?7, ?8, ?9, ?10, ?11, ?12, 0)
         ON CONFLICT(version_id, kind) DO UPDATE SET
             store = excluded.store,
             stale = 0,
             cache_key = excluded.cache_key,
             pipeline_version = excluded.pipeline_version,
             origin = excluded.origin,
             encoding = excluded.encoding,
             width = excluded.width,
             height = excluded.height,
             byte_size = excluded.byte_size,
             source_fingerprint = excluded.source_fingerprint,
             edit_revision = excluded.edit_revision,
             created_unix_ms = excluded.created_unix_ms",
        params![
            id.as_str(),
            entry.kind.as_sql(),
            entry.cache_key,
            entry.pipeline_version,
            entry.origin.as_sql(),
            entry.width,
            entry.height,
            i64::try_from(entry.byte_size).map_err(|_| CatalogError::InvalidValue("byte_size"))?,
            entry.source_fingerprint,
            entry.edit_revision,
            now,
            entry.storage.as_str(),
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::within;

    #[test]
    fn within_matches_a_folder_and_its_subfolders_only() {
        assert!(within("2024", "2024"));
        assert!(within("2024/sub", "2024"));
        assert!(!within("2024-old", "2024"));
        assert!(!within("20240/sub", "2024"));
        assert!(within("anything", ""));
    }
}
