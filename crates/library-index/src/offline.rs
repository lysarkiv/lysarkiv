//! Offline previews (#227, step 3): the background pass that brings the
//! durable store in line with each volume's preview policy.
//!
//! - **What it does.** [`OfflinePreviews`] runs one thread at utility QoS.
//!   Each pass reads the catalog's plan ([`Library::preview_candidates`])
//!   for every network, external and unknown volume, and for this Mac's
//!   own disks (#441) unless Settings ▸ Previews has them off and none is
//!   stored, then:
//!   1. moves thumbnails of network, external and unknown volumes into the
//!      durable store (or back,
//!      under [`ThumbnailKeeping::Cache`]), embedded and developed, and
//!      deletes durable developed thumbnails no photo uses any more;
//!   2. marks previews stale whose photo's settings changed (the ↻ badge);
//!   3. evicts unpinned previews over the budget, least recently shown
//!      first, never one whose volume is not online (unless Free Space Now
//!      asks);
//!   4. makes the missing pinned previews and re-renders stale ones, for
//!      online volumes, the focused folder first, then (Settings' *All
//!      photos*) previews of this Mac's photos while the budget has room,
//!      until the free-disk guard ([`FREE_SPACE_FLOOR`]) stops it.
//! - **When.** On [`OfflinePreviews::poke`] (a policy, rule, mark or budget
//!   changed, a volume came or went, a scan finished, settings changed);
//!   a newer poke abandons the pass at the next photo and plans again, so
//!   it always follows the latest choice. A foreground scan pauses it.
//! - **Viewed previews.** Grid scrolling never makes one. The stand-in
//!   loader hands over each embedded preview it decodes
//!   ([`OfflinePreviews::capture`]); when the UI really shows a photo large
//!   it calls [`OfflinePreviews::shown`], which stores that capture if the
//!   policy wants it (one encode, no extra read) or just records the time
//!   for the budget's eviction order. An edited photo's preview is rendered
//!   from the file instead (decision 16), as is the embedded one of a photo
//!   on this Mac shown before its stand-in was handed over (#441).
//! - **Render Previews for This Folder** (#526). [`OfflinePreviews::render_folder`]
//!   makes the missing and stale previews of every photo in one folder, on
//!   the same thread, ahead of the policy's work. See [`folder`].

mod folder;

pub use folder::{FolderRender, FolderRenderState};

use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use catalog_sqlite::{
    Availability, CacheEntry, CatalogError, EditCatalog, Library, LibraryPhoto, LocalPreviews,
    OfflineMark, PhotoId, PreviewCandidate, PreviewNeed, PreviewOrigin, PreviewPolicy,
    PreviewRules, PreviewScope, Storage, ThumbnailKeeping, Volume, VolumeId, VolumeState,
};
use develop_settings::{DevelopSettings, RenderKey};
use image::RgbImage;
use raw_loader::{EmbeddedPreview, ExifOrientation, InspectOptions, MosaicSource, RawDecoder};
use render_core::{RenderControl, RenderError};

use crate::developed::{
    DevelopedSource, RenderPriority, camera_of, developed_entry, developed_key, developed_key_at,
    developed_look, develops_without_preview, photo_camera, photo_develops_without_preview,
    render_developed_at,
};
use crate::service::{Notify, ScanGate, set_utility_priority};
use crate::thumbnail::{
    EncodedPreview, MAX_PREVIEW_LONG_EDGE, MIN_PREVIEW_LONG_EDGE, PREVIEW_LONG_EDGE,
    ThumbnailPixels, ThumbnailStore, encode_preview, make_thumbnail,
};

/// The pass stops making previews when less than this is free on the
/// store's disk (decision 13).
pub const FREE_SPACE_FLOOR: u64 = 10_000_000_000;
/// The longest Render Previews for This Folder waits for Develop's read of
/// one photo; then it reads the file itself.
pub const DEVELOP_WAIT_LIMIT: Duration = Duration::from_secs(10);
/// An offline preview's size until the store has its own: decision 15's
/// estimate.
pub const ESTIMATED_PREVIEW_BYTES: u64 = 800_000;
/// What reading one embedded preview from a share costs (the cost table).
pub const ESTIMATED_EMBEDDED_READ: u64 = 1_500_000;
/// A RAW of unknown size, read whole for a developed preview.
pub const ESTIMATED_RAW_READ: u64 = 40_000_000;
/// Stand-ins kept for [`OfflinePreviews::shown`]: the open photo and its
/// neighbours.
const CAPTURES_KEPT: usize = 8;
const CAPTURE_LIFETIME: Duration = Duration::from_secs(300);
/// Thumbnails moved and recorded together, under one write of
/// [`render_core::writes::WRITES`] (#234): small enough that a batch
/// copied across disks finishes well inside the time quitting waits for
/// writes under way.
const MOVE_BATCH: usize = 32;
/// A batch stops moving after this and records what it moved.
const MOVE_BATCH_TIME: Duration = Duration::from_millis(250);
/// A volume that fails this many reads in a row is left for the next pass
/// (it probably went away).
const FAILURES_BEFORE_SKIPPING: u32 = 5;
const STATUS_INTERVAL: Duration = Duration::from_millis(500);
/// How long a pass waits after the last poke before it plans.
const QUIET: Duration = Duration::from_millis(750);
/// How long a photo's edits must stop before its preview is made again
/// (#526).
pub const EDIT_QUIET: Duration = Duration::from_secs(2);
/// How long the pass waits after the catalog could not be read before it
/// plans again.
const FAILURE_BACKOFF: Duration = Duration::from_secs(5);

/// Which new photos a scan gives an offline preview (the volume's policy is
/// *All*, or the folder is marked Available Offline): the indexer has just
/// decoded the embedded preview for the thumbnail, so it costs one encode.
pub(crate) struct IndexPreviews {
    all: bool,
    marks: Vec<(PathBuf, OfflineMark)>,
}

impl IndexPreviews {
    pub(crate) fn plan(library: &Library, volume: &Volume) -> Result<Option<Self>, CatalogError> {
        if !volume.kind.offline_capable() {
            return Ok(None);
        }
        let policy = library
            .volume_previews()?
            .into_iter()
            .find(|settings| settings.volume == volume.id)
            .map(|settings| settings.policy)
            .unwrap_or_default();
        let marks: Vec<(PathBuf, OfflineMark)> = library
            .folder_marks()?
            .into_iter()
            .filter(|(marked, _, _)| *marked == volume.id)
            .map(|(_, relative, mark)| {
                let folder = if relative.is_empty() {
                    volume.mount_path.clone()
                } else {
                    volume.mount_path.join(relative)
                };
                (folder, mark)
            })
            .collect();
        let all = policy == PreviewPolicy::All;
        if !all && !marks.iter().any(|(_, mark)| *mark == OfflineMark::Pin) {
            return Ok(None);
        }
        Ok(Some(Self { all, marks }))
    }

    /// Whether the photo at `path` gets its preview now: the nearest marked
    /// folder decides, else the policy.
    pub(crate) fn wants(&self, path: &Path) -> bool {
        self.marks
            .iter()
            .filter(|(folder, _)| path.starts_with(folder))
            .max_by_key(|(folder, _)| folder.components().count())
            .map_or(self.all, |(_, mark)| *mark == OfflineMark::Pin)
    }
}

/// Makes and stores the embedded offline preview of a photo from its
/// decoded embedded preview.
pub(crate) fn write_embedded_preview(
    store: &ThumbnailStore,
    photo: &PhotoId,
    fingerprint: &str,
    preview: EmbeddedPreview,
    orientation: ExifOrientation,
) -> io::Result<CacheEntry> {
    let image = make_thumbnail(preview, orientation, PREVIEW_LONG_EDGE)?;
    let encoded = encode_preview(&image)?;
    store.write_preview(
        &ThumbnailStore::preview_key(photo, fingerprint),
        &encoded,
        PreviewOrigin::Embedded,
        fingerprint,
        None,
    )
}

/// Whether a candidate shows its developed look even unedited (#291).
fn candidate_without_preview(candidate: &PreviewCandidate) -> bool {
    develops_without_preview(candidate.indexed, candidate.thumbnail.as_ref())
}

/// A candidate's camera as camera profiles name it (#254).
fn candidate_camera(candidate: &PreviewCandidate) -> Option<String> {
    camera_of(candidate.make.as_deref(), candidate.model.as_deref())
}

/// The preview a photo should have now: developed with its settings when
/// they change its look, or when it has no embedded preview (#291), else
/// from the embedded preview.
#[derive(Clone, Debug, PartialEq)]
pub enum WantedPreview {
    Embedded {
        key: String,
        /// What the photo would be developed with (its framing, or the
        /// defaults): a developed preview of this look is as good, and
        /// better for Develop, where the camera's colours would jump to
        /// ours (#526).
        look: Box<DevelopedLook>,
    },
    Developed {
        key: String,
        settings: Box<DevelopSettings>,
        /// The settings' render key with the camera profile resolved for
        /// the photo's camera (#254).
        render_key: RenderKey,
    },
}

/// What an unedited photo's developed preview is made from.
#[derive(Clone, Debug, PartialEq)]
pub struct DevelopedLook {
    photo: PhotoId,
    fingerprint: String,
    settings: DevelopSettings,
    camera: Option<String>,
}

impl WantedPreview {
    /// The preview of `photo` (its `camera` as [`crate::photo_camera`]
    /// names it), `without_preview` as [`crate::develops_without_preview`]
    /// says. Resolves its camera profile, reading the profile folders if
    /// need be: call it off the UI thread.
    pub fn of(
        photo: &PhotoId,
        fingerprint: &str,
        settings: Option<&DevelopSettings>,
        camera: Option<&str>,
        without_preview: bool,
    ) -> Self {
        match developed_look(settings, without_preview) {
            Some(settings) => Self::developed_with(photo, fingerprint, settings, camera),
            None => Self::Embedded {
                key: ThumbnailStore::preview_key(photo, fingerprint),
                look: Box::new(DevelopedLook {
                    photo: photo.clone(),
                    fingerprint: fingerprint.to_owned(),
                    settings: settings.cloned().unwrap_or_default(),
                    camera: camera.map(str::to_owned),
                }),
            },
        }
    }

