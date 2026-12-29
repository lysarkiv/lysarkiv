//! Background production of level planes and tiles for the Develop view.
//!
//! One open thread decodes the RAW once, keeps only its mosaic
//! ([`MosaicSource`]), publishes the level pyramid, then bins the draft plane
//! (and the fit plane, if different). A small pool of tile workers develops
//! regional 1:2 and 1:1 tiles on demand, in the priority order of the latest
//! request. No whole-frame RGB image is ever developed.
//!
//! Workers pack tiles to RGBA16F, keep them in a byte-bounded CPU cache and
//! upload them as GPU planes, so the UI thread only composes.
//!
//! The open thread reads at the utility QoS class, below Develop and the
//! Library's on-screen thumbnails, so a prefetched neighbour never holds up
//! what is shown. While its photo is on screen
//! ([`DevelopService::set_on_screen`]) a QoS override raises the read to
//! user-initiated, above everything else that reads originals, also when a
//! prefetch already under way becomes the shown photo. On a network share
//! this decides whose reads go first.
//!
//! Every plane and tile is keyed by the white balance it is developed under
//! ([`DevelopKey`], #59); the open thread bins the first planes under the
//! white balance the view opened with, and later ones are requested like
//! tiles.

use std::collections::{HashSet, VecDeque};
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use develop_pyramid::{
    BinnedLevelSpec, ByteLru, DevelopKey, LevelRect, LruStats, Orientation, Pyramid, SourceId,
    SourceKey, TileId, WhiteBalanceKey,
};
use image_domain::{ClarityBase, ClarityLevel, EditParameters, ProcessVersion, WhiteBalance};
use raw_loader::{
    CameraMetadata, CameraPatch, CameraWhiteBalance, CfaLayout, ChromaticCorrection, DevelopError,
    DevelopOptions, HighlightMode, MosaicSource, PixelRect, RawDecodeError, RawDecoder,
    XTransDemosaic,
};
use viewport_renderer::{ClarityTexture, RenderError, TilePlane, TiledCompositor};

use super::produce::{PackedPlane, ProduceError, produce};

pub const DEVELOP_OPEN_THREAD_NAME: &str = "develop-open";
pub const DEVELOP_TILE_THREAD_NAME: &str = "develop-tile";

/// Budgets and pool size of a [`DevelopService`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DevelopConfig {
    /// The finest binned plane with at most this many pixels serves Fit.
    pub fit_plane_max_pixels: u64,
    /// Bytes of packed RGBA16F tiles kept on the CPU.
    pub cpu_cache_bytes: u64,
    /// Tile worker threads. Each holds one developed region at a time
    /// (about 45 MB for a 1:2 tile), so the pool bounds transient memory.
    pub tile_workers: usize,
}

impl Default for DevelopConfig {
    fn default() -> Self {
        let cores = thread::available_parallelism().map_or(4, |count| count.get());
        Self {
            fit_plane_max_pixels: 4_200_000,
            cpu_cache_bytes: 96 * 1024 * 1024,
            tile_workers: (cores / 2).clamp(2, 4),
        }
    }
}

/// What a photo's source is opened for: its process and, from process 12,
/// whether its mosaic is corrected for lateral chromatic aberration (#167),
/// which Develop ▸ Lens ▸ Profile corrections turns off. Edits that need
/// another variant need the photo opened again.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SourceVariant {
    pub process: ProcessVersion,
    pub chromatic: ChromaticCorrection,
}

impl SourceVariant {
    /// The variant `edits` develop with.
    pub fn of(edits: &EditParameters) -> Self {
        Self::new(edits.process, edits.geometry.profile_corrections)
    }

    pub fn new(process: ProcessVersion, profile_corrections: bool) -> Self {
        Self {
            process,
            chromatic: DevelopOptions::for_photo(process, profile_corrections).chromatic,
        }
    }

    /// The development options of the variant.
    pub fn options(self) -> DevelopOptions {
        DevelopOptions {
            chromatic: self.chromatic,
            ..DevelopOptions::for_process(self.process)
        }
    }

