//! The background library indexer.
//!
//! [`IndexService::scan`] opens a folder as a library root and keeps the
//! catalog in step with it on background threads:
//!
//! 1. It immediately publishes what the catalog already knows about the root
//!    ([`IndexEvent::Snapshot`]), so a previously opened folder shows its
//!    thumbnails before any original is touched.
//! 2. A coordinator walks the folder in path order, registering files in
//!    small, growing batches. New and changed files, and indexed photos whose
//!    metadata an older [`EXTRACTOR_VERSION`] wrote, and unsupported photos
//!    indexed before the decoder's [`SUPPORT_VERSION`], are queued for a
//!    bounded worker pool; other files whose identity is unchanged and whose cached
//!    thumbnail exists cost one `stat`.
//! 3. Workers read capture metadata and the embedded preview through
//!    `raw-loader`, write an oriented thumbnail to the cache, and send the
//!    result back; the coordinator records results in batches.
//! 4. Only a scan that listed a folder, on a volume that is online with
//!    the expected identity, marks the photos it did not see there
//!    *missing*. An absent volume, an unanswered probe, a refused access or
//!    a cancelled scan writes no availability: the volume's own state shows
//!    its photos as offline (#227).
//!
//! The folder is resolved (canonicalized) on the scan thread with a
//! deadline, and filed under its volume by the [`crate::VolumeMonitor`]
//! when one is configured, so nothing here runs on the caller's thread.
//!
//! Every event carries the [`ScanGeneration`] of the scan that produced it.
//! Starting a new scan cancels the previous one, and the service drops its
//! late events, so consumers only ever see the current scan. Originals are
//! opened read-only; nothing is written next to them.
//!
//! A scan covers a folder subtree: a catalogued folder, or a folder inside
//! one, which is scanned as itself (opening it does not catalogue it
//! again). Index workers read at utility priority, for imports too, so the
//! photo the person opens in Develop or the Loupe, or exports, reads first
//! when they share a network volume; with nothing else reading they run as
//! fast.
//! Besides the scan the person asked for (the *foreground* scan),
//! the service synchronises catalogued folders in the background
//! ([`IndexService::sync`], #227): one walk at a time per volume, volumes
//! in parallel, at utility priority on two workers each, and paused while
//! a foreground scan runs, so what the person asked for goes first. A
//! background scan reports through [`IndexEvent::Background`], whatever
//! the current foreground scan is.
//!
//! An import (#305, [`IndexService::import`]) catalogues only the files it
//! is fed, as File ▸ Import Photos… checks or copies them, in the
//! foreground (not behind other scans), logging each photo with the
//! import. It reports through
//! [`IndexEvent::Import`], is not cancelled by a scan, and proves nothing
//! missing.
//!
//! A *check* ([`IndexService::check`] in the foreground,
//! [`IndexService::check_in_background`] behind it, #399) walks a folder
//! as a scan does but adds nothing: the photos the catalog has there are
//! checked (changed, missing, back), and the files it lacks are only
//! counted ([`ScanProgress::uncatalogued`]). Showing a folder in the
//! sidebar and a volume coming back are checks; photos come in through an
//! import, a deliberate [`IndexService::sync`], or a scan of a folder the
//! person opened by path.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use catalog_sqlite::{
    CatalogError, ExposureTime, FileIdentity, GoneTwin, ImportChoice, IndexOutcome, IndexState,
    IndexedPhoto, Library, LibraryPhoto, LibraryRoot, PhotoFilter, PhotoId, PhotoImportId,
    PhotoMetadata, PreviewOrigin, ScanId, ScanOutcome, ScanRegistration, SourceFile, Storage,
    ThumbnailKeeping, Volume, VolumeId, VolumeKind, VolumeState,
};
use raw_loader::{CaptureMetadata, InspectOptions, RawDecodeError, RawDecoder};
use render_core::export::CaptureTime;

use crate::discover::{Discovery, file_identity, fingerprint, fingerprint_if_current};
use crate::monitor::{Holder, RefreshReason, VolumeHandle};
use crate::mounts::{Mount, MountSource, PROBE_DEADLINE, Reach, SystemMounts, with_deadline};
use crate::offline::IndexPreviews;
use crate::thumbnail::ThumbnailStore;

/// Bumped when the metadata the indexer extracts changes meaning. Indexed
/// photos from an older version are re-read when a scan next finds them
/// online, and keep their metadata and thumbnail until then.
///
/// - 2: the in-camera aspect (#87).
/// - 3: the full read-only details (#191): EXIF, the Fujifilm recipe,
///   embedded IPTC/XMP and an existing `.xmp` sidecar.
/// - 4: a Canon CRW's capture time and orientation, from its CIFF heap
///   (#275).
/// - 5: a Canon CRW's ISO, aperture, shutter speed and focal length, from
///   its CIFF `ShotInfo` (#281).
/// - 6: XMP GPS and sidecar stamps; file culling at first index (#191).
/// - 7: the developed size, without the margins some files store around
///   the image (#519).
///
/// Bumping this alone re-reads nothing: a bump that changes every format
/// also raises [`ALL_FORMATS_EXTRACTOR_VERSION`] to it, and one that changes
/// only some formats lists them at it in [`FORMAT_EXTRACTOR_VERSIONS`], so
/// only their photos are read again. A test holds this version to the
/// highest of those.
pub const EXTRACTOR_VERSION: u32 = 7;
/// The version below which a photo of any format is read again: the last
/// bump that changed every format's metadata.
const ALL_FORMATS_EXTRACTOR_VERSION: u32 = 7;
/// Formats (lower-case extensions) whose metadata a later bump changed, and
/// the version below which their photos are read again.
const FORMAT_EXTRACTOR_VERSIONS: &[(&str, u32)] = &[];

/// Whether a photo at `path` indexed by extractor `version` is read again.
pub fn needs_refresh(path: &Path, version: u32) -> bool {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    let required = FORMAT_EXTRACTOR_VERSIONS
        .iter()
        .find(|(format, _)| extension.as_deref() == Some(*format))
        .map_or(ALL_FORMATS_EXTRACTOR_VERSION, |(_, version)| *version);
    version < required
}
/// Bumped when the decoder opens files it refused before. Unsupported
/// photos indexed before the catalog first saw this version are read again
/// once, when a scan next finds them online.
///
/// - 1: LinearRaw DNGs: Apple ProRAW and film scanners (#279).
/// - 2: the embedded preview of a file that stays unsupported (#282).
/// - 3: floating-point LinearRaw DNGs, and LinearRaw DNGs over 500
///   million samples read reduced (#285).
pub const SUPPORT_VERSION: u32 = 3;
const FIRST_BATCH: usize = 16;
const MAX_BATCH: usize = 256;
const RESULT_BATCH: usize = 32;
/// How long a scan waits for the volume monitor to say which volume holds
/// its folder (a content probe can take a few seconds).
const VOLUME_ANSWER: Duration = Duration::from_secs(30);
/// Indexing workers per background synchronisation: two concurrent reads,
/// which a network share serves without starving the foreground (#227).
pub const BACKGROUND_WORKERS: usize = 2;
/// How often a paused background scan looks whether it may go on.
const PAUSE_POLL: Duration = Duration::from_millis(100);
/// Where macOS asks for access to folders and volumes.
pub const ACCESS_HINT: &str = "System Settings ▸ Privacy & Security ▸ Files and Folders";

/// Identifies one scan. Generations increase across all services in a
/// process.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ScanGeneration(u64);

impl ScanGeneration {
    pub const fn value(self) -> u64 {
        self.0
    }
}

static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

/// A folder a scan could not read (#411).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FolderProblem {
    pub folder: PathBuf,
    /// The system's reason ("Operation not permitted (os error 1)").
    pub reason: String,
    /// The app was refused access: [`ACCESS_HINT`] says where to give it.
    pub no_access: bool,
}

impl FolderProblem {
    fn of(folder: &Path, error: &io::Error) -> Self {
        Self {
            folder: folder.to_path_buf(),
            reason: error.to_string(),
            no_access: Reach::of_error(error) == Reach::NoAccess,
        }
    }
}

/// Counters for the current scan.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScanProgress {
    /// Supported files found so far.
    pub discovered: u64,
    /// Files that needed (re-)indexing.
    pub queued: u64,
    /// Queued files whose processing has finished.
    pub indexed: u64,
    /// Of `indexed`, how many were unsupported or failed.
    pub failed: u64,
    /// Whether the folder walk has finished.
    pub walk_complete: bool,
    /// Files found that an Add import left out, so not catalogued.
    pub left_out: u64,
    /// Files a check found that the catalog does not have (and no import
    /// left out): new photos that Sync Folder… would offer.
    pub uncatalogued: u64,
}

#[derive(Clone, Debug)]
pub enum IndexEvent {
    /// The catalog's rows under the scanned folder (and its subfolders),
    /// in path order, before the walk. Replaces whatever the consumer was
    /// showing. Every scan starts with one, except one whose catalog cannot
    /// be opened, which sends only `Finished(Failed)`, and a check of a
    /// folder no catalogued folder holds, which sends only
    /// `Finished(Completed)`.
    Snapshot {
        generation: ScanGeneration,
        /// The catalogued folder holding the scanned folder.
        root: LibraryRoot,
        /// The scanned folder, as the catalog derives it: `root`'s path or
        /// a folder inside it.
        folder: PathBuf,
        photos: Vec<LibraryPhoto>,
    },
    /// Rows that were discovered or changed (indexed, gone offline). Insert
    /// or replace by id.
    Updated {
        generation: ScanGeneration,
        photos: Vec<LibraryPhoto>,
        progress: ScanProgress,
    },
    /// The last event of a scan.
    Finished {
        generation: ScanGeneration,
        outcome: ScanOutcome,
        progress: ScanProgress,
        /// Why the scan failed, or which folders could not be read.
        message: Option<String>,
        /// The folders that could not be read, as in `message`.
        problems: Vec<FolderProblem>,
    },
    /// A background synchronisation's progress, delivered whatever the
    /// current foreground scan is.
    Background {
        generation: ScanGeneration,
        volume: VolumeId,
        /// The folder being synchronised.
        folder: PathBuf,
        change: SyncChange,
    },
    /// A volume's background queue ran out: its spinner stops.
    SyncIdle { volume: VolumeId },
    /// [`IndexService::add_folder`] catalogued `path` (as `root`), or
    /// could not.
    Added {
        path: PathBuf,
        result: Result<LibraryRoot, String>,
    },
    /// An import's progress ([`IndexService::import`]), delivered whatever
    /// the current foreground scan is. `Updated` carries the photos it
    /// catalogued (and later indexed).
    Import {
        import: PhotoImportId,
        /// The folder the photos were catalogued under.
        folder: PathBuf,
        change: SyncChange,
    },
}