    fn developed_with(
        photo: &PhotoId,
        fingerprint: &str,
        settings: DevelopSettings,
        camera: Option<&str>,
    ) -> Self {
        let render_key = settings.resolved_render_key_for(camera);
        // The key keeps the old preview size, so a preview made at
        // another screen's size is the same preview (#526).
        Self::Developed {
            key: developed_key_at(photo, fingerprint, &render_key, PREVIEW_LONG_EDGE),
            settings: Box::new(settings),
            render_key,
        }
    }

    pub fn key(&self) -> &str {
        match self {
            Self::Embedded { key, .. } | Self::Developed { key, .. } => key,
        }
    }

    pub fn developed(&self) -> bool {
        matches!(self, Self::Developed { .. })
    }

    /// The developed preview of the same look: itself when developed.
    /// Resolves the camera profile like [`Self::of`].
    pub fn developed_look(&self) -> Self {
        match self {
            Self::Developed { .. } => self.clone(),
            Self::Embedded { look, .. } => Self::developed_with(
                &look.photo,
                &look.fingerprint,
                look.settings.clone(),
                look.camera.as_deref(),
            ),
        }
    }

    /// Whether the stored preview `entry` shows this look: the wanted one,
    /// or for an unedited photo its developed look (#526).
    pub fn shows(&self, entry: &CacheEntry) -> bool {
        entry.cache_key == self.key()
            || (!self.developed()
                && entry.origin == PreviewOrigin::Developed
                && entry.cache_key == self.developed_look().key())
    }
}

/// The long edge of saved previews for a screen whose long edge is
/// `screen` pixels (#526): the screen's size, at most
/// [`MAX_PREVIEW_LONG_EDGE`] and at least [`MIN_PREVIEW_LONG_EDGE`];
/// [`PREVIEW_LONG_EDGE`] when it is not known.
pub fn preview_long_edge(screen: Option<u32>) -> u32 {
    screen.map_or(PREVIEW_LONG_EDGE, |screen| {
        screen.clamp(MIN_PREVIEW_LONG_EDGE, MAX_PREVIEW_LONG_EDGE)
    })
}

/// What the pass is doing.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PassActivity {
    #[default]
    Idle,
    Working,
    /// A foreground scan is running; the pass waits for it.
    WaitingForScan,
    /// Less than [`OfflineConfig::free_space_floor`] is free: no more
    /// previews are made until something changes.
    LowDisk,
    /// The catalog could not be read.
    Failed,
}

impl PassActivity {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::WaitingForScan => "waiting_for_scan",
            Self::LowDisk => "low_disk",
            Self::Failed => "failed",
        }
    }
}

/// What one policy would cost on a volume (Offline Previews…' figures).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PolicyCost {
    pub policy: PreviewPolicy,
    /// Photos it pins.
    pub pinned: u64,
    /// Of those, without a current preview: what the pass would make.
    pub missing: u64,
    /// Of the missing ones, developed (each reads the whole RAW).
    pub missing_developed: u64,
    /// Disk the pinned previews would take, existing ones measured and the
    /// missing ones estimated.
    pub disk_bytes: u64,
    /// More disk than now.
    pub more_disk_bytes: u64,
    /// What the pass would read from the volume.
    pub read_bytes: u64,
}

/// A volume's offline previews.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VolumePreviewStatus {
    pub volume: VolumeId,
    pub policy: PreviewPolicy,
    pub rules: PreviewRules,
    pub online: bool,
    pub photos: u64,
    /// Photos with an offline preview.
    pub offline_previews: u64,
    pub bytes: u64,
    /// Photos whose preview is pinned now.
    pub pinned: u64,
    /// Pinned photos still without a current preview (made when online).
    pub queued: u64,
    pub stale: u64,
    /// Photos with a thumbnail and no offline preview.
    pub thumbnail_only: u64,
    /// Photos with neither.
    pub no_preview: u64,
    pub durable_thumbnails: u64,
    pub durable_thumbnail_bytes: u64,
    /// Each of [`PreviewPolicy::ALL`].
    pub choices: [PolicyCost; 4],
}

/// The stored previews of photos on this Mac's own disks (#441).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LocalPreviewStatus {
    pub setting: LocalPreviews,
    pub photos: u64,
    pub previews: u64,
    pub bytes: u64,
    pub stale: u64,
}

/// The pass's state, for `ui.inspect`, Offline Previews… and Settings ▸
/// Previews.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OfflineStatus {
    pub activity: PassActivity,
    pub message: Option<String>,
    /// Network, external and unknown volumes.
    pub volumes: Vec<VolumePreviewStatus>,
    pub local: LocalPreviewStatus,
    /// The budget for unpinned previews.
    pub budget: u64,
    /// What unpinned previews take now.
    pub unpinned_bytes: u64,
    /// What every stored preview takes, pinned ones included.
    pub preview_bytes: u64,
    pub keeping: ThumbnailKeeping,
    /// Free space on the store's disk when last checked.
    pub free_bytes: Option<u64>,
    /// The store's mean preview size, or the estimate before it has any.
    pub average_preview_bytes: u64,
    /// Since the app started.
    pub made: u64,
    pub evicted: u64,
    pub moved_thumbnails: u64,
    /// Passes completed.
    pub passes: u64,
    /// Render Previews for This Folder, running or last run (#526).
    pub folder: Option<FolderRender>,
}

impl OfflineStatus {
    pub fn volume(&self, volume: VolumeId) -> Option<&VolumePreviewStatus> {
        self.volumes.iter().find(|status| status.volume == volume)
    }
}

/// A preview in the store, as a viewer would use it.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredView {
    pub photo: LibraryPhoto,
    pub entry: CacheEntry,
    pub file: PathBuf,
    /// Whether it shows the photo's current settings (a developed one) or
    /// is the embedded one of an unedited photo.
    pub current: bool,
}

pub struct OfflineConfig {
    pub catalog_path: PathBuf,
    /// With its durable store.
    pub store: ThumbnailStore,
    pub notify: Option<Notify>,
    /// Foreground scans, which the pass waits for.
    pub scans: Option<ScanGate>,
    pub free_space_floor: u64,
    /// Free bytes on the disk holding a path (`statfs`; replaced in tests).
    pub free_space: fn(&Path) -> Option<u64>,
    /// The long edge previews are made at ([`preview_long_edge`]).
    pub long_edge: u32,
    /// The longest Render Previews for This Folder waits for Develop's
    /// read of one photo before it reads the file itself
    /// ([`DEVELOP_WAIT_LIMIT`]; replaced in tests).
    pub develop_wait_limit: Duration,
}

impl OfflineConfig {
    pub fn new(catalog_path: PathBuf, store: ThumbnailStore) -> Self {
        Self {
            catalog_path,
            store,
            notify: None,
            scans: None,
            free_space_floor: FREE_SPACE_FLOOR,
            free_space: free_bytes,
            long_edge: PREVIEW_LONG_EDGE,
            develop_wait_limit: DEVELOP_WAIT_LIMIT,
        }
    }
}

struct Capture {
    path: PathBuf,
    width: u32,
    height: u32,
    rgba8: Vec<u8>,
    at: Instant,
}

#[derive(Default)]
struct Requests {
    stop: bool,
    generation: u64,
    shown: Vec<PathBuf>,
    captures: VecDeque<Capture>,
    free_now: bool,
    /// Clear Previews… (#441): every unpinned preview goes.
    clear: bool,
    discard: Vec<PreviewScope>,
    /// The last [`OfflinePreviews::poke`]: a pass plans once a run of
    /// them (culling with auto-advance, say) has stopped.
    poked: Option<Instant>,
    /// Shown photos or discards taken but not yet handled.
    handling: bool,
    focus: Option<PathBuf>,
    /// Photos edited lately (#526): stale at once, made again once their
    /// edits stop for [`EDIT_QUIET`].
    edited: Vec<Edited>,
    /// Render Previews for This Folder, asked for and not started yet: the
    /// folder, and whether its subfolders count.
    folder: Option<(PathBuf, bool)>,
}

struct Edited {
    path: PathBuf,
    at: Instant,
    /// Its preview is marked stale already.
    marked: bool,
}

impl Edited {
    fn left(&self) -> Duration {
        EDIT_QUIET.saturating_sub(self.at.elapsed())
    }
}

/// The photo open in Develop or the Loupe and, once decoded, its RAW
/// (#526): its viewed preview renders from that, with no second read.
#[derive(Default)]
struct DevelopSource {
    path: Option<PathBuf>,
    mosaic: Option<Weak<MosaicSource>>,
    /// The RAW Develop says it is reading now
    /// ([`OfflinePreviews::set_develop_reading`]).
    reading: Option<PathBuf>,
}

struct Shared {
    requests: Mutex<Requests>,
    wake: Condvar,
    status: Mutex<OfflineStatus>,
    /// The generation the last finished pass planned for.
    settled: AtomicU64,
    /// Where the offline-capable volumes are mounted, as last planned:
    /// only stand-ins of photos there are captured.
    mounts: Mutex<Vec<PathBuf>>,
    /// Where this Mac's own disks are mounted, while Settings stores their
    /// photos' previews (#441).
    local_mounts: Mutex<Vec<PathBuf>>,
    cancel: AtomicBool,
    long_edge: AtomicU32,
    develop: Mutex<DevelopSource>,
    /// Stops the folder's render under way: set by a stop, a new folder or
    /// quitting.
    folder_cancel: AtomicBool,
    /// A folder's previews are being made.
    folder_busy: AtomicBool,
    /// The folder's progress, as [`OfflineStatus::folder`] shows it.
    folder: Mutex<Option<FolderRender>>,
}