    /// Whether a source opened as `self` develops `edits`: under their
    /// process and, unless the file is known to have no usable chromatic
    /// aberration profile (`has_chromatic_profile`, `None` while it opens),
    /// with their chromatic aberration correction.
    pub fn serves(self, edits: &EditParameters, has_chromatic_profile: Option<bool>) -> bool {
        let wanted = Self::of(edits);
        wanted == self || (wanted.process == self.process && has_chromatic_profile == Some(false))
    }
}

/// What the open thread learned about the image.
#[derive(Clone, Debug)]
pub struct OpenedImage {
    pub source: SourceId,
    pub metadata: CameraMetadata,
    pub layout: CfaLayout,
    pub orientation: Orientation,
    pub pyramid: Pyramid,
    pub mosaic_bytes: usize,
    /// The process the source was opened for and the highlight handling,
    /// X-Trans demosaic and vignetting correction it implies; every plane
    /// and tile of this source uses them.
    pub process: ProcessVersion,
    pub highlights: HighlightMode,
    pub xtrans_demosaic: XTransDemosaic,
    /// Whether the source applies the file's embedded vignetting profile
    /// (process 5 and later, when the file has a usable one).
    pub vignetting_corrected: bool,
    /// Whether the source's mosaic is corrected for lateral chromatic
    /// aberration (#167): process 12 and later with Profile corrections on,
    /// when the file has a usable profile.
    pub chromatic_corrected: bool,
    /// Whether the file has a usable lateral chromatic aberration profile,
    /// whatever the process and setting.
    pub has_chromatic_profile: bool,
    /// Whether the source applies the DNG's ProfileGainTableMap (#284):
    /// process 14 and later, LinearRaw DNGs that record one.
    pub gain_map_applied: bool,
    /// The file's embedded lens distortion profile, under a process that
    /// corrects it (7 and later, #92); framing applies it while the
    /// geometry's profile corrections are on.
    pub lens: Option<image_domain::LensDistortion>,
    /// Whether the file has a usable embedded distortion profile, whatever
    /// the process: what the Lens panel's checkbox offers once the photo is
    /// on process 7.
    pub has_lens_profile: bool,
    /// The baseline exposure the source applies for the camera's dynamic
    /// range setting (process 8 and later, files recording DR 200 % or
    /// 400 %; #174). The setting itself is in `metadata.dynamic_range`.
    pub baseline: Option<raw_loader::BaselineExposure>,
    /// The in-camera aspect crop in stored pixels, the default crop of a
    /// photo without one of its own (#61).
    pub default_crop: Option<LevelRect>,
    /// The camera's white balance model: as-shot multipliers and the
    /// temperature and tint mapping (#59).
    pub white_balance: CameraWhiteBalance,
    /// From [`DevelopService::start`] to the decoded mosaic.
    pub decoded_after: Duration,
}

/// One plane or tile, uploaded and ready to compose.
#[derive(Debug)]
pub struct ReadyTile {
    pub key: DevelopKey,
    pub plane: TilePlane,
    /// With the draft plane: the photo's Clarity base under the key's white
    /// balance (#128), uploaded.
    pub clarity: Option<Arc<ReadyClarity>>,
    /// Develop (or bin) and pack time; zero for CPU cache hits.
    pub produced_in: Duration,
    pub from_cpu_cache: bool,
    /// From [`DevelopService::start`] to the upload.
    pub ready_after: Duration,
}

/// A photo's Clarity base (#128) and its upload, and the level it is built
/// from (#172).
#[derive(Debug)]
pub struct ReadyClarity {
    pub level: Arc<ClarityLevel>,
    pub base: Arc<ClarityBase>,
    pub texture: ClarityTexture,
}

#[derive(Debug)]
pub enum DevelopEvent {
    Opened(Box<OpenedImage>),
    TileReady(ReadyTile),
    Failed(DevelopServiceError),
}