/// What happened in a background synchronisation of one folder.
#[derive(Clone, Debug)]
pub enum SyncChange {
    Started,
    /// As [`IndexEvent::Updated`].
    Updated {
        photos: Vec<LibraryPhoto>,
        progress: ScanProgress,
    },
    /// As [`IndexEvent::Finished`].
    Finished {
        outcome: ScanOutcome,
        progress: ScanProgress,
        message: Option<String>,
        problems: Vec<FolderProblem>,
    },
}

impl IndexEvent {
    /// The scan that produced the event; none for [`Self::Added`],
    /// [`Self::SyncIdle`] and [`Self::Import`].
    pub const fn generation(&self) -> Option<ScanGeneration> {
        match self {
            Self::Snapshot { generation, .. }
            | Self::Updated { generation, .. }
            | Self::Finished { generation, .. }
            | Self::Background { generation, .. } => Some(*generation),
            Self::Added { .. } | Self::SyncIdle { .. } | Self::Import { .. } => None,
        }
    }
}

/// A volume's background synchronisation, for the spinner on its row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VolumeSync {
    /// The folder being walked now.
    pub running: Option<PathBuf>,
    /// Requests waiting behind it.
    pub pending: usize,
}

/// One request to synchronise a volume's catalogued folders, or one
/// folder on it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SyncRequest {
    folder: Option<PathBuf>,
    queued_ms: i64,
    /// Catalogues new files ([`IndexService::sync`]); otherwise a check.
    adds: bool,
    /// Walks even if a later scan covered the folder: a folder
    /// [`IndexService::add_folder`] just filed, which a check (#399) may
    /// cover without adding its photos.
    always: bool,
}

#[derive(Default)]
struct VolumeQueue {
    pending: VecDeque<SyncRequest>,
    running: Option<PathBuf>,
    /// Whether a thread is serving the queue.
    served: bool,
}

/// Holds background work back while foreground scans run.
#[derive(Default)]
struct Gate {
    foreground: Mutex<u32>,
    idle: Condvar,
}

impl Gate {
    fn enter(self: &Arc<Self>) -> GateGuard {
        *self.foreground.lock().expect("gate") += 1;
        GateGuard(Arc::clone(self))
    }

    fn busy(&self) -> bool {
        *self.foreground.lock().expect("gate") > 0
    }

    /// Waits until no foreground scan runs, or `stop` is set.
    fn wait_idle(&self, stop: &AtomicBool) {
        let mut foreground = self.foreground.lock().expect("gate");
        while *foreground > 0 && !stop.load(Ordering::Acquire) {
            foreground = self
                .idle
                .wait_timeout(foreground, PAUSE_POLL)
                .expect("gate")
                .0;
        }
    }
}

struct GateGuard(Arc<Gate>);

/// A view of the foreground scans, for background work that yields to them.
#[derive(Clone)]
pub struct ScanGate(Arc<Gate>);

impl ScanGate {
    /// Whether a foreground scan is running now.
    pub fn busy(&self) -> bool {
        self.0.busy()
    }

    /// Waits until no foreground scan runs, or `stop` is set.
    pub(crate) fn wait_idle(&self, stop: &AtomicBool) {
        self.0.wait_idle(stop);
    }

    /// Acts as a foreground scan until dropped, so background work
    /// (folder sync, offline previews, thumbnail rebuilds) waits before its
    /// next file: during an export, which reads originals from the same
    /// volumes, and in tests of what waits for scans.
    pub fn hold(&self) -> ScanHold {
        ScanHold(self.0.enter())
    }
}