impl Shared {
    /// `path`'s RAW, while Develop holds it decoded.
    fn decoded(&self, path: &Path) -> Option<Arc<MosaicSource>> {
        let develop = self.develop.lock().ok()?;
        if develop.path.as_deref() != Some(path) {
            return None;
        }
        develop.mosaic.as_ref()?.upgrade()
    }

    /// Whether `path` is open in Develop and its RAW is still being read.
    fn decoding(&self, path: &Path) -> bool {
        self.develop.lock().is_ok_and(|develop| {
            develop.path.as_deref() == Some(path)
                && develop
                    .mosaic
                    .as_ref()
                    .is_none_or(|mosaic| mosaic.strong_count() == 0)
        })
    }
}

/// The offline previews' background pass and its catalog lookups.
pub struct OfflinePreviews {
    shared: Arc<Shared>,
    store: ThumbnailStore,
    catalog_path: PathBuf,
    lookup: Mutex<Option<(Library, EditCatalog)>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl OfflinePreviews {
    /// Starts the pass thread; it plans a first pass at once.
    pub fn start(config: OfflineConfig) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            requests: Mutex::new(Requests {
                generation: 1,
                ..Requests::default()
            }),
            wake: Condvar::new(),
            status: Mutex::new(OfflineStatus::default()),
            settled: AtomicU64::new(0),
            mounts: Mutex::new(Vec::new()),
            local_mounts: Mutex::new(Vec::new()),
            cancel: AtomicBool::new(false),
            long_edge: AtomicU32::new(config.long_edge),
            develop: Mutex::new(DevelopSource::default()),
            folder_cancel: AtomicBool::new(false),
            folder_busy: AtomicBool::new(false),
            folder: Mutex::new(None),
        });
        let store = config.store.clone();
        let catalog_path = config.catalog_path.clone();
        let worker = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("offline-previews".into())
            .spawn(move || {
                set_utility_priority();
                Pass::new(config, worker).run();
            })?;
        Ok(Self {
            shared,
            store,
            catalog_path,
            lookup: Mutex::new(None),
            thread: Mutex::new(Some(thread)),
        })
    }

    pub fn store(&self) -> &ThumbnailStore {
        &self.store
    }

    fn request(&self, change: impl FnOnce(&mut Requests)) {
        if let Ok(mut requests) = self.shared.requests.lock() {
            change(&mut requests);
        }
        self.shared.wake.notify_all();
    }

    /// Plans again: a policy, rule, mark, budget or setting changed, a
    /// volume came or went, a scan finished.
    pub fn poke(&self) {
        self.request(|requests| {
            requests.generation += 1;
            requests.poked = Some(Instant::now());
        });
    }

    /// Hands over the embedded preview just decoded for `path`'s stand-in
    /// (display orientation, unframed, tightly packed RGBA8), for
    /// [`Self::shown`]. Only the last few are kept.
    pub fn capture(&self, path: &Path, width: u32, height: u32, rgba8: Vec<u8>) {
        if rgba8.len() != width as usize * height as usize * 4 || !self.may_keep(path) {
            return;
        }
        self.request(|requests| {
            requests.captures.retain(|capture| capture.path != path);
            requests.captures.push_back(Capture {
                path: path.to_path_buf(),
                width,
                height,
                rgba8,
                at: Instant::now(),
            });
            while requests.captures.len() > CAPTURES_KEPT {
                requests.captures.pop_front();
            }
        });
    }

    /// Whether `path` is on a network or external volume, whose photos
    /// may have offline previews, or on this Mac while Settings stores
    /// previews of its photos (#441).
    pub fn may_keep(&self, path: &Path) -> bool {
        self.shared.mounts.lock().is_ok_and(|mounts| {
            mounts
                .iter()
                .any(|mount| path.starts_with(mount) && mount.parent().is_some())
        }) || self
            .shared
            .local_mounts
            .lock()
            .is_ok_and(|mounts| mounts.iter().any(|mount| path.starts_with(mount)))
    }

    /// The UI shows `path` large (the Loupe, Compare, Survey, Develop):
    /// store its viewed preview if the policy wants one, and record when it
    /// was shown.
    pub fn shown(&self, path: &Path) {
        self.request(|requests| {
            if !requests.shown.iter().any(|shown| shown == path) {
                requests.shown.push(path.to_path_buf());
            }
        });
    }

    /// Makes previews at `long_edge` pixels from now on (the screen's,
    /// [`preview_long_edge`]).
    pub fn set_long_edge(&self, long_edge: u32) {
        self.shared.long_edge.store(long_edge, Ordering::Release);
    }

    pub fn long_edge(&self) -> u32 {
        self.shared.long_edge.load(Ordering::Acquire)
    }

    /// The photo open in Develop or the Loupe (#526), whose RAW Develop
    /// reads: its viewed preview waits for [`Self::develop_decoded`]
    /// rather than reading the file too.
    pub fn set_develop_photo(&self, path: Option<&Path>) {
        if let Ok(mut develop) = self.shared.develop.lock()
            && develop.path.as_deref() != path
        {
            develop.path = path.map(Path::to_path_buf);
            develop.mosaic = None;
        }
    }

    /// Develop started reading the RAW at `path`, or (`None`) that read
    /// ended: decoded, failed, or the photo was left (#526). Render
    /// Previews for This Folder waits for that read rather than reading
    /// the file too.
    pub fn set_develop_reading(&self, path: Option<&Path>) {
        if let Ok(mut develop) = self.shared.develop.lock() {
            develop.reading = path.map(Path::to_path_buf);
        }
        self.shared.wake.notify_all();
    }

    /// Develop decoded `path`, the photo open in it: its preview renders
    /// from `mosaic` (held only while Develop holds it), at the screen's
    /// size and with its develop settings (#526).
    pub fn develop_decoded(&self, path: &Path, mosaic: &Arc<MosaicSource>) {
        let open = self.shared.develop.lock().is_ok_and(|mut develop| {
            let open = develop.path.as_deref() == Some(path);
            if open {
                develop.mosaic = Some(Arc::downgrade(mosaic));
            }
            open
        });
        if open {
            self.shown(path);
        }
    }

    /// `path`'s develop settings changed (#526): its preview is stale now
    /// and is made again once the edits stop for [`EDIT_QUIET`].
    pub fn edited(&self, path: &Path) {
        self.request(|requests| {
            requests.edited.retain(|edited| edited.path != path);
            requests.edited.push(Edited {
                path: path.to_path_buf(),
                at: Instant::now(),
                marked: false,
            });
        });
    }

    /// Evicts unpinned previews down to the budget now, offline volumes'
    /// included.
    pub fn free_space_now(&self) {
        self.request(|requests| {
            requests.free_now = true;
            requests.generation += 1;
        });
    }

    /// Clear Previews… (#441): deletes every unpinned preview, offline
    /// volumes' included. Pinned ones stay.
    pub fn clear_unpinned(&self) {
        self.request(|requests| {
            requests.clear = true;
            requests.free_now = true;
            requests.generation += 1;
        });
    }

    /// Discards the previews of `scope`; pinned ones come back in the
    /// background.
    pub fn discard(&self, scope: PreviewScope) {
        self.request(|requests| {
            requests.discard.push(scope);
            requests.generation += 1;
        });
    }

    /// Makes previews under `folder` first (the shown source).
    pub fn set_focus(&self, folder: Option<PathBuf>) {
        self.request(|requests| requests.focus = folder);
    }

    pub fn status(&self) -> OfflineStatus {
        let mut status = self
            .shared
            .status
            .lock()
            .map(|status| status.clone())
            .unwrap_or_default();
        status.folder = self.folder_render();
        status
    }

    /// Whether the last request has been fully handled.
    pub fn settled(&self) -> bool {
        let Ok(requests) = self.shared.requests.lock() else {
            return true;
        };
        requests.shown.is_empty()
            && requests.edited.is_empty()
            && requests.discard.is_empty()
            && !requests.handling
            && !requests.free_now
            && !requests.clear
            && requests.folder.is_none()
            && !self.shared.folder_busy.load(Ordering::Acquire)
            && self.shared.settled.load(Ordering::Acquire) == requests.generation
    }

    /// Waits up to `timeout` for [`Self::settled`] (tests, the bench and
    /// the control channel).
    pub fn wait_settled(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if self.settled() {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        self.settled()
    }

    /// The stored offline preview of the photo at `path`, if any. Reads the
    /// catalog (on the caller's thread, which must not be the UI's).
    pub fn stored_view(&self, path: &Path) -> Option<StoredView> {
        self.stored_view_for(path, None)
    }

    pub fn stored_version_view(
        &self,
        path: &Path,
        version: &catalog_sqlite::VersionId,
    ) -> Option<StoredView> {
        self.stored_view_for(path, Some(version))
    }

    fn stored_view_for(
        &self,
        path: &Path,
        version: Option<&catalog_sqlite::VersionId>,
    ) -> Option<StoredView> {
        let mut lookup = self.lookup.lock().ok()?;
        if lookup.is_none() {
            *lookup = Some((
                Library::open(&self.catalog_path).ok()?,
                EditCatalog::open(&self.catalog_path).ok()?,
            ));
        }
        let (library, edits) = lookup.as_ref()?;
        let photo = match version {
            Some(id) => library.version_photo(id).ok()??,
            None => library.photo_at_path(path).ok()??,
        };
        let entry = photo.preview.clone()?;
        let settings = if let Some(version) = version {
            edits.committed_version_settings(version).ok()?
        } else if photo.has_develop_state {
            edits
                .committed_settings(std::slice::from_ref(&photo.id))
                .ok()?
                .remove(&photo.id)
        } else {
            None
        };
        let current = photo.fingerprint.as_deref().is_some_and(|fingerprint| {
            let camera = photo_camera(photo.metadata.as_ref());
            WantedPreview::of(
                &photo.id,
                fingerprint,
                settings.as_ref(),
                camera.as_deref(),
                photo_develops_without_preview(&photo),
            )
            .shows(&entry)
        });
        Some(StoredView {
            file: self.store.entry_path(&entry),
            photo,
            entry,
            current,
        })
    }
}