/// Counters of the background side.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ServiceStats {
    /// Source-stage runs (planes binned plus tiles developed).
    pub source_runs: u64,
    pub binned_planes: u64,
    pub developed_tiles: u64,
    pub cpu_cache_hits: u64,
    pub uploads: u64,
    /// Tiles finished after they stopped being wanted (kept on the CPU only).
    pub unwanted_on_completion: u64,
    pub queued: usize,
    pub in_flight: usize,
    pub request_generation: u64,
    pub cpu_cache: LruStats,
    pub decode: Option<Duration>,
    pub draft_ready: Option<Duration>,
    pub fit_ready: Option<Duration>,
    pub last_tile_produce: Option<Duration>,
}

#[derive(Debug)]
pub enum DevelopServiceError {
    Decode(RawDecodeError),
    Develop(DevelopError),
    Render(RenderError),
    NoUsableLevels,
    UnknownTile(SourceKey),
    Spawn(std::io::Error),
    Poisoned,
    Disconnected,
}

impl DevelopServiceError {
    /// A few words on why the photo cannot be shown, for a banner; the
    /// decode error's own reason when decoding failed.
    pub fn reason(&self) -> &'static str {
        match self {
            Self::Decode(error) => error.reason(),
            Self::Develop(_) => "develop failed",
            Self::Render(_) => "GPU upload failed",
            Self::NoUsableLevels => "too large for this GPU",
            Self::UnknownTile(_) | Self::Spawn(_) | Self::Poisoned | Self::Disconnected => {
                "internal error"
            }
        }
    }
}

impl fmt::Display for DevelopServiceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decode(error) => write!(formatter, "RAW decode failed: {error}"),
            Self::Develop(error) => write!(formatter, "RAW develop failed: {error}"),
            Self::Render(error) => write!(formatter, "GPU upload failed: {error}"),
            Self::NoUsableLevels => {
                formatter.write_str("no binned draft level fits this device's textures")
            }
            Self::UnknownTile(key) => write!(formatter, "unknown tile {:?}", key.tile),
            Self::Spawn(error) => write!(formatter, "could not start a develop thread: {error}"),
            Self::Poisoned => formatter.write_str("develop service state was poisoned"),
            Self::Disconnected => formatter.write_str("develop service stopped"),
        }
    }
}

impl std::error::Error for DevelopServiceError {}

impl From<ProduceError> for DevelopServiceError {
    fn from(error: ProduceError) -> Self {
        match error {
            ProduceError::Develop(error) => Self::Develop(error),
            ProduceError::UnknownTile(key) => Self::UnknownTile(key),
        }
    }
}

struct State {
    source: Option<Arc<MosaicSource>>,
    pyramid: Option<Pyramid>,
    queue: VecDeque<DevelopKey>,
    wanted: HashSet<DevelopKey>,
    in_flight: HashSet<DevelopKey>,
    cpu: ByteLru<DevelopKey, Arc<PackedPlane>>,
    stats: ServiceStats,
    shutdown: bool,
}

struct Shared {
    state: Mutex<State>,
    ready: Condvar,
    compositor: Arc<TiledCompositor>,
    events: Mutex<Sender<DevelopEvent>>,
    started: Instant,
    source_id: SourceId,
    /// Set when the open thread has returned, whether it decoded and
    /// binned its planes, failed, or stopped early. Until then it holds
    /// (or is building) a whole decoded mosaic that cannot be cancelled.
    open_finished: AtomicBool,
}

/// Marks the open thread finished however it returns, including a panic.
struct OpenFinished<'a>(&'a Shared);

impl Drop for OpenFinished<'_> {
    fn drop(&mut self) {
        self.0.open_finished.store(true, Ordering::Release);
    }
}