/// [`ScanGate::hold`]'s stand-in scan.
pub struct ScanHold(#[allow(dead_code)] GateGuard);

impl Drop for GateGuard {
    fn drop(&mut self) {
        let mut foreground = self.0.foreground.lock().expect("gate");
        *foreground = foreground.saturating_sub(1);
        drop(foreground);
        self.0.idle.notify_all();
    }
}

/// What the background synchroniser shares with its threads.
struct Background {
    queues: Mutex<HashMap<VolumeId, VolumeQueue>>,
    gate: Arc<Gate>,
    stop: Arc<AtomicBool>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    /// Added folders not yet queued for their walk: the catalog may have
    /// them already, so the synchroniser is not idle.
    adding: AtomicUsize,
}

/// Called (from a background thread) after each event is queued, for
/// example to wake a UI event loop.
pub type Notify = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
pub struct IndexConfig {
    pub catalog_path: PathBuf,
    /// Where thumbnails are cached. Must not be inside a library root.
    pub cache_dir: PathBuf,
    pub workers: usize,
    pub notify: Option<Notify>,
    /// The volume monitor, which files folders under their volumes and
    /// keeps volume states current. Without one, the mount table is read
    /// directly and new volumes are filed by path.
    pub volumes: Option<VolumeHandle>,
    /// The durable preview store (#227, step 3): thumbnails of photos on
    /// network and external volumes, and offline previews. By default
    /// [`preview_store_dir`] of the catalog.
    pub store_dir: PathBuf,
}

/// The durable preview store beside a catalog: `catalog.sqlite3.previews`.
pub fn preview_store_dir(catalog_path: &Path) -> PathBuf {
    let mut name = catalog_path
        .file_name()
        .map(std::ffi::OsStr::to_os_string)
        .unwrap_or_default();
    name.push(".previews");
    catalog_path.with_file_name(name)
}

impl IndexConfig {
    pub fn new(catalog_path: PathBuf, cache_dir: PathBuf) -> Self {
        let cores = thread::available_parallelism().map_or(2, usize::from);
        Self {
            store_dir: preview_store_dir(&catalog_path),
            catalog_path,
            cache_dir,
            workers: cores.saturating_sub(1).clamp(1, 6),
            notify: None,
            volumes: None,
        }
    }

    /// The thumbnail cache with the durable store.
    pub fn thumbnails(&self) -> ThumbnailStore {
        ThumbnailStore::new(&self.cache_dir).with_durable(&self.store_dir)
    }

    pub fn with_volumes(mut self, volumes: VolumeHandle) -> Self {
        self.volumes = Some(volumes);
        self
    }

    pub fn with_notify(mut self, notify: Notify) -> Self {
        self.notify = Some(notify);
        self
    }
}

struct ActiveScan {
    generation: ScanGeneration,
    cancel: Arc<AtomicBool>,
    queue: Arc<WorkQueue>,
}

/// Runs one foreground scan at a time and background synchronisations per
/// volume; see the module docs.
pub struct IndexService {
    config: IndexConfig,
    events: Receiver<IndexEvent>,
    sender: Sender<IndexEvent>,
    current: Arc<AtomicU64>,
    active: Option<ActiveScan>,
    threads: Vec<JoinHandle<()>>,
    background: Arc<Background>,
}

impl IndexService {
    pub fn new(config: IndexConfig) -> Self {
        let (sender, events) = mpsc::channel();
        Self {
            config,
            events,
            sender,
            current: Arc::new(AtomicU64::new(0)),
            active: None,
            threads: Vec::new(),
            background: Arc::new(Background {
                queues: Mutex::new(HashMap::new()),
                gate: Arc::new(Gate::default()),
                stop: Arc::new(AtomicBool::new(false)),
                threads: Mutex::new(Vec::new()),
                adding: AtomicUsize::new(0),
            }),
        }
    }

    pub fn thumbnails(&self) -> ThumbnailStore {
        self.config.thumbnails()
    }

    /// Whether a foreground scan is running, for other background work
    /// (the offline previews' pass) to wait for.
    pub fn scan_gate(&self) -> ScanGate {
        ScanGate(Arc::clone(&self.background.gate))
    }

    /// Cancels any running scan and starts scanning `root`, leaving out
    /// what an Add import left out there.
    pub fn scan(&mut self, root: &Path) -> ScanGeneration {
        self.scan_target(root, PathScan::Add { explicit: false })
    }

    /// As [`Self::scan`], for a folder opened explicitly (by path or
    /// picked): what an Add import left out there comes in after all.
    pub fn scan_explicitly(&mut self, root: &Path) -> ScanGeneration {
        self.scan_target(root, PathScan::Add { explicit: true })
    }

    /// As [`Self::scan`], but adds nothing (#399): the photos the catalog
    /// has at or below `root` are checked, files it lacks are counted in
    /// [`ScanProgress::uncatalogued`], and `root` is not filed (it does not
    /// become a catalogued folder). A folder no catalogued folder holds is
    /// not walked at all.
    pub fn check(&mut self, root: &Path) -> ScanGeneration {
        self.scan_target(root, PathScan::Check)
    }

    fn scan_target(&mut self, root: &Path, mode: PathScan) -> ScanGeneration {
        self.cancel();
        self.threads.retain(|thread| !thread.is_finished());
        let generation = ScanGeneration(NEXT_GENERATION.fetch_add(1, Ordering::Relaxed));
        self.current.store(generation.0, Ordering::Release);
        let cancel = Arc::new(AtomicBool::new(false));
        let queue = Arc::new(WorkQueue::default());
        let context = ScanContext {
            generation,
            target: Target::Path {
                path: root.to_path_buf(),
                mode,
            },
            config: self.config.clone(),
            cancel: Arc::clone(&cancel),
            queue: Arc::clone(&queue),
            sender: self.sender.clone(),
            background: None,
            gate: Arc::clone(&self.background.gate),
            problems: Mutex::default(),
        };
        // Entered here, so background work queued after this call already
        // waits for it.
        let foreground = context.gate.enter();
        let thread = thread::Builder::new()
            .name(format!("library-scan-{}", generation.0))
            .spawn(move || {
                context.run();
                drop(foreground);
            })
            .expect("spawn library scan thread");
        self.threads.push(thread);
        self.active = Some(ActiveScan {
            generation,
            cancel,
            queue,
        });
        generation
    }

    /// Stops the running scan. Its `Finished(Cancelled)` event is still
    /// delivered; work already done stays recorded.
    pub fn cancel(&mut self) {
        if let Some(active) = self.active.take() {
            active.cancel.store(true, Ordering::Release);
            active.queue.close();
        }
    }

    /// Cancels the running scan and delivers none of its events still to
    /// come, its `Finished(Cancelled)` included: what shows next is not a
    /// scan. Work already done stays recorded.
    pub fn cancel_and_forget(&mut self) {
        self.cancel();
        let generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
        self.current.store(generation, Ordering::Release);
    }

    /// The generation whose events are delivered.
    pub fn current_generation(&self) -> Option<ScanGeneration> {
        match self.current.load(Ordering::Acquire) {
            0 => None,
            value => Some(ScanGeneration(value)),
        }
    }

    /// Indexes these photos (typically the visible grid cells) before
    /// others, replacing the previous priority list.
    pub fn prioritize(&self, photos: &[PhotoId]) {
        if let Some(active) = &self.active {
            active.queue.prioritize(photos);
        }
    }

    /// The next event of the current scan, if one is ready.
    pub fn try_event(&self) -> Option<IndexEvent> {
        loop {
            match self.events.try_recv() {
                Ok(event) if self.admits(&event) => return Some(event),
                Ok(_) => {}
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => return None,
            }
        }
    }

    /// Waits up to `timeout` for the next event of the current scan.
    pub fn next_event(&self, timeout: Duration) -> Option<IndexEvent> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            match self.events.recv_timeout(remaining) {
                Ok(event) if self.admits(&event) => return Some(event),
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return None,
            }
        }
    }

    fn admits(&self, event: &IndexEvent) -> bool {
        match event {
            IndexEvent::Background { .. }
            | IndexEvent::Added { .. }
            | IndexEvent::SyncIdle { .. }
            | IndexEvent::Import { .. } => true,
            _ => event
                .generation()
                .is_some_and(|generation| generation.0 == self.current.load(Ordering::Acquire)),
        }
    }

    /// Synchronises `volume`'s catalogued folders (or only `folder`, a
    /// catalogued folder or a folder inside one) in the background,
    /// cataloguing new files: after what is queued for the volume, paused
    /// while a foreground scan runs. A request already waiting is not
    /// queued twice, and one whose folder a scan finished after it was
    /// asked for is skipped. Returns at once.
    pub fn sync(&self, volume: VolumeId, folder: Option<PathBuf>) {
        self.sync_handle().sync(volume, folder, true, false);
    }

    /// As [`Self::sync`], but a check (#399): adds nothing, so only the
    /// photos the catalog has are checked.
    pub fn check_in_background(&self, volume: VolumeId, folder: Option<PathBuf>) {
        self.sync_handle().sync(volume, folder, false, false);
    }

    fn sync_handle(&self) -> SyncHandle {
        SyncHandle {
            config: self.config.clone(),
            background: Arc::clone(&self.background),
            sender: self.sender.clone(),
        }
    }

    /// Catalogues `path` (filed under its volume off this thread, as a
    /// scan does) and synchronises it in the background; reports with
    /// [`IndexEvent::Added`]. A folder inside a catalogued folder is
    /// already catalogued and is only synchronised.
    pub fn add_folder(&self, path: &Path) {
        let path = path.to_path_buf();
        let handle = self.sync_handle();
        // Counted from now until its walk is queued, so nothing looks idle
        // in between.
        self.background.adding.fetch_add(1, Ordering::AcqRel);
        let thread = thread::Builder::new()
            .name("library-add-folder".to_owned())
            .spawn(move || {
                struct Added<'a>(&'a AtomicUsize);
                impl Drop for Added<'_> {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, Ordering::AcqRel);
                    }
                }
                let _added = Added(&handle.background.adding);
                let SyncHandle { config, sender, .. } = &handle;
                let (resolved, reach) = resolve(&path);
                let filed = Library::open(&config.catalog_path).and_then(|mut library| {
                    let filed = file_folder(config, &mut library, &resolved, reach)?;
                    // Added explicitly: what an Add import left out there
                    // comes in.
                    if reach == Reach::Reachable && filed.undecided.is_none() {
                        library.include_left_out(filed.root.volume, &filed.relative)?;
                    }
                    Ok(filed)
                });
                let result = match filed {
                    Ok(filed) if reach == Reach::Reachable && filed.undecided.is_none() => {
                        let volume = filed.root.volume;
                        let _ = sender.send(IndexEvent::Added {
                            path,
                            result: Ok(filed.root),
                        });
                        Some((volume, filed.folder))
                    }
                    Ok(filed) => {
                        let message = filed.undecided.unwrap_or_else(|| match reach {
                            Reach::NoAccess => format!(
                                "Lysarkiv needs access to {}: {ACCESS_HINT}",
                                path.display()
                            ),
                            Reach::Unresponsive => format!("{} is not responding", path.display()),
                            _ => format!("{} was not found", path.display()),
                        });
                        let _ = sender.send(IndexEvent::Added {
                            path,
                            result: Err(message),
                        });
                        None
                    }
                    Err(error) => {
                        let _ = sender.send(IndexEvent::Added {
                            path,
                            result: Err(error.to_string()),
                        });
                        None
                    }
                };
                if let Some(notify) = &config.notify {
                    notify();
                }
                if let Some((volume, folder)) = result {
                    handle.sync(volume, Some(folder), true, true);
                }
            })
            .expect("spawn library add thread");
        let mut threads = self.background.threads.lock().expect("sync threads");
        threads.retain(|thread| !thread.is_finished());
        threads.push(thread);
    }

    /// Catalogues the files `feed` sends (batches of paths inside
    /// `folder`, or inside a folder `folder` is in) as `import`, at
    /// foreground priority on its own thread. `folder` is filed as a scan
    /// files it (it becomes a catalogued folder unless one holds it). Each
    /// photo is logged with the import when it is registered, then indexed.
    /// The import ends when `feed` closes (or [`ImportHandle::stop`] is
    /// called) and what was fed is indexed; it reports through
    /// [`IndexEvent::Import`]. Only stopping the service cancels it.
    ///
    /// With `choice` (Add), what the import left out of `folder` is
    /// recorded once it is filed, so later scans and syncs leave it out
    /// too (see [`Library::record_import_choice`]).
    pub fn import(
        &self,
        import: PhotoImportId,
        folder: &Path,
        feed: Receiver<Vec<PathBuf>>,
        choice: Option<ImportChoice>,
    ) -> ImportHandle {
        self.import_with_metadata(import, folder, feed, choice, true)
    }

    /// Imports with the person's explicit first-index culling preference.
    pub fn import_with_metadata(
        &self,
        import: PhotoImportId,
        folder: &Path,
        feed: Receiver<Vec<PathBuf>>,
        choice: Option<ImportChoice>,
        adopt_file_culling: bool,
    ) -> ImportHandle {
        let stop_feed = Arc::new(AtomicBool::new(false));
        let context = ScanContext {
            generation: ScanGeneration(NEXT_GENERATION.fetch_add(1, Ordering::Relaxed)),
            target: Target::Import {
                import,
                folder: folder.to_path_buf(),
                feed,
                stop_feed: Arc::clone(&stop_feed),
                choice,
                adopt_file_culling,
            },
            config: self.config.clone(),
            cancel: Arc::clone(&self.background.stop),
            queue: Arc::new(WorkQueue::default()),
            sender: self.sender.clone(),
            background: None,
            gate: Arc::clone(&self.background.gate),
            problems: Mutex::default(),
        };
        let foreground = context.gate.enter();
        let thread = thread::Builder::new()
            .name(format!("library-import-{}", import.value()))
            .spawn(move || {
                context.run();
                drop(foreground);
            })
            .expect("spawn library import thread");
        let mut threads = self.background.threads.lock().expect("sync threads");
        threads.retain(|thread| !thread.is_finished());
        threads.push(thread);
        ImportHandle { stop_feed }
    }

    /// Whether a folder `add_folder` was given is still being filed, before
    /// its walk is queued.
    pub fn adding(&self) -> bool {
        self.background.adding.load(Ordering::Acquire) > 0
    }

    /// Every volume with background work queued or running.
    pub fn syncing(&self) -> Vec<(VolumeId, VolumeSync)> {
        let queues = self.background.queues.lock().expect("sync queues");
        let mut syncing: Vec<(VolumeId, VolumeSync)> = queues
            .iter()
            .filter(|(_, queue)| queue.running.is_some() || !queue.pending.is_empty())
            .map(|(volume, queue)| {
                (
                    *volume,
                    VolumeSync {
                        running: queue.running.clone(),
                        pending: queue.pending.len(),
                    },
                )
            })
            .collect();
        syncing.sort_by_key(|(volume, _)| *volume);
        syncing
    }

    /// Whether background work is waiting for a foreground scan to end.
    pub fn background_paused(&self) -> bool {
        self.background.gate.busy() && !self.syncing().is_empty()
    }

    /// Waits up to `timeout` until no background work is queued or running
    /// (for tests and the bench).
    pub fn wait_synced(&self, timeout: Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            let idle = !self.adding()
                && self
                    .background
                    .queues
                    .lock()
                    .expect("sync queues")
                    .values()
                    .all(|queue| !queue.served);
            if idle {
                return true;
            }
            thread::sleep(Duration::from_millis(10));
        }
        false
    }

    /// Whether the running scan (if any) is still the current one.
    pub fn is_scanning(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| active.generation.0 == self.current.load(Ordering::Acquire))
            && self.threads.iter().any(|thread| !thread.is_finished())
    }
}