impl OfflinePreviews {
    /// A cached thumbnail for this look. Developed keys include the committed
    /// settings, so a cache hit never falls back to another version's edit.
    pub fn version_thumbnail(
        &self,
        version: &catalog_sqlite::VersionId,
    ) -> Option<(LibraryPhoto, CacheEntry, ThumbnailPixels)> {
        let lookup = self.lookup.lock().ok()?;
        let (library, edits) = lookup.as_ref()?;
        let photo = library.version_photo(version).ok()??;
        let settings = edits.committed_version_settings(version).ok()?;
        let developed = developed_look(settings.as_ref(), photo_develops_without_preview(&photo));
        if let (Some(settings), Some(fingerprint)) = (developed, photo.fingerprint.as_deref()) {
            let camera = photo_camera(photo.metadata.as_ref());
            let render_key = settings.resolved_render_key_for(camera.as_deref());
            let key = developed_key(&photo.id, fingerprint, &render_key);
            let entry = developed_entry(&key, fingerprint, &render_key);
            if let Ok(pixels) = self.store.load(&entry) {
                return Some((photo, entry, pixels));
            }
        }
        // Online, the file can supply the full embedded preview instead.
        if photo.availability == Availability::Online {
            return None;
        }
        let entry = photo.thumbnail.clone().or_else(|| {
            let entry = library.photo(&photo.id).ok()??.thumbnail?;
            (entry.origin == PreviewOrigin::Embedded
                && photo.fingerprint.as_deref() == Some(&entry.source_fingerprint))
            .then_some(entry)
        })?;
        let pixels = self.store.load(&entry).ok()?;
        Some((photo, entry, pixels))
    }

    /// The thumbnail of the photo at `path` when its original cannot be
    /// read and it has no offline preview: what the Loupe shows as
    /// "Thumbnail only", with the entry it was read from. A photo with no
    /// embedded preview shows its developed thumbnail, when one was made
    /// (#291): the one for its settings now, else the last one made for it
    /// ([`ThumbnailStore::stored_developed`]). Reads the catalog, like
    /// [`Self::stored_view`].
    pub fn offline_thumbnail(
        &self,
        path: &Path,
    ) -> Option<(LibraryPhoto, CacheEntry, ThumbnailPixels)> {
        let (photo, entry) = {
            let mut lookup = self.lookup.lock().ok()?;
            if lookup.is_none() {
                *lookup = Some((
                    Library::open(&self.catalog_path).ok()?,
                    EditCatalog::open(&self.catalog_path).ok()?,
                ));
            }
            let (library, edits) = lookup.as_ref()?;
            let photo = library.photo_at_path(path).ok()??;
            if photo.availability == Availability::Online || photo.preview.is_some() {
                return None;
            }
            let entry = match &photo.thumbnail {
                Some(entry) => entry.clone(),
                None if photo_develops_without_preview(&photo) => {
                    let fingerprint = photo.fingerprint.as_deref()?;
                    let settings = if photo.has_develop_state {
                        edits
                            .committed_settings(std::slice::from_ref(&photo.id))
                            .ok()?
                            .remove(&photo.id)
                    } else {
                        None
                    };
                    let settings = developed_look(settings.as_ref(), true)?;
                    let camera = photo_camera(photo.metadata.as_ref());
                    let render_key = settings.resolved_render_key_for(camera.as_deref());
                    let key = developed_key(&photo.id, fingerprint, &render_key);
                    // Its settings, process or profile may have changed
                    // while away: then the last one made stands in.
                    self.store.stored_developed(
                        &photo.id,
                        Some(&developed_entry(&key, fingerprint, &render_key)),
                    )?
                }
                None => return None,
            };
            (photo, entry)
        };
        let pixels = self.store.load(&entry).ok()?;
        Some((photo, entry, pixels))
    }
}

impl OfflinePreviews {
    /// Stops the pass and hands its thread over without waiting (#234): a
    /// render stops at its next check, previews are written atomically and
    /// recorded in single statements.
    /// Shared, so it takes `&self`; the thread is handed over once.
    pub fn stop_threads(&self) -> Vec<JoinHandle<()>> {
        self.shared.cancel.store(true, Ordering::Release);
        self.shared.folder_cancel.store(true, Ordering::Release);
        self.request(|requests| requests.stop = true);
        self.thread
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
            .into_iter()
            .collect()
    }
}

impl Drop for OfflinePreviews {
    fn drop(&mut self) {
        for thread in self.stop_threads() {
            let _ = thread.join();
        }
    }
}

/// Why a pass ended early.
enum Interrupt {
    Stop,
    Replan,
}

/// How a pass ended.
enum PassEnd {
    Finished,
    /// The catalog could not be read: wait before planning again.
    Failed,
    LowDisk,
    WaitingForScan,
}

struct Plan {
    volume: Volume,
    /// On this Mac's own disks (#441): no durable thumbnails, and Settings
    /// decides its previews.
    local: bool,
    candidates: Vec<PreviewCandidate>,
    settings: HashMap<PhotoId, DevelopSettings>,
}

impl Plan {
    fn wanted(&self, candidate: &PreviewCandidate) -> Option<WantedPreview> {
        let fingerprint = candidate.fingerprint.as_deref()?;
        Some(WantedPreview::of(
            &candidate.id,
            fingerprint,
            self.settings.get(&candidate.id),
            candidate_camera(candidate).as_deref(),
            candidate_without_preview(candidate),
        ))
    }
}

struct Pass {
    config: OfflineConfig,
    shared: Arc<Shared>,
    catalog: Option<(Library, EditCatalog)>,
    totals: OfflineStatus,
    last_status: Instant,
    /// Previews made again at the screen's size since the app started, by
    /// key and size (#526): one smaller only because its photo is, is not
    /// made again on every view.
    made_at: HashSet<(String, u32)>,
    /// A render for Render Previews for This Folder: its stop cancels it.
    for_folder: bool,
}

impl Pass {
    fn new(config: OfflineConfig, shared: Arc<Shared>) -> Self {
        Self {
            config,
            shared,
            catalog: None,
            totals: OfflineStatus::default(),
            last_status: Instant::now(),
            made_at: HashSet::new(),
            for_folder: false,
        }
    }

    fn run(mut self) {
        loop {
            let (generation, replan) = {
                let Ok(mut requests) = self.shared.requests.lock() else {
                    return;
                };
                loop {
                    if requests.stop {
                        return;
                    }
                    let replan = requests.free_now
                        || self.shared.settled.load(Ordering::Acquire) != requests.generation;
                    let quiet = requests.poked.map_or(Duration::ZERO, |poked| {
                        QUIET.saturating_sub(poked.elapsed())
                    });
                    let edits = requests
                        .edited
                        .iter()
                        .map(|edited| {
                            if edited.marked {
                                edited.left()
                            } else {
                                Duration::ZERO
                            }
                        })
                        .min();
                    if !requests.shown.is_empty()
                        || !requests.discard.is_empty()
                        || requests.folder.is_some()
                        || edits.is_some_and(|left| left.is_zero())
                        || (replan && (quiet.is_zero() || requests.free_now))
                    {
                        break (requests.generation, replan);
                    }
                    let wait = match (replan, edits) {
                        (true, Some(edits)) => Some(quiet.min(edits)),
                        (true, None) => Some(quiet),
                        (false, edits) => edits,
                    };
                    let woken = match wait {
                        Some(wait) => self
                            .shared
                            .wake
                            .wait_timeout(requests, wait)
                            .map(|(requests, _)| requests)
                            .ok(),
                        None => self.shared.wake.wait(requests).ok(),
                    };
                    let Some(woken) = woken else {
                        return;
                    };
                    requests = woken;
                }
            };
            if self.catalog.is_none() {
                match (
                    Library::open(&self.config.catalog_path),
                    EditCatalog::open(&self.config.catalog_path),
                ) {
                    (Ok(library), Ok(edits)) => self.catalog = Some((library, edits)),
                    (Err(error), _) | (_, Err(error)) => {
                        self.fail(&error);
                        if self.sleep(Duration::from_secs(5)) {
                            return;
                        }
                        continue;
                    }
                }
            }
            // A folder the user asked for goes before the policy's work.
            if self.folder_asked() {
                if let Err(Interrupt::Stop) = self.render_folder(generation) {
                    return;
                }
                continue;
            }
            if !replan {
                // Only shown photos: no need to plan every volume.
                if let Err(Interrupt::Stop) = self.checkpoint(generation) {
                    return;
                }
                continue;
            }
            match self.pass(generation) {
                Ok(PassEnd::Finished | PassEnd::LowDisk) => {
                    self.shared.settled.store(generation, Ordering::Release);
                }
                // A pending Free Space Now or Clear Previews… skips the
                // quiet wait: without a pause it would fail again at once,
                // over and over. Its flag stays, so it runs once the
                // catalog reads again.
                Ok(PassEnd::Failed) => {
                    self.shared.settled.store(generation, Ordering::Release);
                    if self.back_off(FAILURE_BACKOFF) {
                        return;
                    }
                }
                Ok(PassEnd::WaitingForScan) => {
                    if self.sleep(Duration::from_secs(1)) {
                        return;
                    }
                }
                Err(Interrupt::Stop) => return,
                Err(Interrupt::Replan) => {}
            }
        }
    }