impl Shared {
    fn lock(&self) -> Result<MutexGuard<'_, State>, DevelopServiceError> {
        self.state.lock().map_err(|_| DevelopServiceError::Poisoned)
    }

    fn send(&self, event: DevelopEvent) -> bool {
        self.events
            .lock()
            .map(|sender| sender.send(event).is_ok())
            .unwrap_or(false)
    }

    fn fail(&self, error: DevelopServiceError) {
        if let Ok(mut state) = self.lock() {
            if state.shutdown {
                return;
            }
            state.shutdown = true;
        }
        self.ready.notify_all();
        self.send(DevelopEvent::Failed(error));
    }

    fn is_shutdown(&self) -> bool {
        self.lock().map_or(true, |state| state.shutdown)
    }

    fn upload(
        &self,
        packed: &PackedPlane,
    ) -> Result<(TilePlane, Option<Arc<ReadyClarity>>), DevelopServiceError> {
        let plane = self
            .compositor
            .upload_plane(packed.width, packed.height, &packed.rgba16f)
            .map_err(DevelopServiceError::Render)?;
        let clarity = packed.clarity.as_ref().map(|clarity| {
            Arc::new(ReadyClarity {
                level: Arc::clone(&clarity.level),
                base: Arc::clone(&clarity.base),
                texture: self.compositor.upload_clarity_base(&clarity.base),
            })
        });
        if let Ok(mut state) = self.lock() {
            state.stats.uploads += 1;
        }
        Ok((plane, clarity))
    }
}

/// Opens one RAW and serves its planes and tiles.
pub struct DevelopService {
    shared: Arc<Shared>,
    events: Receiver<DevelopEvent>,
    /// The open thread first, then the tile workers.
    threads: Vec<JoinHandle<()>>,
    on_screen: bool,
    boost: Option<ReadBoost>,
}

impl DevelopService {
    /// Starts decoding `path` for `process`: the photo's stored process
    /// chooses the highlight handling of every plane and tile, so a
    /// process-1 photo keeps its process-1 look. The first binned planes are
    /// developed under `white_balance`. Profile corrections are taken as on;
    /// see [`Self::start_variant`].
    pub fn start(
        path: PathBuf,
        source_id: SourceId,
        process: ProcessVersion,
        white_balance: WhiteBalance,
        compositor: Arc<TiledCompositor>,
        config: DevelopConfig,
    ) -> Result<Self, DevelopServiceError> {
        Self::start_variant(
            path,
            source_id,
            SourceVariant::new(process, true),
            white_balance,
            compositor,
            config,
            None,
        )
    }