impl IndexService {
    /// Cancels the scan and the background synchronisations and hands their
    /// threads over without waiting (#234). Each finishes only the file it
    /// is on; thumbnails are written atomically and the catalog in whole
    /// transactions, so a thread the process exits under leaves no half
    /// record.
    pub fn stop_threads(&mut self) -> Vec<JoinHandle<()>> {
        self.cancel();
        self.background.stop.store(true, Ordering::Release);
        let mut threads: Vec<_> = self.threads.drain(..).collect();
        threads.append(&mut self.background.threads.lock().expect("sync threads"));
        threads
    }
}

impl Drop for IndexService {
    fn drop(&mut self) {
        for thread in self.stop_threads() {
            let _ = thread.join();
        }
    }
}

/// Ends an [`IndexService::import`] early: what was fed so far is still
/// catalogued and indexed.
#[derive(Clone, Debug)]
pub struct ImportHandle {
    stop_feed: Arc<AtomicBool>,
}

impl ImportHandle {
    /// Takes no more files from the feed.
    pub fn stop(&self) {
        self.stop_feed.store(true, Ordering::Release);
    }
}

/// What starts background synchronisations, from the service or a thread
/// of its own.
#[derive(Clone)]
struct SyncHandle {
    config: IndexConfig,
    background: Arc<Background>,
    sender: Sender<IndexEvent>,
}

impl SyncHandle {
    /// See [`IndexService::sync`] (`adds`) and
    /// [`IndexService::check_in_background`]. A check waiting for the same
    /// folder becomes a sync rather than queueing both.
    fn sync(&self, volume: VolumeId, folder: Option<PathBuf>, adds: bool, always: bool) {
        if self.background.stop.load(Ordering::Acquire) {
            return;
        }
        let request = SyncRequest {
            folder,
            queued_ms: now_ms(),
            adds,
            always,
        };
        let mut queues = self.background.queues.lock().expect("sync queues");
        let queue = queues.entry(volume).or_default();
        match queue
            .pending
            .iter_mut()
            .find(|pending| pending.folder == request.folder)
        {
            Some(pending) => {
                pending.adds |= request.adds;
                pending.always |= request.always;
            }
            None => queue.pending.push_back(request),
        }
        if queue.served {
            return;
        }
        queue.served = true;
        drop(queues);
        let runner = SyncRunner {
            volume,
            handle: self.clone(),
        };
        let thread = thread::Builder::new()
            .name(format!("library-sync-{}", volume.value()))
            .spawn(move || runner.run())
            .expect("spawn library sync thread");
        let mut threads = self.background.threads.lock().expect("sync threads");
        threads.retain(|thread| !thread.is_finished());
        threads.push(thread);
    }
}

/// Serves one volume's background queue on its own thread, one folder at a
/// time, then ends.
struct SyncRunner {
    volume: VolumeId,
    handle: SyncHandle,
}

impl SyncRunner {
    fn run(self) {
        set_utility_priority();
        let background = &self.handle.background;
        let mut library = None;
        loop {
            let request = {
                let mut queues = background.queues.lock().expect("sync queues");
                let queue = queues.entry(self.volume).or_default();
                queue.running = None;
                match queue.pending.pop_front() {
                    Some(request) if !background.stop.load(Ordering::Acquire) => request,
                    _ => {
                        queue.pending.clear();
                        queue.served = false;
                        drop(queues);
                        let idle = IndexEvent::SyncIdle {
                            volume: self.volume,
                        };
                        if self.handle.sender.send(idle).is_ok()
                            && let Some(notify) = &self.handle.config.notify
                        {
                            notify();
                        }
                        return;
                    }
                }
            };
            // The person's scan first: wait before even reading the catalog.
            background.gate.wait_idle(&background.stop);
            if library.is_none() {
                match Library::open(&self.handle.config.catalog_path) {
                    Ok(opened) => library = Some(opened),
                    Err(error) => {
                        eprintln!("library: background sync: {error}");
                        continue;
                    }
                }
            }
            let Some(library) = library.as_mut() else {
                continue;
            };
            let folders = match self.folders(library, &request) {
                Ok(folders) => folders,
                Err(error) => {
                    eprintln!("library: background sync: {error}");
                    continue;
                }
            };
            for (root, relative, folder) in folders {
                if background.stop.load(Ordering::Acquire) {
                    break;
                }
                let covered = !request.always
                    && library
                        .last_scan_covering(self.volume, &relative)
                        .ok()
                        .flatten()
                        .is_some_and(|started| started >= request.queued_ms);
                if covered {
                    continue;
                }
                background
                    .queues
                    .lock()
                    .expect("sync queues")
                    .entry(self.volume)
                    .or_default()
                    .running = Some(folder.clone());
                let context = ScanContext {
                    generation: ScanGeneration(NEXT_GENERATION.fetch_add(1, Ordering::Relaxed)),
                    target: Target::Folder {
                        root,
                        relative,
                        folder,
                        adds: request.adds,
                    },
                    config: IndexConfig {
                        workers: BACKGROUND_WORKERS,
                        ..self.handle.config.clone()
                    },
                    cancel: Arc::clone(&background.stop),
                    queue: Arc::new(WorkQueue::default()),
                    sender: self.handle.sender.clone(),
                    background: Some(self.volume),
                    gate: Arc::clone(&background.gate),
                    problems: Mutex::default(),
                };
                context.run();
            }
        }
    }

    /// The folders `request` covers: the volume's outermost catalogued
    /// folders, or the one folder with the catalogued folder holding it.
    fn folders(
        &self,
        library: &Library,
        request: &SyncRequest,
    ) -> Result<Vec<(LibraryRoot, String, PathBuf)>, CatalogError> {
        let Some(folder) = &request.folder else {
            return Ok(library
                .outermost_roots(self.volume)?
                .into_iter()
                .map(|folder| {
                    let path = folder.root.path.clone();
                    (folder.root, folder.relative, path)
                })
                .collect());
        };
        let relative = match library.folder_at(folder)? {
            Some((volume, relative)) if volume == self.volume => Some(relative),
            _ => library
                .locate(folder)?
                .filter(|(volume, _)| *volume == self.volume)
                .map(|(_, relative)| relative),
        };
        let Some(relative) = relative else {
            return Ok(Vec::new());
        };
        Ok(library
            .root_holding(self.volume, &relative)?
            .map(|holding| (holding.root, relative, folder.clone()))
            .into_iter()
            .collect())
    }
}

/// Lowers the calling thread to utility priority (CPU and I/O) on macOS,
/// so background work yields to what the person is doing.
pub fn set_utility_priority() {
    #[cfg(target_os = "macos")]
    // SAFETY: sets only the calling thread's own QoS class.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
}

/// Lowers the calling thread to background priority (CPU and I/O) on
/// macOS: for long work nobody waits for, which may then take much
/// longer (#518).
pub fn set_background_priority() {
    #[cfg(target_os = "macos")]
    // SAFETY: sets only the calling thread's own QoS class.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_BACKGROUND, 0);
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

/// What a scan walks: a path to resolve and file (the foreground), a
/// folder the catalog already holds (a background synchronisation), or
/// the files an import feeds it.
enum Target {
    Path {
        path: PathBuf,
        mode: PathScan,
    },
    Folder {
        root: LibraryRoot,
        relative: String,
        folder: PathBuf,
        /// Catalogues new files; otherwise a check.
        adds: bool,
    },
    Import {
        import: PhotoImportId,
        /// The folder to file, as given.
        folder: PathBuf,
        feed: Receiver<Vec<PathBuf>>,
        stop_feed: Arc<AtomicBool>,
        /// What an Add import left out, as given.
        choice: Option<ImportChoice>,
        adopt_file_culling: bool,
    },
}

/// What a foreground scan of a path does with the files it finds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PathScan {
    /// Catalogues them; `explicit` lets in what an Add import left out.
    Add { explicit: bool },
    /// Checks the catalogued ones and adds nothing (#399).
    Check,
}

/// Where a scan's files come from.
enum Files<'a> {
    Walk(Discovery),
    Feed {
        feed: &'a Receiver<Vec<PathBuf>>,
        stop: &'a AtomicBool,
        /// The folder as fed, and as resolved: fed paths are rebased onto
        /// the resolved one, so they match what scans record.
        given: &'a Path,
        resolved: &'a Path,
    },
}

/// The next batch of fed files, or why there is none.
enum Fed {
    Files(Vec<SourceFile>),
    /// Nothing yet: record what the workers finished and ask again.
    Waiting,
    Closed,
}

impl Files<'_> {
    fn next_fed(&self) -> Fed {
        let Self::Feed {
            feed,
            stop,
            given,
            resolved,
        } = self
        else {
            return Fed::Closed;
        };
        if stop.load(Ordering::Acquire) {
            return Fed::Closed;
        }
        match feed.recv_timeout(Duration::from_millis(50)) {
            Ok(paths) => Fed::Files(
                paths
                    .into_iter()
                    .filter_map(|path| {
                        let path = match path.strip_prefix(given) {
                            Ok(inside) if given != resolved => resolved.join(inside),
                            _ => path,
                        };
                        let metadata = std::fs::symlink_metadata(&path).ok()?;
                        metadata.is_file().then(|| SourceFile {
                            identity: file_identity(&metadata),
                            path,
                        })
                    })
                    .collect(),
            ),
            Err(RecvTimeoutError::Timeout) => Fed::Waiting,
            Err(RecvTimeoutError::Disconnected) => Fed::Closed,
        }
    }
}

/// `choice` with its paths rebased from the folder as given onto it as
/// resolved.
fn resolved_choice(choice: &ImportChoice, given: &Path, resolved: &Path) -> ImportChoice {
    let rebase = |path: &PathBuf| match path.strip_prefix(given) {
        Ok(inside) if given != resolved => resolved.join(inside),
        _ => path.clone(),
    };
    ImportChoice {
        folder: resolved.to_path_buf(),
        subfolders: choice.subfolders,
        checked: choice.checked.iter().map(rebase).collect(),
        unchecked: choice.unchecked.iter().map(rebase).collect(),
        unlisted: if choice.subfolders {
            Vec::new()
        } else {
            choice.unlisted.iter().map(rebase).collect()
        },
    }
}