    /// Waits all of `duration` unless stopped, whatever else is asked
    /// meanwhile; returns whether it was stopped.
    fn back_off(&self, duration: Duration) -> bool {
        let deadline = Instant::now() + duration;
        let Ok(mut requests) = self.shared.requests.lock() else {
            return true;
        };
        while !requests.stop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            let Ok((woken, _)) = self.shared.wake.wait_timeout(requests, left) else {
                return true;
            };
            requests = woken;
        }
        true
    }

    /// Waits up to `duration` unless stopped; returns whether it was.
    fn sleep(&self, duration: Duration) -> bool {
        let Ok(requests) = self.shared.requests.lock() else {
            return true;
        };
        if requests.stop {
            return true;
        }
        let Ok((requests, _)) = self.shared.wake.wait_timeout(requests, duration) else {
            return true;
        };
        requests.stop
    }

    fn fail(&mut self, error: &CatalogError) {
        self.totals.activity = PassActivity::Failed;
        self.totals.message = Some(format!("offline previews: {error}"));
        self.publish();
    }

    fn publish(&mut self) {
        if let Ok(mut status) = self.shared.status.lock() {
            *status = self.totals.clone();
        }
        self.last_status = Instant::now();
        if let Some(notify) = &self.config.notify {
            notify();
        }
    }

    /// Handles what the UI asked for meanwhile; `Err` when the pass must
    /// stop or plan again.
    fn checkpoint(&mut self, generation: u64) -> Result<(), Interrupt> {
        let (shown, discard, stop, current, folder) = {
            let Ok(mut requests) = self.shared.requests.lock() else {
                return Err(Interrupt::Stop);
            };
            let mut edited = Vec::new();
            let mut due = Vec::new();
            for edit in &mut requests.edited {
                if !edit.marked {
                    edit.marked = true;
                    edited.push(edit.path.clone());
                }
                if edit.left().is_zero() {
                    due.push(edit.path.clone());
                }
            }
            requests.edited.retain(|edit| !edit.left().is_zero());
            let mut shown = std::mem::take(&mut requests.shown);
            for path in due {
                if !shown.contains(&path) {
                    shown.push(path);
                }
            }
            requests.handling =
                !shown.is_empty() || !requests.discard.is_empty() || !edited.is_empty();
            (
                (shown, edited),
                std::mem::take(&mut requests.discard),
                requests.stop,
                requests.generation,
                requests.folder.is_some(),
            )
        };
        let (shown, edited) = shown;
        if stop {
            return Err(Interrupt::Stop);
        }
        for path in edited {
            if let Err(error) = self.mark_edited(&path) {
                self.fail(&error);
            }
        }
        for scope in discard {
            if let Err(error) = self.discard(&scope) {
                self.fail(&error);
            }
        }
        for path in shown {
            if let Err(error) = self.handle_shown(&path) {
                self.fail(&error);
            }
        }
        if let Ok(mut requests) = self.shared.requests.lock() {
            requests.handling = false;
        }
        // A folder asked for stops the policy's work, which plans again
        // after it.
        if current != generation || folder {
            return Err(Interrupt::Replan);
        }
        Ok(())
    }

    fn library(&mut self) -> &mut Library {
        &mut self.catalog.as_mut().expect("opened before a pass").0
    }

    fn take_capture(&self, path: &Path) -> Option<Capture> {
        let mut requests = self.shared.requests.lock().ok()?;
        let at = requests
            .captures
            .iter()
            .position(|capture| capture.path == path)?;
        requests
            .captures
            .remove(at)
            .filter(|capture| capture.at.elapsed() < CAPTURE_LIFETIME)
    }

    /// The photo at `path` as the pass plans it: its candidate, volume,
    /// file fingerprint and the preview it wants.
    fn shown_photo(
        &mut self,
        path: &Path,
    ) -> Result<Option<(PreviewCandidate, Volume, String, WantedPreview)>, CatalogError> {
        let library = self.library();
        let Some(photo) = library.photo_at_path(path)? else {
            return Ok(None);
        };
        let Some((volume_id, candidate)) = library.preview_candidate(&photo.id, now_ms())? else {
            return Ok(None);
        };
        let Some(volume) = library.volume(volume_id)? else {
            return Ok(None);
        };
        let Some(fingerprint) = candidate.fingerprint.clone() else {
            return Ok(None);
        };
        let edits = &self.catalog.as_ref().expect("opened").1;
        let settings = edits.committed_version_settings(&candidate.version)?;
        let wanted = WantedPreview::of(
            &candidate.id,
            &fingerprint,
            settings.as_ref(),
            candidate_camera(&candidate).as_deref(),
            candidate_without_preview(&candidate),
        );
        Ok(Some((candidate, volume, fingerprint, wanted)))
    }

    /// `path` was just edited (#526): a preview that no longer shows its
    /// settings is stale at once, before it is made again.
    fn mark_edited(&mut self, path: &Path) -> Result<(), CatalogError> {
        let Some((candidate, _, _, wanted)) = self.shown_photo(path)? else {
            return Ok(());
        };
        let Some(preview) = &candidate.preview else {
            return Ok(());
        };
        let changed = !wanted.shows(&preview.entry)
            && candidate.fingerprint.as_deref() == Some(preview.entry.source_fingerprint.as_str());
        if changed && !preview.stale {
            self.library()
                .set_previews_stale(&[(candidate.id.clone(), true)])?;
        }
        Ok(())
    }

    /// Whether a stored preview is smaller than previews are made now, and
    /// could be larger: one made before previews followed the screen
    /// (#526), not made again at this size since the app started.
    fn undersized(&self, entry: &CacheEntry, long_edge: u32) -> bool {
        let edge = entry.width.max(entry.height);
        edge < long_edge
            && edge <= PREVIEW_LONG_EDGE
            && !self.made_at.contains(&(entry.cache_key.clone(), long_edge))
    }

    fn handle_shown(&mut self, path: &Path) -> Result<(), CatalogError> {
        let now = now_ms();
        let Some((candidate, volume, fingerprint, wanted)) = self.shown_photo(path)? else {
            return Ok(());
        };
        let existing = candidate.preview.as_ref().map(|preview| &preview.entry);
        let long_edge = self.shared.long_edge.load(Ordering::Acquire);
        let decoded = self.shared.decoded(path);
        let made = if candidate.need == PreviewNeed::Never {
            None
        } else if let Some(source) = decoded.as_deref().filter(|_| candidate.indexed) {
            // Develop has read the RAW: the preview is its developed look
            // at the screen's size, from that read (#526), so Develop
            // shows what it will render and the camera's colours never
            // jump to ours.
            let viewed = wanted.developed_look();
            let wanted_now = existing
                .is_none_or(|entry| !viewed.shows(entry) || self.undersized(entry, long_edge));
            let made = wanted_now
                .then(|| self.render(path, &fingerprint, &viewed, Some(source)).ok())
                .flatten();
            if let Some(entry) = &made {
                self.made_at.insert((entry.cache_key.clone(), long_edge));
            }
            made
        } else if existing.is_some_and(|entry| wanted.shows(entry)) {
            None
        } else {
            match &wanted {
                WantedPreview::Embedded { key, .. } => match self.take_capture(path) {
                    Some(capture) => rgba_to_rgb(capture.width, capture.height, &capture.rgba8)
                        .and_then(|image| encode_preview(&image).ok())
                        .and_then(|encoded| {
                            self.config
                                .store
                                .write_preview(
                                    key,
                                    &encoded,
                                    PreviewOrigin::Embedded,
                                    &fingerprint,
                                    None,
                                )
                                .ok()
                        }),
                    // Shown before its stand-in was handed over: on this
                    // Mac, reading the embedded preview again is cheap
                    // (#441).
                    None if !volume.kind.offline_capable() => self
                        .render(&candidate.path, &fingerprint, &wanted, None)
                        .ok(),
                    None => None,
                },
                // Not while Develop reads the RAW: that read makes it.
                WantedPreview::Developed { .. }
                    if volume.state == VolumeState::Online && !self.shared.decoding(path) =>
                {
                    self.render(&candidate.path, &fingerprint, &wanted, None)
                        .ok()
                }
                WantedPreview::Developed { .. } => None,
            }
        };
        match made {
            Some(entry) => {
                if self.record(&candidate, &entry, true)? {
                    let old = existing.map_or(0, |entry| entry.byte_size);
                    let grow =
                        |total: u64| total.saturating_sub(old).saturating_add(entry.byte_size);
                    self.totals.preview_bytes = grow(self.totals.preview_bytes);
                    if !volume.kind.offline_capable() {
                        self.totals.local.previews += u64::from(existing.is_none());
                        self.totals.local.bytes = grow(self.totals.local.bytes);
                    }
                    if candidate.need != PreviewNeed::Pinned {
                        // Over the budget now: a pass evicts the oldest.
                        self.totals.unpinned_bytes = grow(self.totals.unpinned_bytes);
                        if self.totals.unpinned_bytes > self.totals.budget
                            && let Ok(mut requests) = self.shared.requests.lock()
                        {
                            requests.generation += 1;
                        }
                    }
                    self.publish();
                }
            }
            None if existing.is_some() => {
                self.library()
                    .mark_previews_shown(std::slice::from_ref(&candidate.id), now)?;
            }
            None => {}
        }
        Ok(())
    }

    /// Records a new preview and deletes the file of the one it replaces.
    fn record(
        &mut self,
        candidate: &PreviewCandidate,
        entry: &CacheEntry,
        shown: bool,
    ) -> Result<bool, CatalogError> {
        if !self.library().record_current_preview(
            &candidate.id,
            &candidate.version,
            entry,
            shown,
        )? {
            if !self.library().preview_key_in_use(&entry.cache_key)? {
                self.config.store.remove_preview(&entry.cache_key);
            }
            return Ok(false);
        }
        if let Some(old) = &candidate.preview
            && old.entry.cache_key != entry.cache_key
            && !self.library().preview_key_in_use(&old.entry.cache_key)?
        {
            self.config.store.remove_preview(&old.entry.cache_key);
        }
        self.totals.made += 1;
        Ok(true)
    }

    fn discard(&mut self, scope: &PreviewScope) -> Result<(), CatalogError> {
        let previews = self.library().previews_in(scope)?;
        for (_, entry) in &previews {
            self.config.store.remove_preview(&entry.cache_key);
        }
        let keys: Vec<(PhotoId, String)> = previews
            .into_iter()
            .map(|(photo, entry)| (photo, entry.cache_key))
            .collect();
        self.library().remove_previews(&keys)?;
        Ok(())
    }

    /// Makes the preview `wanted` at the screen's size from the original at
    /// `path`, or a developed one from `decoded`, its RAW as Develop read it.
    fn render(
        &self,
        path: &Path,
        fingerprint: &str,
        wanted: &WantedPreview,
        decoded: Option<&MosaicSource>,
    ) -> io::Result<CacheEntry> {
        let long_edge = self.shared.long_edge.load(Ordering::Acquire);
        match wanted {
            WantedPreview::Embedded { key, .. } => {
                let inspection = RawDecoder
                    .inspect(
                        path,
                        InspectOptions {
                            embedded_preview: true,
                        },
                    )
                    .map_err(io::Error::other)?;
                let preview = inspection
                    .preview
                    .ok_or_else(|| io::Error::other("no embedded preview"))?;
                let image = make_thumbnail(preview, inspection.capture.orientation, long_edge)?;
                let encoded = encode_preview(&image)?;
                self.config.store.write_preview(
                    key,
                    &encoded,
                    PreviewOrigin::Embedded,
                    fingerprint,
                    None,
                )
            }
            WantedPreview::Developed {
                key,
                settings,
                render_key,
            } => {
                let cancel = if self.for_folder {
                    &self.shared.folder_cancel
                } else {
                    &self.shared.cancel
                };
                let control = RenderControl {
                    workers: NonZeroUsize::new(2),
                    cancel: Some(cancel),
                    worker_start: Some(set_utility_priority),
                    progress: None,
                };
                let source = decoded.map_or(DevelopedSource::File(path), DevelopedSource::Decoded);
                let image = render_developed_at(
                    source,
                    settings,
                    long_edge,
                    RenderPriority::Background,
                    &control,
                )
                .map_err(|error| match error {
                    RenderError::Cancelled => io::Error::new(io::ErrorKind::Interrupted, error),
                    error => io::Error::other(error.to_string()),
                })?;
                let encoded: EncodedPreview = encode_preview(&image)?;
                self.config.store.write_preview(
                    key,
                    &encoded,
                    PreviewOrigin::Developed,
                    fingerprint,
                    Some(render_key.to_string()),
                )
            }
        }
    }

    fn plan(&mut self) -> Result<Vec<Plan>, CatalogError> {
        let now = now_ms();
        let (library, edits) = self.catalog.as_ref().expect("opened");
        let local_setting = library.local_previews()?;
        let usage = library.preview_usage()?;
        let mut plans = Vec::new();
        for volume in library.volumes()? {
            let local = !volume.kind.offline_capable();
            // Off, with none stored: nothing to make, evict or count.
            if local
                && local_setting == LocalPreviews::Off
                && usage
                    .get(&volume.id)
                    .is_none_or(|usage| usage.previews == 0)
            {
                continue;
            }
            let candidates = library.preview_candidates(volume.id, now)?;
            let mut settings = HashMap::new();
            for candidate in candidates
                .iter()
                .filter(|candidate| candidate.has_develop_state)
            {
                if let Some(look) = edits.committed_version_settings(&candidate.version)? {
                    settings.insert(candidate.id.clone(), look);
                }
            }
            plans.push(Plan {
                volume,
                local,
                candidates,
                settings,
            });
        }
        if let Ok(mut mounts) = self.shared.mounts.lock() {
            *mounts = plans
                .iter()
                .filter(|plan| !plan.local)
                .map(|plan| plan.volume.mount_path.clone())
                .collect();
        }
        if let Ok(mut mounts) = self.shared.local_mounts.lock() {
            *mounts = plans
                .iter()
                .filter(|plan| plan.local && local_setting != LocalPreviews::Off)
                .map(|plan| plan.volume.mount_path.clone())
                .collect();
        }
        self.totals.local.setting = local_setting;
        Ok(plans)
    }

    fn pass(&mut self, generation: u64) -> Result<PassEnd, Interrupt> {
        self.checkpoint(generation)?;
        if self.config.scans.as_ref().is_some_and(|scans| scans.busy()) {
            self.totals.activity = PassActivity::WaitingForScan;
            self.publish();
            return Ok(PassEnd::WaitingForScan);
        }
        let catalog = (|| {
            let library = self.library();
            Ok::<_, CatalogError>((library.preview_budget()?, library.thumbnail_keeping()?))
        })();
        let (budget, keeping) = match catalog {
            Ok(settings) => settings,
            Err(error) => {
                self.fail(&error);
                return Ok(PassEnd::Failed);
            }
        };
        let planned = SystemTime::now();
        let mut plans = match self.plan() {
            Ok(plans) => plans,
            Err(error) => {
                self.fail(&error);
                return Ok(PassEnd::Failed);
            }
        };
        self.totals.activity = PassActivity::Working;
        self.totals.message = None;
        self.totals.budget = budget;
        self.totals.keeping = keeping;
        self.summarize(&plans);
        self.publish();

        self.move_thumbnails(&plans, keeping, planned, generation)?;
        self.mark_stale(&plans);
        // Taken only now: a pass that ends or plans again before evicting
        // leaves Free Space Now and Clear Previews… for the next one.
        let (free_now, clear) = self
            .shared
            .requests
            .lock()
            .map(|mut requests| {
                (
                    std::mem::take(&mut requests.free_now),
                    std::mem::take(&mut requests.clear),
                )
            })
            .unwrap_or((false, false));
        // Clearing evicts every unpinned preview, and so makes none of
        // *All photos*' this pass.
        let room = if clear { 0 } else { budget };
        self.evict(&mut plans, room, free_now);
        self.summarize(&plans);
        self.publish();
        let end = self.make(&plans, room, generation)?;
        // The figures after making: plan once more (cheap next to making).
        if let Ok(plans) = self.plan() {
            self.summarize(&plans);
        }
        self.totals.activity = match end {
            PassEnd::LowDisk => PassActivity::LowDisk,
            PassEnd::WaitingForScan => PassActivity::WaitingForScan,
            PassEnd::Finished => PassActivity::Idle,
            PassEnd::Failed => PassActivity::Failed,
        };
        if matches!(end, PassEnd::Finished | PassEnd::LowDisk) {
            self.totals.passes += 1;
        }
        self.publish();
        Ok(end)
    }

    /// Moves `batch`'s files to `target`, stopping early once the pass is
    /// cancelled, the app is quitting or [`MOVE_BATCH_TIME`] has passed.
    /// Returns those moved, and whether it was interrupted.
    fn move_batch(
        &self,
        batch: Vec<(PhotoId, CacheEntry)>,
        target: Storage,
    ) -> (Vec<(PhotoId, String)>, bool) {
        let started = Instant::now();
        let mut moved = Vec::with_capacity(batch.len());
        for (photo, entry) in batch {
            if self.shared.cancel.load(Ordering::Acquire) {
                return (moved, true);
            }
            if started.elapsed() > MOVE_BATCH_TIME {
                break;
            }
            match self
                .config
                .store
                .move_thumbnail(&entry.cache_key, entry.storage, target)
            {
                Ok(()) => moved.push((photo, entry.cache_key)),
                // Copying across disks, refused as the app quits.
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    return (moved, true);
                }
                Err(_) => {}
            }
        }
        (moved, false)
    }

    /// Step 1: thumbnails of offline-capable volumes go where
    /// [`ThumbnailKeeping`] says; durable developed thumbnails no photo
    /// uses any more are deleted. The last developed thumbnail of a photo
    /// with no embedded preview stays until its current one is made, online
    /// or not: nothing makes it in the background, so a volume mounted for a
    /// moment would otherwise leave such photos blank once it is away again
    /// (#291 review). Records of last thumbnails
    /// ([`ThumbnailStore::remember_developed`]) of photos that are gone or
    /// no longer need one, written before the pass's plan (`planned`), are
    /// deleted.
    fn move_thumbnails(
        &mut self,
        plans: &[Plan],
        keeping: ThumbnailKeeping,
        planned: SystemTime,
        generation: u64,
    ) -> Result<(), Interrupt> {
        self.forget_last_developed(plans, planned);
        if self.config.store.durable_dir().is_none() {
            return Ok(());
        }
        let target = match keeping {
            ThumbnailKeeping::Durable => Storage::Durable,
            ThumbnailKeeping::Cache => Storage::Cache,
        };
        for plan in plans.iter().filter(|plan| !plan.local) {
            loop {
                self.checkpoint(generation)?;
                let batch =
                    match self
                        .library()
                        .thumbnails_to_move(plan.volume.id, target, MOVE_BATCH)
                    {
                        Ok(batch) => batch,
                        Err(error) => {
                            self.fail(&error);
                            break;
                        }
                    };
                // Held from the first move to the catalog's record of them,
                // so quitting waits for both or for neither: a file moved
                // is never left where its row does not say.
                let Some(writing) = render_core::writes::WRITES.enter() else {
                    return Err(Interrupt::Stop);
                };
                let (moved, interrupted) = self.move_batch(batch, target);
                if moved.is_empty() {
                    if interrupted {
                        return Err(Interrupt::Stop);
                    }
                    break;
                }
                self.totals.moved_thumbnails += moved.len() as u64;
                let recorded = self.library().set_thumbnail_storage(&moved, target);
                drop(writing);
                if let Err(error) = recorded {
                    self.fail(&error);
                    break;
                }
                if interrupted {
                    return Err(Interrupt::Stop);
                }
            }
        }
        let mut current = HashSet::new();
        for plan in plans.iter().filter(|plan| !plan.local) {
            for candidate in &plan.candidates {
                let Some(fingerprint) = candidate.fingerprint.as_deref() else {
                    continue;
                };
                let Some(settings) = developed_look(
                    plan.settings.get(&candidate.id),
                    candidate_without_preview(candidate),
                ) else {
                    continue;
                };
                let render_key =
                    settings.resolved_render_key_for(candidate_camera(candidate).as_deref());
                let key = developed_key(&candidate.id, fingerprint, &render_key);
                let store = &self.config.store;
                let mut keys = vec![key];
                // A photo with no embedded preview whose new look is not
                // made yet keeps its last one (#291 review): it is all it
                // can show while its volume is away.
                if candidate_without_preview(candidate)
                    && !store.contains_developed(&keys[0])
                    && let Some(last) = store.last_developed(&candidate.id)
                {
                    keys.push(last.cache_key);
                }
                let (from, to) = match target {
                    Storage::Durable => (Storage::Cache, Storage::Durable),
                    Storage::Cache => (Storage::Durable, Storage::Cache),
                };
                for key in keys {
                    if store.developed_path_in(from, &key).is_file()
                        && store.move_developed(&key, from, to).is_ok()
                    {
                        self.totals.moved_thumbnails += 1;
                    }
                    current.insert(key);
                }
            }
        }
        if let Ok(stored) = self.config.store.developed_keys_in(Storage::Durable) {
            for (key, _) in stored {
                if !current.contains(&key) {
                    let _ = std::fs::remove_file(
                        self.config.store.developed_path_in(Storage::Durable, &key),
                    );
                }
            }
        }
        Ok(())
    }

    /// The part of step 1 that deletes records of last developed thumbnails
    /// no photo needs: only photos on offline-capable volumes with no
    /// embedded preview keep one.
    fn forget_last_developed(&self, plans: &[Plan], planned: SystemTime) {
        let store = &self.config.store;
        let keep: HashSet<PathBuf> = plans
            .iter()
            .filter(|plan| !plan.local)
            .flat_map(|plan| &plan.candidates)
            .filter(|candidate| candidate_without_preview(candidate))
            .map(|candidate| store.last_developed_path(&candidate.id))
            .collect();
        store.forget_last_developed(&keep, planned);
    }

    /// Step 2: a preview that no longer shows the photo's settings (they
    /// changed, possibly offline) is stale until it is made again.
    fn mark_stale(&mut self, plans: &[Plan]) {
        let mut changes = Vec::new();
        for plan in plans {
            for candidate in &plan.candidates {
                let (Some(preview), Some(wanted)) = (&candidate.preview, plan.wanted(candidate))
                else {
                    continue;
                };
                let stale = !wanted.shows(&preview.entry)
                    && candidate.fingerprint.as_deref()
                        == Some(preview.entry.source_fingerprint.as_str());
                if stale != preview.stale {
                    changes.push((candidate.id.clone(), stale));
                }
            }
        }
        if !changes.is_empty()
            && let Err(error) = self.library().set_previews_stale(&changes)
        {
            self.fail(&error);
        }
    }

    /// Step 3: unpinned previews over the budget go, least recently shown
    /// first; never a pinned one, nor (unless `free_now`) one whose volume
    /// is not online. An unpinned preview of a file that changed goes too,
    /// while its volume is online.
    fn evict(&mut self, plans: &mut [Plan], budget: u64, free_now: bool) {
        let mut unpinned = Vec::new();
        let mut gone = Vec::new();
        for (index, plan) in plans.iter().enumerate() {
            let online = plan.volume.state == VolumeState::Online;
            for (at, candidate) in plan.candidates.iter().enumerate() {
                let Some(preview) = &candidate.preview else {
                    continue;
                };
                if candidate.need == PreviewNeed::Pinned {
                    continue;
                }
                let changed = candidate.fingerprint.as_deref()
                    != Some(preview.entry.source_fingerprint.as_str());
                if changed && online {
                    gone.push((index, at));
                    continue;
                }
                unpinned.push((
                    preview.last_used_unix_ms(),
                    preview.entry.byte_size,
                    online || free_now,
                    index,
                    at,
                ));
            }
        }
        let mut used: u64 = unpinned.iter().map(|preview| preview.1).sum();
        unpinned.sort_by_key(|preview| preview.0);
        for (_, size, evictable, index, at) in unpinned {
            if used <= budget {
                break;
            }
            if evictable {
                gone.push((index, at));
                used -= size;
            }
        }
        self.totals.unpinned_bytes = used;
        if gone.is_empty() {
            return;
        }
        let mut keys = Vec::new();
        for (index, at) in &gone {
            let candidate = &mut plans[*index].candidates[*at];
            if let Some(preview) = candidate.preview.take() {
                self.config.store.remove_preview(&preview.entry.cache_key);
                keys.push((candidate.id.clone(), preview.entry.cache_key));
            }
        }
        match self.library().remove_previews(&keys) {
            Ok(removed) => self.totals.evicted += removed as u64,
            Err(error) => self.fail(&error),
        }
    }

    /// Step 4: the missing pinned previews, then stale ones, on online
    /// volumes, the focused folder first; then wanted ones (this Mac's
    /// photos under *All photos*) while unpinned previews stay within
    /// `budget`, leaving a twentieth of it for photos as they are viewed.
    fn make(&mut self, plans: &[Plan], budget: u64, generation: u64) -> Result<PassEnd, Interrupt> {
        let room = budget - budget / 20;
        let focus = self
            .shared
            .requests
            .lock()
            .ok()
            .and_then(|requests| requests.focus.clone());
        let mut work: Vec<(u8, &Plan, &PreviewCandidate, WantedPreview)> = Vec::new();
        for plan in plans {
            if plan.volume.state != VolumeState::Online {
                continue;
            }
            for candidate in &plan.candidates {
                if !candidate.indexed || candidate.need == PreviewNeed::Never {
                    continue;
                }
                let Some(wanted) = plan.wanted(candidate) else {
                    continue;
                };
                let current = candidate
                    .preview
                    .as_ref()
                    .is_some_and(|preview| wanted.shows(&preview.entry));
                if current {
                    continue;
                }
                let order = match (candidate.need, &candidate.preview) {
                    (PreviewNeed::Pinned, _) => 0,
                    // A viewed preview whose settings changed: re-render.
                    (_, Some(_)) => 1,
                    (PreviewNeed::Wanted, None) => 2,
                    (_, None) => continue,
                };
                let focused = focus
                    .as_ref()
                    .is_some_and(|folder| candidate.path.starts_with(folder));
                work.push((order * 2 + u8::from(!focused), plan, candidate, wanted));
            }
        }
        work.sort_by_key(|item| item.0);
        let mut failures: HashMap<VolumeId, u32> = HashMap::new();
        for (_, plan, candidate, wanted) in work {
            self.checkpoint(generation)?;
            if failures.get(&plan.volume.id).copied().unwrap_or(0) >= FAILURES_BEFORE_SKIPPING {
                continue;
            }
            if self.config.scans.as_ref().is_some_and(|scans| scans.busy()) {
                return Ok(PassEnd::WaitingForScan);
            }
            let wanted_only = candidate.need == PreviewNeed::Wanted && candidate.preview.is_none();
            if wanted_only
                && self
                    .totals
                    .unpinned_bytes
                    .saturating_add(self.totals.average_preview_bytes)
                    > room
            {
                continue;
            }
            let store_dir = self
                .config
                .store
                .durable_dir()
                .map_or_else(|| self.config.store.preview_root(), Path::to_path_buf);
            let _ = std::fs::create_dir_all(&store_dir);
            let free = (self.config.free_space)(&store_dir);
            self.totals.free_bytes = free;
            if free.is_some_and(|free| free < self.config.free_space_floor) {
                self.totals.message = Some(format!(
                    "Stopped: less than {} GB free on this Mac",
                    self.config.free_space_floor / 1_000_000_000
                ));
                return Ok(PassEnd::LowDisk);
            }
            let fingerprint = candidate.fingerprint.clone().unwrap_or_default();
            match self.render(&candidate.path, &fingerprint, &wanted, None) {
                Ok(entry) => {
                    failures.remove(&plan.volume.id);
                    match self.record(candidate, &entry, false) {
                        Ok(true) if candidate.need != PreviewNeed::Pinned => {
                            let old = candidate
                                .preview
                                .as_ref()
                                .map_or(0, |preview| preview.entry.byte_size);
                            self.totals.unpinned_bytes = self
                                .totals
                                .unpinned_bytes
                                .saturating_sub(old)
                                .saturating_add(entry.byte_size);
                        }
                        Ok(_) => {}
                        Err(error) => self.fail(&error),
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    return Err(Interrupt::Stop);
                }
                Err(_) => *failures.entry(plan.volume.id).or_default() += 1,
            }
            if self.last_status.elapsed() >= STATUS_INTERVAL {
                self.publish();
            }
        }
        Ok(PassEnd::Finished)
    }

    fn summarize(&mut self, plans: &[Plan]) {
        let (count, bytes) = plans
            .iter()
            .flat_map(|plan| &plan.candidates)
            .filter_map(|candidate| candidate.preview.as_ref())
            .fold((0_u64, 0_u64), |(count, bytes), preview| {
                (count + 1, bytes + preview.entry.byte_size)
            });
        let average = bytes.checked_div(count).unwrap_or(ESTIMATED_PREVIEW_BYTES);
        self.totals.average_preview_bytes = average;
        self.totals.preview_bytes = bytes;
        let mut local = LocalPreviewStatus {
            setting: self.totals.local.setting,
            ..LocalPreviewStatus::default()
        };
        for candidate in plans
            .iter()
            .filter(|plan| plan.local)
            .flat_map(|plan| &plan.candidates)
        {
            local.photos += 1;
            if let Some(preview) = &candidate.preview {
                local.previews += 1;
                local.bytes += preview.entry.byte_size;
                local.stale += u64::from(preview.stale);
            }
        }
        self.totals.local = local;
        let mut unpinned = plans
            .iter()
            .filter(|plan| plan.local)
            .flat_map(|plan| &plan.candidates)
            .filter(|candidate| candidate.need != PreviewNeed::Pinned)
            .filter_map(|candidate| candidate.preview.as_ref())
            .map(|preview| preview.entry.byte_size)
            .sum::<u64>();
        let settings = self
            .catalog
            .as_ref()
            .and_then(|(library, _)| library.volume_previews().ok())
            .unwrap_or_default();
        self.totals.volumes = plans
            .iter()
            .filter(|plan| !plan.local)
            .map(|plan| {
                let mut status = VolumePreviewStatus {
                    volume: plan.volume.id,
                    policy: PreviewPolicy::default(),
                    rules: PreviewRules::default(),
                    online: plan.volume.state == VolumeState::Online,
                    photos: plan.candidates.len() as u64,
                    offline_previews: 0,
                    bytes: 0,
                    pinned: 0,
                    queued: 0,
                    stale: 0,
                    thumbnail_only: 0,
                    no_preview: 0,
                    durable_thumbnails: 0,
                    durable_thumbnail_bytes: 0,
                    choices: [PolicyCost::default(); 4],
                };
                if let Some(settings) = settings
                    .iter()
                    .find(|settings| settings.volume == plan.volume.id)
                {
                    status.policy = settings.policy;
                    status.rules = settings.rules;
                }
                for (choice, policy) in status.choices.iter_mut().zip(PreviewPolicy::ALL) {
                    choice.policy = policy;
                }
                for candidate in &plan.candidates {
                    let wanted = plan.wanted(candidate);
                    let current = match (&candidate.preview, &wanted) {
                        (Some(preview), Some(wanted)) => wanted.shows(&preview.entry),
                        _ => false,
                    };
                    match (&candidate.preview, &candidate.thumbnail) {
                        (Some(preview), _) => {
                            status.offline_previews += 1;
                            status.bytes += preview.entry.byte_size;
                            status.stale += u64::from(preview.stale);
                            if candidate.need != PreviewNeed::Pinned {
                                unpinned += preview.entry.byte_size;
                            }
                        }
                        (None, Some(_)) => status.thumbnail_only += 1,
                        (None, None) => status.no_preview += 1,
                    }
                    if let Some(thumbnail) = &candidate.thumbnail
                        && thumbnail.storage == Storage::Durable
                    {
                        status.durable_thumbnails += 1;
                        status.durable_thumbnail_bytes += thumbnail.byte_size;
                    }
                    if candidate.need == PreviewNeed::Pinned {
                        status.pinned += 1;
                        if !current && candidate.indexed && wanted.is_some() {
                            status.queued += 1;
                        }
                    }
                    for (choice, pinned) in status.choices.iter_mut().zip(candidate.pinned_under) {
                        if !pinned || !candidate.indexed {
                            continue;
                        }
                        choice.pinned += 1;
                        if current {
                            choice.disk_bytes += candidate
                                .preview
                                .as_ref()
                                .map_or(0, |preview| preview.entry.byte_size);
                            continue;
                        }
                        choice.missing += 1;
                        choice.disk_bytes += average;
                        choice.more_disk_bytes += average;
                        if wanted.as_ref().is_some_and(WantedPreview::developed) {
                            choice.missing_developed += 1;
                            choice.read_bytes += candidate.byte_size.unwrap_or(ESTIMATED_RAW_READ);
                        } else {
                            choice.read_bytes += ESTIMATED_EMBEDDED_READ;
                        }
                    }
                }
                status
            })
            .collect();
        self.totals.unpinned_bytes = unpinned;
    }
}