    /// As [`Self::start`], for a photo's [`SourceVariant`]. With `decoded`,
    /// the RAW another service already decoded for this file and variant,
    /// the file is not read again: only the planes are binned (#526).
    pub fn start_variant(
        path: PathBuf,
        source_id: SourceId,
        variant: SourceVariant,
        white_balance: WhiteBalance,
        compositor: Arc<TiledCompositor>,
        config: DevelopConfig,
        decoded: Option<Arc<MosaicSource>>,
    ) -> Result<Self, DevelopServiceError> {
        let (sender, events) = mpsc::channel();
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                source: None,
                pyramid: None,
                queue: VecDeque::new(),
                wanted: HashSet::new(),
                in_flight: HashSet::new(),
                cpu: ByteLru::new(config.cpu_cache_bytes),
                stats: ServiceStats::default(),
                shutdown: false,
            }),
            ready: Condvar::new(),
            compositor,
            events: Mutex::new(sender),
            started: Instant::now(),
            source_id,
            open_finished: AtomicBool::new(false),
        });
        let mut service = Self {
            shared: Arc::clone(&shared),
            events,
            threads: Vec::new(),
            on_screen: false,
            boost: None,
        };
        let open = Arc::clone(&shared);
        service.threads.push(
            thread::Builder::new()
                .name(DEVELOP_OPEN_THREAD_NAME.into())
                .spawn(move || open_image(&open, path, variant, white_balance, config, decoded))
                .map_err(DevelopServiceError::Spawn)?,
        );
        for index in 0..config.tile_workers.max(1) {
            let worker = Arc::clone(&shared);
            service.threads.push(
                thread::Builder::new()
                    .name(format!("{DEVELOP_TILE_THREAD_NAME}-{index}"))
                    .spawn(move || tile_worker(&worker))
                    .map_err(DevelopServiceError::Spawn)?,
            );
        }
        Ok(service)
    }

    pub fn source_id(&self) -> SourceId {
        self.shared.source_id
    }

    /// Replaces the wanted planes and tiles, most important first. Tiles
    /// already being developed continue; everything else not listed is
    /// dropped from the queue. Returns the request generation.
    pub fn request(&self, tiles: &[DevelopKey]) -> Result<u64, DevelopServiceError> {
        let mut state = self.shared.lock()?;
        if state.shutdown {
            return Err(DevelopServiceError::Disconnected);
        }
        state.wanted = tiles.iter().copied().collect();
        let queue: VecDeque<DevelopKey> = tiles
            .iter()
            .filter(|key| !state.in_flight.contains(key))
            .copied()
            .collect();
        state.queue = queue;
        state.stats.request_generation += 1;
        let generation = state.stats.request_generation;
        drop(state);
        self.shared.ready.notify_all();
        Ok(generation)
    }

    pub fn try_next_event(&self) -> Result<Option<DevelopEvent>, DevelopServiceError> {
        match self.events.try_recv() {
            Ok(event) => Ok(Some(event)),
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err(DevelopServiceError::Disconnected),
        }
    }

    /// Waits up to `timeout` for the next event (tests and benchmarks).
    pub fn wait_event(
        &self,
        timeout: Duration,
    ) -> Result<Option<DevelopEvent>, DevelopServiceError> {
        match self.events.recv_timeout(timeout) {
            Ok(event) => Ok(Some(event)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(DevelopServiceError::Disconnected),
        }
    }

    pub fn stats(&self) -> ServiceStats {
        self.shared.lock().map_or_else(
            |_| ServiceStats::default(),
            |state| {
                let mut stats = state.stats;
                stats.queued = state.queue.len();
                stats.in_flight = state.in_flight.len();
                stats.cpu_cache = state.cpu.stats();
                stats
            },
        )
    }

    /// Tiles requested and not yet delivered.
    pub fn pending(&self) -> usize {
        self.shared.lock().map_or(0, |state| {
            state.queue.len()
                + state
                    .in_flight
                    .iter()
                    .filter(|key| state.wanted.contains(key))
                    .count()
        })
    }

    /// The retained mosaic, once decoded: also what the Library renders the
    /// open photo's developed thumbnail from, with no second decode (#108).
    pub fn mosaic(&self) -> Option<Arc<MosaicSource>> {
        self.shared.lock().ok()?.source.clone()
    }

    /// The eyedropper sample under `region` (developed-frame pixels), on
    /// the calling thread; `None` before the image is decoded or when no
    /// pixel qualifies (see [`MosaicSource::sample_patch`]).
    pub fn sample_patch(&self, region: PixelRect) -> Result<Option<CameraPatch>, DevelopError> {
        match self.mosaic() {
            Some(source) => source.sample_patch(region),
            None => Ok(None),
        }
    }

    /// The Auto white balance estimate, on the calling thread (see
    /// [`MosaicSource::auto_white_balance_rgb`]).
    pub fn auto_white_balance_rgb(&self) -> Result<Option<[f32; 3]>, DevelopError> {
        match self.mosaic() {
            Some(source) => source.auto_white_balance_rgb(),
            None => Ok(None),
        }
    }

    /// Whether the open thread has returned: the decode and the binned
    /// planes are done (or failed, or were abandoned). A RAW decode cannot
    /// be interrupted, so until then this service holds one decode's worth
    /// of CPU and memory however it is used.
    pub fn open_finished(&self) -> bool {
        self.shared.open_finished.load(Ordering::Acquire)
    }

    /// Drops every wanted tile and the CPU tile cache, keeping the decoded
    /// source: a photo stepped away from keeps only what it needs to come
    /// back quickly.
    pub fn park(&self) {
        if let Ok(mut state) = self.shared.lock() {
            state.queue.clear();
            state.wanted.clear();
            state.cpu.clear();
        }
    }

    /// Whether this photo is on screen: its file read then goes ahead of
    /// every other read of originals (a QoS override of the open thread to
    /// user-initiated); off, it reads at utility like a prefetch.
    pub fn set_on_screen(&mut self, on_screen: bool) {
        self.on_screen = on_screen;
        if !on_screen {
            self.boost = None;
        } else if self.boost.is_none() && !self.open_finished() {
            self.boost = self.threads.first().and_then(ReadBoost::start);
        }
    }

    pub fn on_screen(&self) -> bool {
        self.on_screen
    }

    pub fn request_shutdown(&self) {
        if let Ok(mut state) = self.shared.lock() {
            state.shutdown = true;
            state.queue.clear();
        }
        self.shared.ready.notify_all();
    }

    /// Stops the threads and waits for them. The open thread finishes its
    /// current decode or bin first.
    pub fn shutdown(mut self) {
        self.join();
    }

    /// Stops the threads and hands them over without waiting (#234): a
    /// decode in progress cannot be interrupted, and these threads write
    /// nothing, so the caller may wait for them or leave them running.
    pub fn stop_threads(mut self) -> Vec<JoinHandle<()>> {
        self.request_shutdown();
        self.boost = None;
        std::mem::take(&mut self.threads)
    }

    fn join(&mut self) {
        self.request_shutdown();
        self.boost = None;
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

impl Drop for DevelopService {
    fn drop(&mut self) {
        self.request_shutdown();
        // Ended while the threads are still held, so the thread it names
        // is still valid.
        self.boost = None;
        // Detach: a decode in progress cannot be interrupted, and dropping
        // must not block the UI thread. Threads exit at their next check.
        self.threads.clear();
    }
}

/// A QoS override raising the open thread to user-initiated, ended when
/// dropped.
struct ReadBoost(#[cfg(target_os = "macos")] *mut libc::c_void);

// SAFETY: the override object is only passed to
// pthread_override_qos_class_end_np, which any thread may call.
unsafe impl Send for ReadBoost {}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    // <pthread/qos.h>; not in the libc crate.
    fn pthread_override_qos_class_start_np(
        thread: libc::pthread_t,
        class: libc::qos_class_t,
        relative_priority: libc::c_int,
    ) -> *mut libc::c_void;
    fn pthread_override_qos_class_end_np(boost: *mut libc::c_void) -> libc::c_int;
}

impl ReadBoost {
    #[cfg(target_os = "macos")]
    fn start(thread: &JoinHandle<()>) -> Option<Self> {
        use std::os::unix::thread::JoinHandleExt;
        // SAFETY: the handle is held, so its thread is valid even if it
        // has returned; the override is ended exactly once, in drop.
        let boost = unsafe {
            pthread_override_qos_class_start_np(
                thread.as_pthread_t(),
                libc::qos_class_t::QOS_CLASS_USER_INITIATED,
                0,
            )
        };
        (!boost.is_null()).then_some(Self(boost))
    }

    #[cfg(not(target_os = "macos"))]
    fn start(_thread: &JoinHandle<()>) -> Option<Self> {
        None
    }
}

impl Drop for ReadBoost {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        // SAFETY: an override from pthread_override_qos_class_start_np,
        // ended once.
        unsafe {
            pthread_override_qos_class_end_np(self.0);
        }
    }
}

/// Runs the open thread at the utility QoS class (see the module docs).
fn read_below_the_screen() {
    #[cfg(target_os = "macos")]
    // SAFETY: changes only the calling thread's own QoS class.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
}

fn open_image(
    shared: &Shared,
    path: PathBuf,
    variant: SourceVariant,
    white_balance: WhiteBalance,
    config: DevelopConfig,
    decoded: Option<Arc<MosaicSource>>,
) {
    read_below_the_screen();
    let _finished = OpenFinished(shared);
    if let Err(error) = try_open_image(shared, path, variant, white_balance, config, decoded) {
        shared.fail(error);
    }
}

fn try_open_image(
    shared: &Shared,
    path: PathBuf,
    variant: SourceVariant,
    white_balance: WhiteBalance,
    config: DevelopConfig,
    decoded: Option<Arc<MosaicSource>>,
) -> Result<(), DevelopServiceError> {
    let process = variant.process;
    let source = match decoded {
        Some(source) => source,
        None => {
            let camera = RawDecoder
                .decode_as(&path, variant.options().jpeg_xl, None)
                .map_err(DevelopServiceError::Decode)?;
            Arc::new(
                MosaicSource::with_options(camera, variant.options())
                    .map_err(DevelopServiceError::Develop)?,
            )
        }
    };
    let decoded_after = shared.started.elapsed();
    let mut binned = Vec::new();
    for &factor in source.layout().bin_factors() {
        let grid = source
            .bin_grid(factor)
            .map_err(DevelopServiceError::Develop)?;
        let dimensions = grid.dimensions();
        binned.push(BinnedLevelSpec {
            factor,
            origin: grid.origin(),
            width: dimensions.width(),
            height: dimensions.height(),
        });
    }
    let developed = source.developed_dimensions();
    let pyramid = Pyramid::new(
        (developed.width(), developed.height()),
        &binned,
        config.fit_plane_max_pixels,
        shared.compositor.maximum_texture_dimension_2d(),
    )
    .ok_or(DevelopServiceError::NoUsableLevels)?;
    let opened = OpenedImage {
        source: shared.source_id,
        metadata: source.metadata().clone(),
        layout: source.layout(),
        orientation: Orientation::from_exif(source.metadata().orientation.exif_value()),
        pyramid: pyramid.clone(),
        mosaic_bytes: source.mosaic_bytes(),
        process,
        highlights: source.highlight_mode(),
        xtrans_demosaic: source.xtrans_demosaic(),
        vignetting_corrected: source.corrects_vignetting(),
        chromatic_corrected: source.corrects_chromatic_aberration(),
        has_chromatic_profile: source.has_chromatic_profile(),
        gain_map_applied: source.applies_gain_table_map(),
        lens: source.lens_distortion(),
        has_lens_profile: raw_loader::DistortionCorrection::Embedded
            .model(
                &source.metadata().embedded_lens,
                source.developed_dimensions(),
            )
            .is_some(),
        baseline: source.baseline_exposure(),
        default_crop: source
            .in_camera_aspect_crop()
            .map(|rect| LevelRect::new(rect.x, rect.y, rect.x + rect.width, rect.y + rect.height)),
        white_balance: source.camera_white_balance(),
        decoded_after,
    };
    {
        let mut state = shared.lock()?;
        if state.shutdown {
            return Ok(());
        }
        state.source = Some(Arc::clone(&source));
        state.pyramid = Some(pyramid.clone());
        state.stats.decode = Some(decoded_after);
    }
    shared.ready.notify_all();
    if !shared.send(DevelopEvent::Opened(Box::new(opened))) {
        return Ok(());
    }
    let mut planes = vec![pyramid.draft().key];
    if pyramid.has_separate_fit() {
        planes.push(pyramid.fit().key);
    }
    for (index, level) in planes.into_iter().enumerate() {
        if shared.is_shutdown() {
            return Ok(());
        }
        let key = DevelopKey {
            source: SourceKey::new(
                shared.source_id,
                TileId {
                    level,
                    col: 0,
                    row: 0,
                },
                0,
            ),
            white_balance: WhiteBalanceKey::of(white_balance),
        };
        let started = Instant::now();
        let packed = produce(&source, &pyramid, key)?;
        let produced_in = started.elapsed();
        let (plane, clarity) = shared.upload(&packed)?;
        let ready_after = shared.started.elapsed();
        {
            let mut state = shared.lock()?;
            state.stats.source_runs += 1;
            state.stats.binned_planes += 1;
            if index == 0 {
                state.stats.draft_ready = Some(ready_after);
            } else {
                state.stats.fit_ready = Some(ready_after);
            }
        }
        if !shared.send(DevelopEvent::TileReady(ReadyTile {
            key,
            plane,
            clarity,
            produced_in,
            from_cpu_cache: false,
            ready_after,
        })) {
            return Ok(());
        }
    }
    Ok(())
}

fn tile_worker(shared: &Shared) {
    loop {
        let (key, source, pyramid, cached) = {
            let Ok(mut state) = shared.lock() else {
                return;
            };
            let key = loop {
                if state.shutdown {
                    return;
                }
                if state.source.is_some()
                    && let Some(key) = state.queue.pop_front()
                {
                    if state.in_flight.contains(&key) || !state.wanted.contains(&key) {
                        continue;
                    }
                    break key;
                }
                state = match shared.ready.wait(state) {
                    Ok(state) => state,
                    Err(_) => return,
                };
            };
            let (Some(source), Some(pyramid)) = (state.source.clone(), state.pyramid.clone())
            else {
                continue;
            };
            state.in_flight.insert(key);
            let cached = state.cpu.get(&key).cloned();
            if cached.is_some() {
                state.stats.cpu_cache_hits += 1;
            }
            (key, source, pyramid, cached)
        };
        let result = deliver(shared, key, &source, &pyramid, cached);
        if let Ok(mut state) = shared.lock() {
            state.in_flight.remove(&key);
            // Re-wanted after `deliver` found it unwanted: `request` skipped
            // it as in flight, so queue it again or nothing ever will.
            if matches!(result, Ok(false))
                && state.wanted.contains(&key)
                && !state.shutdown
                && !state.queue.contains(&key)
            {
                state.queue.push_front(key);
                shared.ready.notify_one();
            }
        }
        if let Err(error) = result {
            shared.fail(error);
            return;
        }
    }
}

fn deliver(
    shared: &Shared,
    key: DevelopKey,
    source: &MosaicSource,
    pyramid: &Pyramid,
    cached: Option<Arc<PackedPlane>>,
) -> Result<bool, DevelopServiceError> {
    let from_cpu_cache = cached.is_some();
    let started = Instant::now();
    let packed = match cached {
        Some(packed) => packed,
        None => {
            let packed = Arc::new(produce(source, pyramid, key)?);
            let mut state = shared.lock()?;
            state.stats.source_runs += 1;
            if matches!(key.source.tile.level, develop_pyramid::LevelKey::Binned(_)) {
                state.stats.binned_planes += 1;
            } else {
                state.stats.developed_tiles += 1;
            }
            state.stats.last_tile_produce = Some(started.elapsed());
            let bytes = packed.bytes();
            let _ = state.cpu.insert(key, Arc::clone(&packed), bytes, |_| false);
            packed
        }
    };
    let produced_in = if from_cpu_cache {
        Duration::ZERO
    } else {
        started.elapsed()
    };
    {
        let mut state = shared.lock()?;
        if !state.wanted.contains(&key) || state.shutdown {
            state.stats.unwanted_on_completion += 1;
            return Ok(false);
        }
    }
    let (plane, clarity) = shared.upload(&packed)?;
    shared.send(DevelopEvent::TileReady(ReadyTile {
        key,
        plane,
        clarity,
        produced_in,
        from_cpu_cache,
        ready_after: shared.started.elapsed(),
    }));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_has_a_short_reason() {
        let decode = DevelopServiceError::Decode(RawDecodeError::UnsupportedFormat {
            extension: "jpg".to_owned(),
        });
        assert_eq!(decode.reason(), "unsupported format");
        assert_eq!(
            DevelopServiceError::NoUsableLevels.reason(),
            "too large for this GPU"
        );
        assert_eq!(DevelopServiceError::Disconnected.reason(), "internal error");
    }

    #[test]
    fn profile_corrections_choose_the_source_only_from_process_twelve() {
        let edits = |process, profile_corrections| {
            let mut edits =
                EditParameters::with_process(process, image_domain::ExposureEv::new(0.0).unwrap());
            edits.geometry.profile_corrections = profile_corrections;
            edits
        };
        for process in ProcessVersion::ALL {
            let on = SourceVariant::of(&edits(process, true));
            let off = SourceVariant::of(&edits(process, false));
            assert_eq!(on.options(), DevelopOptions::for_process(process));
            assert_eq!(on == off, process < ProcessVersion::V12, "{process}");
            // A source opened either way develops the other only when the
            // file is known to have no chromatic aberration profile.
            assert!(on.serves(&edits(process, true), None));
            for known in [None, Some(true)] {
                assert_eq!(
                    on.serves(&edits(process, false), known),
                    on == off,
                    "{process} {known:?}"
                );
            }
            assert!(on.serves(&edits(process, false), Some(false)));
            assert!(off.serves(&edits(process, true), Some(false)));
        }
        let twelve = SourceVariant::of(&edits(ProcessVersion::V12, true));
        assert!(!twelve.serves(&edits(ProcessVersion::V11, true), Some(false)));
    }
}