/// A folder filed in the catalog: the catalogued folder holding it (made
/// for it when none did) and where it is.
struct Filed {
    root: LibraryRoot,
    relative: String,
    folder: PathBuf,
    /// Why the folder may not be scanned yet (an open volume question).
    undecided: Option<String>,
}

/// Files the resolved folder under its volume: the monitor's answer when
/// there is a monitor, else by path. A folder inside a catalogued folder
/// is filed under it (which is touched, so it comes first in Open Recent);
/// any other becomes a catalogued folder.
fn file_folder(
    config: &IndexConfig,
    library: &mut Library,
    path: &Path,
    reach: Reach,
) -> Result<Filed, CatalogError> {
    let held = |library: &mut Library, undecided: Option<String>, reachable: bool| {
        if let Some((volume, relative)) = library.locate(path)?
            && let Some(holding) = library.root_holding(volume, &relative)?
        {
            let root = library.add_root(volume, &holding.relative)?;
            return Ok(Filed {
                root,
                relative,
                folder: path.to_path_buf(),
                undecided,
            });
        }
        let root = library.open_root_at(path, reachable)?;
        let relative = library
            .catalogued_folders()?
            .into_iter()
            .find(|folder| folder.root.id == root.id)
            .map(|folder| folder.relative)
            .unwrap_or_default();
        Ok(Filed {
            folder: root.path.clone(),
            root,
            relative,
            undecided,
        })
    };
    let reachable = reach == Reach::Reachable;
    let Some(volumes) = &config.volumes else {
        return held(library, None, reachable);
    };
    match volumes.volume_for(path, VOLUME_ANSWER) {
        Some(Ok(Holder::Volume { id, mount })) => {
            let relative = path
                .strip_prefix(&mount)
                .ok()
                .and_then(Path::to_str)
                .unwrap_or_default()
                .to_owned();
            let root = match library.root_holding(id, &relative)? {
                Some(holding) => library.add_root(id, &holding.relative)?,
                None => library.add_root(id, &relative)?,
            };
            Ok(Filed {
                root,
                folder: path.to_path_buf(),
                relative,
                undecided: None,
            })
        }
        Some(Ok(Holder::Undecided(message))) => held(library, Some(message), false),
        Some(Ok(Holder::NotMounted)) => {
            // Not on a mounted disk or share: a `/Volumes/<name>` here is
            // a leftover directory, not the volume.
            held(library, None, reachable && !path.starts_with("/Volumes/"))
        }
        Some(Err(error)) => {
            eprintln!("library: volumes: {error}");
            held(library, None, reachable)
        }
        None => held(library, None, reachable),
    }
}

/// The catalogued folder holding `path` (resolved), and where `path` is in
/// it, from the catalog alone: a check files nothing.
fn held_folder(library: &Library, path: &Path) -> Result<Option<Filed>, CatalogError> {
    let Some((volume, relative)) = library.locate(path)? else {
        return Ok(None);
    };
    Ok(library
        .root_holding(volume, &relative)?
        .map(|holding| Filed {
            root: holding.root,
            relative,
            folder: path.to_path_buf(),
            undecided: None,
        }))
}

pub(crate) struct Job {
    pub(crate) id: PhotoId,
    pub(crate) path: PathBuf,
    pub(crate) identity: FileIdentity,
    pub(crate) previous_thumbnail: Option<String>,
    /// Whether that thumbnail came from Lightroom's previews (a photo
    /// imported while offline, #227 step 5): the photo is new here all
    /// the same.
    pub(crate) previous_lightroom: bool,
    /// The EXIF orientation (1..=8) the catalog has for it, if indexed: an
    /// extractor that reads it differently (a CRW's CIFF rotation, #275)
    /// leaves its offline preview sideways, under the same key.
    pub(crate) previous_orientation: Option<u16>,
    /// Re-reads an indexed photo whose metadata an older extractor wrote. A
    /// failure is deferred rather than recorded, so a volume that goes away
    /// mid-scan leaves the photo indexed with what it had.
    pub(crate) refresh: bool,
}

#[derive(Default)]
struct QueueState {
    jobs: HashMap<PhotoId, Job>,
    order: VecDeque<PhotoId>,
    priority: Vec<PhotoId>,
    closed: bool,
}

#[derive(Default)]
struct WorkQueue {
    state: Mutex<QueueState>,
    ready: Condvar,
}

impl WorkQueue {
    fn push(&self, job: Job) {
        let mut state = self.state.lock().expect("work queue");
        if state.closed {
            return;
        }
        state.order.push_back(job.id.clone());
        state.jobs.insert(job.id.clone(), job);
        drop(state);
        self.ready.notify_one();
    }

    fn prioritize(&self, photos: &[PhotoId]) {
        let mut state = self.state.lock().expect("work queue");
        state.priority = photos.to_vec();
    }

    fn close(&self) {
        let mut state = self.state.lock().expect("work queue");
        state.closed = true;
        state.jobs.clear();
        state.order.clear();
        drop(state);
        self.ready.notify_all();
    }

    /// Blocks until a job is available or the queue is closed.
    fn pop(&self) -> Option<Job> {
        let mut state = self.state.lock().expect("work queue");
        loop {
            if state.closed {
                return None;
            }
            let QueueState {
                jobs,
                order,
                priority,
                ..
            } = &mut *state;
            if let Some(job) = priority.iter().find_map(|id| jobs.remove(id)) {
                return Some(job);
            }
            while let Some(id) = order.pop_front() {
                if let Some(job) = jobs.remove(&id) {
                    return Some(job);
                }
            }
            state = self.ready.wait(state).expect("work queue");
        }
    }
}

pub(crate) enum WorkResult {
    Done {
        indexed: Box<IndexedPhoto>,
        replaced_thumbnail: Option<String>,
        /// The offline preview made at index time (#227, step 3).
        preview: Option<catalog_sqlite::CacheEntry>,
        /// The orientation read differs from the one stored: an offline
        /// preview made from the old one is discarded, to be made again.
        reoriented: bool,
    },
    /// Not recorded, so the photo stays pending and is retried next scan
    /// (for example when the cache directory is not writable).
    Deferred,
}

struct ScanContext {
    generation: ScanGeneration,
    target: Target,
    config: IndexConfig,
    cancel: Arc<AtomicBool>,
    queue: Arc<WorkQueue>,
    sender: Sender<IndexEvent>,
    /// The volume a background synchronisation is for; `None` in the
    /// foreground.
    background: Option<VolumeId>,
    gate: Arc<Gate>,
    /// The folders the walk could not read, for `Finished` (#411).
    problems: Mutex<Vec<FolderProblem>>,
}

impl ScanContext {
    fn emit(&self, event: IndexEvent) {
        let event = match (self.background, event, &self.target) {
            (Some(volume), event, Target::Folder { folder, .. }) => {
                let change = match event {
                    IndexEvent::Updated {
                        photos, progress, ..
                    } => SyncChange::Updated { photos, progress },
                    IndexEvent::Finished {
                        outcome,
                        progress,
                        message,
                        problems,
                        ..
                    } => SyncChange::Finished {
                        outcome,
                        progress,
                        message,
                        problems,
                    },
                    _ => SyncChange::Started,
                };
                IndexEvent::Background {
                    generation: self.generation,
                    volume,
                    folder: folder.clone(),
                    change,
                }
            }
            (_, event, Target::Import { import, folder, .. }) => IndexEvent::Import {
                import: *import,
                folder: folder.clone(),
                change: match event {
                    IndexEvent::Updated {
                        photos, progress, ..
                    } => SyncChange::Updated { photos, progress },
                    IndexEvent::Finished {
                        outcome,
                        progress,
                        message,
                        problems,
                        ..
                    } => SyncChange::Finished {
                        outcome,
                        progress,
                        message,
                        problems,
                    },
                    _ => SyncChange::Started,
                },
            },
            (_, event, _) => event,
        };
        if self.sender.send(event).is_ok()
            && let Some(notify) = &self.config.notify
        {
            notify();
        }
    }