fn rgba_to_rgb(width: u32, height: u32, rgba8: &[u8]) -> Option<RgbImage> {
    let rgb = rgba8
        .chunks_exact(4)
        .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
        .collect();
    RgbImage::from_raw(width, height, rgb)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

/// Free bytes for an unprivileged user on the disk holding `path`.
pub fn free_bytes(path: &Path) -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: `statfs` fills the zeroed struct for a NUL-terminated
        // path and touches nothing else.
        unsafe {
            let mut stats: libc::statfs = std::mem::zeroed();
            if libc::statfs(path.as_ptr(), &mut stats) != 0 {
                return None;
            }
            Some(stats.f_bavail.saturating_mul(u64::from(stats.f_bsize)))
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_previews_follow_the_nearest_mark_then_the_policy() {
        let plan = IndexPreviews {
            all: true,
            marks: vec![
                (PathBuf::from("/Volumes/nas/Scans"), OfflineMark::Exclude),
                (PathBuf::from("/Volumes/nas/Scans/Best"), OfflineMark::Pin),
            ],
        };
        assert!(plan.wants(Path::new("/Volumes/nas/2024/a.raf")));
        assert!(!plan.wants(Path::new("/Volumes/nas/Scans/1998/a.raf")));
        assert!(plan.wants(Path::new("/Volumes/nas/Scans/Best/a.raf")));
        let pinned_only = IndexPreviews {
            all: false,
            marks: vec![(PathBuf::from("/Volumes/nas/Rome"), OfflineMark::Pin)],
        };
        assert!(pinned_only.wants(Path::new("/Volumes/nas/Rome/a.raf")));
        assert!(!pinned_only.wants(Path::new("/Volumes/nas/Romeo/a.raf")));
    }

    #[test]
    fn a_developed_preview_is_wanted_only_for_edits_beyond_framing() {
        let photo = PhotoId::from_catalog("a");
        let plain = WantedPreview::of(&photo, "fp", None, None, false);
        assert!(!plain.developed());
        let mut framed = DevelopSettings::default();
        framed.adjustments.geometry.quarter_turns = 1;
        let turned = WantedPreview::of(&photo, "fp", Some(&framed), None, false);
        assert!(!turned.developed());
        assert_eq!(turned.key(), plain.key());
        let mut edited = DevelopSettings::default();
        edited.adjustments.light.exposure_ev = 0.5;
        let developed = WantedPreview::of(&photo, "fp", Some(&edited), None, false);
        assert!(developed.developed());
        assert_ne!(developed.key(), plain.key());
        assert_ne!(
            developed.key(),
            WantedPreview::of(&photo, "fp2", Some(&edited), None, false).key()
        );
    }

    /// A photo with no embedded preview (#291) has a developed preview even
    /// unedited: of the defaults, of its framing, or of its edits.
    #[test]
    fn a_photo_without_an_embedded_preview_wants_a_developed_one() {
        let photo = PhotoId::from_catalog("a");
        let unedited = WantedPreview::of(&photo, "fp", None, None, true);
        let WantedPreview::Developed { settings, .. } = &unedited else {
            panic!("{unedited:?}");
        };
        assert_eq!(**settings, DevelopSettings::default());
        assert_ne!(
            unedited.key(),
            WantedPreview::of(&photo, "fp", None, None, false).key()
        );
        assert_eq!(
            WantedPreview::of(&photo, "fp", Some(&DevelopSettings::default()), None, true),
            unedited,
            "reset to the defaults, the same preview"
        );
        let mut framed = DevelopSettings::default();
        framed.adjustments.geometry.quarter_turns = 1;
        let turned = WantedPreview::of(&photo, "fp", Some(&framed), None, true);
        assert!(turned.developed());
        assert_ne!(turned.key(), unedited.key(), "framing is rendered");
        let mut edited = DevelopSettings::default();
        edited.adjustments.light.exposure_ev = 0.5;
        assert_eq!(
            WantedPreview::of(&photo, "fp", Some(&edited), None, true),
            WantedPreview::of(&photo, "fp", Some(&edited), None, false),
            "edits are developed either way"
        );
    }

    /// An unedited photo's preview may be its developed look rather than
    /// its camera preview (#526): both show it, an edit shows in neither.
    #[test]
    fn an_unedited_photo_is_shown_by_its_developed_look_too() {
        let photo = PhotoId::from_catalog("a");
        let entry = |key: &str, origin| CacheEntry {
            kind: catalog_sqlite::PreviewKind::Preview,
            storage: Storage::Durable,
            cache_key: key.to_owned(),
            pipeline_version: 1,
            origin,
            width: 3840,
            height: 2560,
            byte_size: 1,
            source_fingerprint: "fp".to_owned(),
            edit_revision: None,
        };
        let plain = WantedPreview::of(&photo, "fp", None, None, false);
        let developed = plain.developed_look();
        assert!(developed.developed());
        assert!(plain.shows(&entry(plain.key(), PreviewOrigin::Embedded)));
        assert!(plain.shows(&entry(developed.key(), PreviewOrigin::Developed)));
        let mut framed = DevelopSettings::default();
        framed.adjustments.geometry.quarter_turns = 1;
        let turned = WantedPreview::of(&photo, "fp", Some(&framed), None, false);
        assert!(
            !turned.shows(&entry(developed.key(), PreviewOrigin::Developed)),
            "framing is rendered"
        );
        assert!(turned.shows(&entry(
            turned.developed_look().key(),
            PreviewOrigin::Developed
        )));
        let mut edited = DevelopSettings::default();
        edited.adjustments.light.exposure_ev = 0.5;
        let edited = WantedPreview::of(&photo, "fp", Some(&edited), None, false);
        assert!(!edited.shows(&entry(plain.key(), PreviewOrigin::Embedded)));
        assert!(!edited.shows(&entry(developed.key(), PreviewOrigin::Developed)));
        assert_eq!(edited.developed_look(), edited);
    }

    #[test]
    fn previews_follow_the_screen_within_bounds() {
        assert_eq!(preview_long_edge(None), PREVIEW_LONG_EDGE);
        assert_eq!(preview_long_edge(Some(2880)), 2880);
        assert_eq!(preview_long_edge(Some(5120)), MAX_PREVIEW_LONG_EDGE);
        assert_eq!(preview_long_edge(Some(640)), MIN_PREVIEW_LONG_EDGE);
    }

    #[test]
    fn the_free_space_of_the_temp_disk_is_known() {
        if cfg!(target_os = "macos") {
            assert!(free_bytes(&std::env::temp_dir()).is_some_and(|free| free > 0));
        }
    }
}