    /// In the background, waits while a foreground scan runs.
    fn yield_to_foreground(&self) {
        if self.background.is_some() {
            self.gate.wait_idle(&self.cancel);
        }
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    /// The outcome written to the catalog: an import saw only the files it
    /// was fed, so it proves nothing missing and covers no folder (it is
    /// recorded as cancelled).
    fn recorded(&self, outcome: ScanOutcome) -> ScanOutcome {
        match self.target {
            Target::Import { .. } => ScanOutcome::Cancelled,
            _ => outcome,
        }
    }

    fn import(&self) -> Option<PhotoImportId> {
        match self.target {
            Target::Import { import, .. } => Some(import),
            _ => None,
        }
    }

    /// Whether the walk catalogues new files: not a check (#399).
    fn adds(&self) -> bool {
        match self.target {
            Target::Path { mode, .. } => mode != PathScan::Check,
            Target::Folder { adds, .. } => adds,
            Target::Import { .. } => true,
        }
    }

    fn run(self) {
        let mut progress = ScanProgress::default();
        let mut scan_id = None;
        let result = Library::open(&self.config.catalog_path)
            .and_then(|mut library| self.scan(&mut library, &mut scan_id, &mut progress));
        let (outcome, message) = match result {
            Ok(finished) => finished,
            Err(error) => {
                if let Some(scan) = scan_id
                    && let Ok(mut library) = Library::open(&self.config.catalog_path)
                {
                    let _ = library.finish_scan(scan, self.recorded(ScanOutcome::Failed));
                }
                (ScanOutcome::Failed, Some(error.to_string()))
            }
        };
        self.queue.close();
        let problems = std::mem::take(&mut *self.problems.lock().expect("scan problems"));
        self.emit(IndexEvent::Finished {
            generation: self.generation,
            outcome,
            progress,
            message,
            problems,
        });
    }

    fn scan(
        &self,
        library: &mut Library,
        scan_id: &mut Option<ScanId>,
        progress: &mut ScanProgress,
    ) -> Result<(ScanOutcome, Option<String>), CatalogError> {
        let (filed, reach) = match &self.target {
            Target::Path {
                path,
                mode: PathScan::Check,
            } => {
                let (path, reach) = resolve(path);
                match held_folder(library, &path)? {
                    Some(filed) => (filed, reach),
                    // Not inside a catalogued folder: nothing of it to
                    // check, and nothing is added.
                    None => {
                        progress.walk_complete = true;
                        return Ok((ScanOutcome::Completed, None));
                    }
                }
            }
            Target::Path {
                path,
                mode: PathScan::Add { explicit },
            } => {
                let (path, reach) = resolve(path);
                let filed = file_folder(&self.config, library, &path, reach)?;
                if *explicit && reach == Reach::Reachable && filed.undecided.is_none() {
                    library.include_left_out(filed.root.volume, &filed.relative)?;
                }
                (filed, reach)
            }
            Target::Import { import, folder, .. } => {
                self.emit(IndexEvent::Import {
                    import: *import,
                    folder: folder.clone(),
                    change: SyncChange::Started,
                });
                let (path, reach) = resolve(folder);
                (file_folder(&self.config, library, &path, reach)?, reach)
            }
            Target::Folder {
                root,
                relative,
                folder,
                ..
            } => {
                self.emit(IndexEvent::Background {
                    generation: self.generation,
                    volume: root.volume,
                    folder: folder.clone(),
                    change: SyncChange::Started,
                });
                let (_, reach) = resolve(folder);
                (
                    Filed {
                        root: root.clone(),
                        relative: relative.clone(),
                        folder: folder.clone(),
                        undecided: None,
                    },
                    reach,
                )
            }
        };
        let Filed {
            root,
            relative,
            folder,
            undecided,
        } = filed;
        if self.background.is_none() && self.import().is_none() {
            self.emit(IndexEvent::Snapshot {
                generation: self.generation,
                photos: library.photos_in_folder(
                    root.volume,
                    &relative,
                    true,
                    &PhotoFilter::default(),
                )?,
                root: root.clone(),
                folder: folder.clone(),
            });
        }
        let scan = library.begin_scan_at(root.id, &relative)?;
        *scan_id = Some(scan);
        let volume = library
            .volume(root.volume)?
            .ok_or(CatalogError::UnknownVolume(root.volume))?;
        let mount = self.mount_of_volume(&volume);
        let stopped = match (undecided, reach) {
            (Some(message), _) => Some((ScanOutcome::VolumeOffline, message)),
            _ if volume.state != VolumeState::Online => {
                Some((ScanOutcome::VolumeOffline, offline_message(&volume)))
            }
            _ if volume.kind != VolumeKind::System && mount.is_none() => Some((
                ScanOutcome::VolumeOffline,
                format!("{} is not connected", volume.display_name()),
            )),
            (None, Reach::Gone) => Some((
                ScanOutcome::FolderMissing,
                format!(
                    "{} is no longer on {}",
                    folder.display(),
                    volume.display_name()
                ),
            )),
            (None, Reach::NoAccess) => Some((
                ScanOutcome::NoAccess,
                format!(
                    "Lysarkiv needs access to {}: {ACCESS_HINT}",
                    folder.display()
                ),
            )),
            (None, Reach::Unresponsive) => {
                if let Some(volumes) = &self.config.volumes {
                    volumes.refresh(RefreshReason::Scan);
                }
                Some((
                    ScanOutcome::VolumeOffline,
                    format!("{} is not responding", volume.display_name()),
                ))
            }
            (None, Reach::Reachable) => None,
        };
        if let Some((outcome, message)) = stopped {
            progress.walk_complete = true;
            let missing = library.finish_scan(scan, self.recorded(outcome))?;
            if !missing.is_empty() {
                self.emit_updated(missing, progress);
            }
            return Ok((outcome, Some(message)));
        }
        // Only once the folder is known reachable: an import that stops
        // here leaves no exclusions behind.
        if let Target::Import {
            folder: given,
            choice: Some(choice),
            ..
        } = &self.target
        {
            library.record_import_choice(scan, &resolved_choice(choice, given, &folder))?;
        }

        let store = self.config.thumbnails();
        let storage = if volume.kind.offline_capable()
            && library.thumbnail_keeping()? == ThumbnailKeeping::Durable
        {
            Storage::Durable
        } else {
            Storage::Cache
        };
        let previews = IndexPreviews::plan(library, &volume)?;
        let (results_sender, results) = mpsc::sync_channel(self.config.workers.max(1) * 4);
        let outcome = thread::scope(|scope| {
            for index in 0..self.config.workers.max(1) {
                let worker = Worker {
                    queue: &self.queue,
                    cancel: &self.cancel,
                    store: &store,
                    storage,
                    previews: previews.as_ref(),
                    results: results_sender.clone(),
                    pause: self.background.map(|_| &*self.gate),
                };
                thread::Builder::new()
                    .name(format!("library-index-{index}"))
                    .spawn_scoped(scope, move || worker.run())
                    .expect("spawn library index worker");
            }
            drop(results_sender);
            let outcome = self.coordinate(library, scan, &folder, &store, &results, progress);
            // Stop the workers, then record whatever they already finished.
            self.queue.close();
            let mut late = Vec::new();
            while let Ok(result) = results.recv() {
                late.push(result);
            }
            let recorded = self.record(library, scan, &store, late, progress);
            outcome.and_then(|outcome| recorded.map(|()| outcome))
        })?;
        let (mut outcome, mut message, unlisted) = outcome;
        // The volume must still be the one the walk started on: a disk
        // swapped or a share remounted mid-walk proves nothing missing.
        if volume.kind != VolumeKind::System && self.mount_of_volume(&volume) != mount {
            if let Some(volumes) = &self.config.volumes {
                volumes.refresh(RefreshReason::Unmounted);
            }
            outcome = ScanOutcome::VolumeOffline;
            message = Some(format!(
                "{} went away during the scan",
                volume.display_name()
            ));
        }
        let missing = library.finish_scan_skipping(scan, self.recorded(outcome), &unlisted)?;
        if !missing.is_empty() {
            self.emit_updated(missing, progress);
        }
        // The volume's photo and missing counts may have changed.
        if let Some(volumes) = &self.config.volumes {
            volumes.refresh(RefreshReason::Scanned);
        }
        Ok((outcome, message))
    }

    /// The mount-table entry at the volume's mount path (no I/O).
    fn mount_of_volume(&self, volume: &Volume) -> Option<Mount> {
        if volume.kind == VolumeKind::System {
            return None;
        }
        let mounts = match &self.config.volumes {
            Some(volumes) => volumes.source().mounts(),
            None => SystemMounts.mounts(),
        };
        mounts
            .ok()?
            .into_iter()
            .find(|mount| mount.path == volume.mount_path)
    }

    fn coordinate(
        &self,
        library: &mut Library,
        scan: ScanId,
        folder: &Path,
        store: &ThumbnailStore,
        results: &Receiver<WorkResult>,
        progress: &mut ScanProgress,
    ) -> Result<(ScanOutcome, Option<String>, Vec<PathBuf>), CatalogError> {
        let support_epoch = library.support_epoch(SUPPORT_VERSION)?;
        let mut files_from = match &self.target {
            Target::Import {
                folder: given,
                feed,
                stop_feed,
                ..
            } => Files::Feed {
                feed,
                stop: stop_feed,
                given,
                resolved: folder,
            },
            _ => Files::Walk(Discovery::new(folder)),
        };
        let mut batch = FIRST_BATCH;
        let mut outstanding = 0_u64;
        while !self.cancelled() {
            self.yield_to_foreground();
            let files = match &mut files_from {
                Files::Walk(discovery) => discovery.next_batch(batch),
                feed @ Files::Feed { .. } => match feed.next_fed() {
                    Fed::Files(files) => files,
                    Fed::Waiting => {
                        let ready: Vec<WorkResult> = results.try_iter().take(MAX_BATCH).collect();
                        outstanding -= ready.len() as u64;
                        self.record(library, scan, store, ready, progress)?;
                        continue;
                    }
                    Fed::Closed => break,
                },
            };
            if files.is_empty() {
                if matches!(files_from, Files::Walk(_)) {
                    break;
                }
                continue;
            }
            batch = (batch * 2).min(MAX_BATCH);
            progress.discovered += files.len() as u64;
            let sample = |file: &SourceFile| match fingerprint_if_current(file) {
                Ok(sample) => sample,
                Err(error) => {
                    eprintln!(
                        "library: checking fingerprint of {}: {error}",
                        file.path.display()
                    );
                    None
                }
            };
            let registered = match &files_from {
                Files::Walk(_) => {
                    let (mut registered, new) = if self.adds() {
                        library.register_scanned(scan, &files, ScanRegistration::All, sample)?
                    } else {
                        let moved = moved_files(&files, library.gone_twins(&files)?);
                        library.register_scanned(
                            scan,
                            &files,
                            ScanRegistration::Known(&moved),
                            sample,
                        )?
                    };
                    // Besides new files a check leaves alone, only what an
                    // Add import left out is not registered.
                    progress.uncatalogued += new;
                    progress.left_out += files.len() as u64 - registered.len() as u64 - new;
                    // A file listed before Move to Trash took it, and
                    // registered after its photo was removed, came back as a
                    // new photo; the file is gone by now, so drop that row.
                    let vanished: Vec<PhotoId> = registered
                        .iter()
                        .filter(|entry| entry.needs_index)
                        .filter(|entry| {
                            std::fs::symlink_metadata(&entry.photo.path)
                                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                        })
                        .map(|entry| entry.photo.id.clone())
                        .collect();
                    if !vanished.is_empty() && library.forget_vanished(scan, &vanished)? > 0 {
                        let ids: HashSet<&PhotoId> = vanished.iter().collect();
                        registered.retain(|entry| {
                            !ids.contains(&entry.photo.id)
                                || library.photo(&entry.photo.id).ok().flatten().is_some()
                        });
                    }
                    registered
                }
                Files::Feed { .. } => {
                    library
                        .register_scanned(scan, &files, ScanRegistration::Chosen, sample)?
                        .0
                }
            };
            if let Some(import) = self.import() {
                let ids: Vec<PhotoId> = registered
                    .iter()
                    .map(|entry| entry.photo.id.clone())
                    .collect();
                library.add_import_photos(import, &ids)?;
            }
            let mut photos = Vec::with_capacity(registered.len());
            for entry in registered {
                if let Target::Import {
                    adopt_file_culling, ..
                } = &self.target
                {
                    library.set_import_file_culling(&entry.photo.id, *adopt_file_culling)?;
                }
                let missing_thumbnail = entry
                    .photo
                    .thumbnail
                    .as_ref()
                    .is_some_and(|thumbnail| !store.contains(thumbnail));
                let refresh = !entry.needs_index
                    && entry.photo.index_state == IndexState::Indexed
                    && entry
                        .extractor_version
                        .is_some_and(|version| needs_refresh(&entry.photo.path, version));
                let retry = entry.photo.index_state == IndexState::Unsupported
                    && entry
                        .indexed_unix_ms
                        .is_none_or(|indexed| indexed < support_epoch);
                if (entry.needs_index || missing_thumbnail || refresh || retry)
                    && let Some(identity) = entry.photo.identity.clone()
                {
                    self.queue.push(Job {
                        id: entry.photo.id.clone(),
                        path: entry.photo.path.clone(),
                        identity,
                        previous_thumbnail: entry
                            .photo
                            .thumbnail
                            .as_ref()
                            .map(|thumbnail| thumbnail.cache_key.clone()),
                        previous_lightroom: entry
                            .photo
                            .thumbnail
                            .as_ref()
                            .is_some_and(|thumbnail| thumbnail.origin == PreviewOrigin::Lightroom),
                        previous_orientation: entry
                            .photo
                            .metadata
                            .as_ref()
                            .map(|metadata| metadata.orientation),
                        refresh,
                    });
                    outstanding += 1;
                    progress.queued += 1;
                }
                let mut photo = entry.photo;
                if !entry.needs_index
                    && !refresh
                    && !retry
                    && photo.index_state == IndexState::Indexed
                {
                    let mut stamps = raw_loader::xmp_sidecar_stamps(&photo.path);
                    stamps.sort_by(|a, b| a.file_name.cmp(&b.file_name));
                    if stamps != library.sidecar_stamps(&photo.id)? {
                        let mut details = library.photo_details(&photo.id)?.unwrap_or_default();
                        details.sidecar_stamps = stamps;
                        details.sidecar = raw_loader::read_xmp_sidecar(&photo.path);
                        library.refresh_sidecar(&photo.id, &details)?;
                        if let Some(updated) = library.photo(&photo.id)? {
                            photo = updated;
                        }
                    }
                }
                photos.push(photo);
            }
            self.emit_updated(photos, progress);
            let ready: Vec<WorkResult> = results.try_iter().take(MAX_BATCH).collect();
            outstanding -= ready.len() as u64;
            self.record(library, scan, store, ready, progress)?;
        }
        progress.walk_complete = !self.cancelled();
        while outstanding > 0 && !self.cancelled() {
            let first = match results.recv_timeout(Duration::from_millis(50)) {
                Ok(result) => result,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            let mut ready = vec![first];
            ready.extend(results.try_iter().take(RESULT_BATCH - 1));
            outstanding -= ready.len() as u64;
            self.record(library, scan, store, ready, progress)?;
        }
        if self.cancelled() {
            return Ok((ScanOutcome::Cancelled, None, Vec::new()));
        }
        let Files::Walk(discovery) = &files_from else {
            return Ok((ScanOutcome::Completed, None, Vec::new()));
        };
        let unreadable = discovery.unreadable();
        *self.problems.lock().expect("scan problems") = unreadable
            .iter()
            .map(|(path, error)| FolderProblem::of(path, error))
            .collect();
        if let Some((_, error)) = unreadable.iter().find(|(path, _)| path == folder) {
            return Ok(match Reach::of_error(error) {
                Reach::NoAccess => (
                    ScanOutcome::NoAccess,
                    Some(format!(
                        "Lysarkiv needs access to {}: {ACCESS_HINT}",
                        folder.display()
                    )),
                    Vec::new(),
                ),
                _ => (
                    ScanOutcome::Failed,
                    Some(format!("could not read {}: {error}", folder.display())),
                    Vec::new(),
                ),
            });
        }
        if unreadable.is_empty() {
            Ok((ScanOutcome::Completed, None, Vec::new()))
        } else {
            // Nothing under a folder that could not be listed becomes
            // missing; the rest of the walk counts.
            let folders: Vec<String> = unreadable
                .iter()
                .map(|(path, error)| format!("{}: {error}", path.display()))
                .collect();
            Ok((
                ScanOutcome::Partial,
                Some(format!("could not read {}", folders.join("; "))),
                unreadable.iter().map(|(path, _)| path.clone()).collect(),
            ))
        }
    }

    fn record(
        &self,
        library: &mut Library,
        scan: ScanId,
        store: &ThumbnailStore,
        results: Vec<WorkResult>,
        progress: &mut ScanProgress,
    ) -> Result<(), CatalogError> {
        let mut indexed = Vec::with_capacity(results.len());
        let mut replaced = Vec::new();
        let mut previews = Vec::new();
        let mut reoriented = Vec::new();
        for result in results {
            if let WorkResult::Done {
                indexed: photo,
                replaced_thumbnail,
                preview,
                reoriented: turned,
            } = result
            {
                if turned {
                    reoriented.push((
                        photo.id.clone(),
                        preview.as_ref().map(|entry| entry.cache_key.clone()),
                    ));
                }
                if let Some(preview) = preview {
                    previews.push((photo.id.clone(), preview));
                }
                progress.indexed += 1;
                if !matches!(photo.outcome, IndexOutcome::Indexed { .. }) {
                    progress.failed += 1;
                }
                replaced.extend(replaced_thumbnail);
                indexed.push(*photo);
            } else {
                progress.indexed += 1;
            }
        }
        if indexed.is_empty() {
            return Ok(());
        }
        discard_reoriented_previews(library, store, &reoriented)?;
        for (photo, preview) in &previews {
            library.record_preview(photo, preview, false)?;
        }
        let photos = library.record_indexed(scan, &indexed)?;
        for key in replaced {
            store.remove(&key);
        }
        self.emit_updated(photos, progress);
        Ok(())
    }

    fn emit_updated(&self, photos: Vec<LibraryPhoto>, progress: &ScanProgress) {
        self.emit(IndexEvent::Updated {
            generation: self.generation,
            photos,
            progress: *progress,
        });
    }
}

struct Worker<'scope> {
    queue: &'scope WorkQueue,
    cancel: &'scope AtomicBool,
    store: &'scope ThumbnailStore,
    /// Where thumbnails go: the durable store for network and external
    /// volumes (#227, step 3).
    storage: Storage,
    /// Which new photos get an offline preview now.
    previews: Option<&'scope IndexPreviews>,
    results: SyncSender<WorkResult>,
    /// In the background: waits on it before each file.
    pause: Option<&'scope Gate>,
}

impl Worker<'_> {
    fn run(self) {
        // Every scan, check and import, foreground ones too, so what the
        // person opens (Develop, the Loupe, an export) reads first from a
        // shared network volume.
        set_utility_priority();
        let decoder = RawDecoder;
        while let Some(job) = self.queue.pop() {
            if let Some(gate) = self.pause {
                gate.wait_idle(self.cancel);
            }
            if self.cancel.load(Ordering::Acquire) {
                break;
            }
            let result = index_file(&decoder, self.store, self.storage, self.previews, job);
            if self.results.send(result).is_err() {
                break;
            }
        }
    }
}

pub(crate) fn index_file(
    decoder: &RawDecoder,
    store: &ThumbnailStore,
    storage: Storage,
    previews: Option<&IndexPreviews>,
    job: Job,
) -> WorkResult {
    let done = |fingerprint, outcome| WorkResult::Done {
        indexed: Box::new(IndexedPhoto {
            id: job.id.clone(),
            identity: job.identity.clone(),
            fingerprint,
            outcome,
        }),
        replaced_thumbnail: None,
        preview: None,
        reoriented: false,
    };
    let fingerprint = match fingerprint(&job.path) {
        Ok(fingerprint) => fingerprint,
        Err(_) if job.refresh => return WorkResult::Deferred,
        Err(error) => {
            return done(
                None,
                IndexOutcome::Failed(format!("reading failed: {error}")),
            );
        }
    };
    let inspection = match decoder.inspect(
        &job.path,
        InspectOptions {
            embedded_preview: true,
        },
    ) {
        Ok(inspection) => inspection,
        Err(error @ RawDecodeError::UnsupportedFormat { .. }) => {
            return done(
                Some(fingerprint),
                IndexOutcome::Unsupported {
                    message: error.to_string(),
                    thumbnail: None,
                },
            );
        }
        // A file the decoder refuses still shows its embedded preview
        // (#282).
        Err(error @ RawDecodeError::UnsupportedCamera { .. }) => {
            let thumbnail = match decoder.unsupported_preview(&job.path) {
                Some((preview, orientation)) => {
                    match store.write_in(storage, &job.id, &fingerprint, preview, orientation) {
                        Ok(entry) => Some(entry),
                        Err(_) => return WorkResult::Deferred,
                    }
                }
                None => None,
            };
            // Without a preview, the thumbnail it had (Lightroom's) stays.
            let replaced_thumbnail = job.previous_thumbnail.clone().filter(|previous| {
                thumbnail
                    .as_ref()
                    .is_some_and(|entry| &entry.cache_key != previous)
            });
            return WorkResult::Done {
                indexed: Box::new(IndexedPhoto {
                    id: job.id,
                    identity: job.identity,
                    fingerprint: Some(fingerprint),
                    outcome: IndexOutcome::Unsupported {
                        message: error.to_string(),
                        thumbnail,
                    },
                }),
                replaced_thumbnail,
                preview: None,
                reoriented: false,
            };
        }
        Err(_) if job.refresh => return WorkResult::Deferred,
        Err(error) => return done(Some(fingerprint), IndexOutcome::Failed(error.to_string())),
    };
    let orientation = inspection.capture.orientation;
    // A new photo the policy pins gets its offline preview from the
    // embedded preview already decoded here: one more encode, no extra read.
    let wants_preview = (job.previous_thumbnail.is_none() || job.previous_lightroom)
        && previews.is_some_and(|previews| previews.wants(&job.path));
    let mut offline_preview = None;
    let thumbnail = match inspection.preview {
        Some(preview) => {
            if wants_preview {
                offline_preview = crate::offline::write_embedded_preview(
                    store,
                    &job.id,
                    &fingerprint,
                    preview.clone(),
                    orientation,
                )
                .ok();
            }
            match store.write_in(storage, &job.id, &fingerprint, preview, orientation) {
                Ok(entry) => Some(entry),
                Err(_) => return WorkResult::Deferred,
            }
        }
        None => None,
    };
    let replaced_thumbnail = job.previous_thumbnail.clone().filter(|previous| {
        thumbnail
            .as_ref()
            .is_none_or(|entry| &entry.cache_key != previous)
    });
    let mut capture = inspection.capture;
    let mut details = std::mem::take(&mut capture.details);
    // Read-only: an existing sidecar is shown, never created or changed.
    details.sidecar_stamps = raw_loader::xmp_sidecar_stamps(&job.path);
    details.sidecar = raw_loader::read_xmp_sidecar(&job.path);
    let metadata = photo_metadata(capture);
    let reoriented = job
        .previous_orientation
        .is_some_and(|previous| previous != metadata.orientation);
    WorkResult::Done {
        indexed: Box::new(IndexedPhoto {
            id: job.id,
            identity: job.identity,
            fingerprint: Some(fingerprint),
            outcome: IndexOutcome::Indexed {
                extractor_version: EXTRACTOR_VERSION,
                metadata: Box::new(metadata),
                details: Some(details),
                thumbnail,
            },
        }),
        replaced_thumbnail,
        preview: offline_preview,
        reoriented,
    }
}

/// Discards the offline previews of photos whose orientation was read
/// differently: a preview's key names the photo, its file version and its
/// settings, not the orientation, so the old one would stay. The offline
/// pass makes a pinned one again. `reoriented` pairs each photo with the
/// key of the preview made for it at index time, which stays.
fn discard_reoriented_previews(
    library: &mut Library,
    store: &ThumbnailStore,
    reoriented: &[(PhotoId, Option<String>)],
) -> Result<(), CatalogError> {
    let mut gone = Vec::new();
    for (photo, made) in reoriented {
        if let Some(old) = library.stored_preview(photo)?
            && made.as_ref() != Some(&old.entry.cache_key)
        {
            gone.push((photo.clone(), old.entry.cache_key));
        }
    }
    if gone.is_empty() {
        return Ok(());
    }
    library.remove_previews(&gone)?;
    for (_, key) in &gone {
        store.remove_preview(key);
    }
    Ok(())
}

/// Maps `raw-loader` capture metadata to the catalog's normalized form.
/// Canonicalizes `path` with a deadline: what it resolved to (or the path
/// as given) and whether it was there.
fn resolve(path: &Path) -> (PathBuf, Reach) {
    let given = path.to_path_buf();
    match with_deadline(PROBE_DEADLINE, move || std::fs::canonicalize(&given)) {
        Some(Ok(canonical)) => (canonical, Reach::Reachable),
        Some(Err(error)) => (path.to_path_buf(), Reach::of_error(&error)),
        None => (path.to_path_buf(), Reach::Unresponsive),
    }
}

/// Why a volume's folders cannot be scanned now.
pub fn offline_message(volume: &Volume) -> String {
    let name = volume.display_name();
    match volume.state {
        VolumeState::Online => format!("{name} is connected"),
        VolumeState::Offline => format!("{name} is not connected"),
        VolumeState::Unresponsive => format!("{name} is not responding"),
        VolumeState::NoAccess => {
            format!("Lysarkiv needs access to {name}: {ACCESS_HINT}")
        }
    }
}

pub fn photo_metadata(capture: CaptureMetadata) -> PhotoMetadata {
    let nonempty = |value: String| Some(value).filter(|value| !value.is_empty());
    PhotoMetadata {
        capture_time: capture.capture_time.as_deref().map(normalize_exif_time),
        capture_utc_offset: capture.capture_utc_offset,
        make: nonempty(capture.make),
        model: nonempty(capture.model),
        lens: capture.lens,
        iso: capture.iso,
        f_number: capture.f_number,
        exposure_time: capture.exposure_time.map(|time| ExposureTime {
            numerator: time.numerator,
            denominator: time.denominator,
        }),
        focal_length_mm: capture.focal_length_mm,
        orientation: capture.orientation.exif_value(),
        width: capture.dimensions.map(|dimensions| dimensions.width()),
        height: capture.dimensions.map(|dimensions| dimensions.height()),
        in_camera_aspect: capture
            .in_camera_aspect
            .map(|aspect| (u32::from(aspect.width()), u32::from(aspect.height()))),
    }
}

/// The files a check registers although they are new (#399): each is a
/// gone photo moved here, with the same head-and-tail fingerprint and,
/// where both are known, the same capture time. A gone photo claims at
/// most one file (the first in path order), so copies of it stay out.
/// Everything else with a matching name and size stays uncatalogued.
fn moved_files(
    files: &[SourceFile],
    mut twins: HashMap<PathBuf, Vec<GoneTwin>>,
) -> HashSet<PathBuf> {
    let decoder = RawDecoder;
    let mut claimed: HashSet<PhotoId> = HashSet::new();
    let mut moved = HashSet::new();
    for file in files {
        let Some(gone) = twins.remove(&file.path) else {
            continue;
        };
        let Ok(ours) = fingerprint(&file.path) else {
            continue;
        };
        let same: Vec<&GoneTwin> = gone
            .iter()
            .filter(|twin| twin.fingerprint == ours && !claimed.contains(&twin.photo))
            // A twin registered earlier (this scan's earlier batch, or a
            // check not yet indexed) with this content already claimed it.
            .filter(|twin| {
                !twin
                    .pending
                    .iter()
                    .any(|path| fingerprint(path).is_ok_and(|theirs| theirs == ours))
            })
            .collect();
        if same.is_empty() {
            continue;
        }
        let time = if same.iter().any(|twin| twin.capture_time.is_some()) {
            decoder
                .inspect(
                    &file.path,
                    InspectOptions {
                        embedded_preview: false,
                    },
                )
                .ok()
                .and_then(|inspection| inspection.capture.capture_time)
                .map(|time| normalize_exif_time(&time))
        } else {
            None
        };
        let time = time.as_deref().and_then(CaptureTime::parse);
        let matched = same.into_iter().find(|twin| {
            match (
                twin.capture_time.as_deref().and_then(CaptureTime::parse),
                time,
            ) {
                (Some(theirs), Some(ours)) => theirs == ours,
                _ => true,
            }
        });
        if let Some(twin) = matched {
            claimed.insert(twin.photo.clone());
            moved.insert(file.path.clone());
        }
    }
    moved
}

/// `YYYY:MM:DD HH:MM:SS` (EXIF) becomes `YYYY-MM-DDTHH:MM:SS`, so text order
/// is time order; anything else is kept trimmed.
pub fn normalize_exif_time(value: &str) -> String {
    let value = value.trim().trim_end_matches('\0');
    let bytes = value.as_bytes();
    let is_exif = bytes.len() >= 19
        && bytes[4] == b':'
        && bytes[7] == b':'
        && bytes[10] == b' '
        && bytes[13] == b':'
        && bytes[16] == b':'
        && value.is_char_boundary(19);
    if !is_exif {
        return value.to_owned();
    }
    format!(
        "{}-{}-{}T{}",
        &value[0..4],
        &value[5..7],
        &value[8..10],
        &value[11..19]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_formats_a_bump_changed_are_read_again() {
        for (format, version) in FORMAT_EXTRACTOR_VERSIONS {
            assert!(*version <= EXTRACTOR_VERSION, "{format}");
            assert!(*version > ALL_FORMATS_EXTRACTOR_VERSION, "{format}");
        }
        // Every bump raises one of them, or it would re-read nothing.
        let highest = FORMAT_EXTRACTOR_VERSIONS
            .iter()
            .map(|(_, version)| *version)
            .fold(ALL_FORMATS_EXTRACTOR_VERSION, u32::max);
        assert_eq!(EXTRACTOR_VERSION, highest);
        let refresh = |name: &str, version| needs_refresh(Path::new(name), version);
        assert!(refresh("/p/a.crw", 4));
        assert!(refresh("/p/A.CRW", 3));
        assert!(!refresh("/p/a.crw", EXTRACTOR_VERSION));
        for name in ["/p/a.cr2", "/p/a.nef", "/p/a.RAF", "/p/noextension"] {
            assert!(refresh(name, 4), "{name}");
            assert!(refresh(name, 3), "{name}");
            assert!(refresh(name, 6), "{name}");
            assert!(!refresh(name, 7), "{name}");
            assert!(refresh(name, 2), "{name}");
        }
    }

    #[test]
    fn exif_times_normalize_to_sortable_text() {
        assert_eq!(
            normalize_exif_time("2019:07:14 18:03:59"),
            "2019-07-14T18:03:59"
        );
        assert_eq!(
            normalize_exif_time(" 2019:07:14 18:03:59\0"),
            "2019-07-14T18:03:59"
        );
        assert_eq!(normalize_exif_time("garbage"), "garbage");
    }

    #[test]
    fn the_queue_serves_priority_jobs_first_and_stops_when_closed() {
        let queue = WorkQueue::default();
        for name in ["a", "b", "c"] {
            queue.push(Job {
                id: PhotoId::from_catalog(name),
                path: PathBuf::from(name),
                identity: FileIdentity {
                    byte_size: 1,
                    modified_ns: 1,
                    change_token: String::new(),
                },
                previous_thumbnail: None,
                previous_lightroom: false,
                previous_orientation: None,
                refresh: false,
            });
        }
        queue.prioritize(&[PhotoId::from_catalog("c"), PhotoId::from_catalog("x")]);
        let popped = |queue: &WorkQueue| queue.pop().map(|job| job.id.as_str().to_owned());
        assert_eq!(popped(&queue).as_deref(), Some("c"));
        assert_eq!(popped(&queue).as_deref(), Some("a"));
        queue.close();
        assert_eq!(popped(&queue), None);
    }
}
