//! The UI-thread side of the Develop view: view state, level choice, the GPU
//! stage cache and composition.
//!
//! [`DevelopView`] owns no Slint types. The desktop app feeds it viewport
//! sizes, pointer-derived view changes and edits, calls [`DevelopView::pump`]
//! on a timer, and calls [`DevelopView::compose`] before rendering whenever
//! [`DevelopView::needs_compose`] says so.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use develop_pyramid::{
    BoundsEase, ByteLru, DetailFields, DevelopKey, FinalParams, Framing, LevelKey, LevelRect,
    LevelSpec, LevelStorage, LinearKey, LruStats, Orientation, PresentationGate, PresentationKey,
    PresentationRejection, Pyramid, Quality, RectF, SAMPLE_REACH, SourceId, SourceKey, SpatialKey,
    SpatialPlane, SpotKey, StageParams, TEXEL_BYTES, TileId, UNPROTECTED, ViewEase, ViewPlan,
    ViewState, WhiteBalanceKey, ZoomMode, ZoomPreset, film_margin, plan_view_within, tiles_bytes,
    visible_tile_bytes,
};
use image_domain::{
    AdmissionError, CLARITY_CELLS_ACROSS, EditParameters, FalloffPreview, FrameIdentity, Geometry,
    LevelSpot, MaskOverlay, PixelBounds, ProcessVersion, SourceMap, SpatialPreview, Spot,
    Vignettes, WhiteBalance,
};
use raw_loader::{CameraPatch, DevelopError, PixelRect};
use viewport_renderer::film::{FilmCachePolicy, film_reach};
use viewport_renderer::{
    ClippingOverlay, ComposeView, DrawPlacement, Histogram, PendingHistogram, ReferencePlane,
    RenderError, SpotContext, SpotPatchPlane, SpotVisualise, TexturePoolStats, TileDraw, TilePlane,
    TiledCompositor, apply_clipping_overlay, apply_spot_visualise, compose_reference_parallel,
    histogram_reference,
};

use super::service::{
    DevelopConfig, DevelopEvent, DevelopService, DevelopServiceError, OpenedImage, ReadyClarity,
    ServiceStats, SourceVariant,
};

/// How long after the last view interaction the view stays at draft quality.
pub const SETTLE_DELAY: Duration = Duration::from_millis(150);
/// Default byte budget of GPU-resident planes, tiles and stage outputs.
pub const GPU_CACHE_BYTES: u64 = 256 * 1024 * 1024;

/// A GPU cache entry: the output of one keyed stage.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum StageKey {
    Source(SourceKey),
    /// Spot removal (#131), between the source and the linear stage.
    Spots(SpotKey),
    Linear(LinearKey),
    Spatial(SpatialKey),
}

/// Eyedropper patch radius bounds, in developed pixels.
pub const PICK_RADIUS_MIN: u32 = 2;
pub const PICK_RADIUS_MAX: u32 = 32;

/// The colour range eyedropper's patch radius, developed pixels: a
/// 17 × 17 patch, enough to average out noise on a full-size photo.
pub const MASK_PICK_RADIUS: u32 = 8;

/// A white balance eyedropper result.
#[derive(Clone, Copy, Debug)]
pub struct WhiteBalancePick {
    /// The neutralising temperature and tint, clamped to the slider range.
    pub values: image_domain::TemperatureTint,
    /// The developed-frame patch that was averaged.
    pub region: PixelRect,
    pub patch: CameraPatch,
}

/// Why the eyedropper set nothing.
#[derive(Debug)]
pub enum PickError {
    NotOpen,
    OutsideImage,
    /// Every pixel under the patch is at or above the highlight roll-off.
    Clipped,
    /// The patch has no usable colour (black, or a channel at zero).
    NotNeutral,
    Develop(DevelopError),
}

impl std::fmt::Display for PickError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotOpen => write!(formatter, "the photo is still opening"),
            Self::OutsideImage => write!(formatter, "pick a point on the photo"),
            Self::Clipped => write!(
                formatter,
                "that area is clipped; pick a neutral area that is not blown out"
            ),
            Self::NotNeutral => write!(
                formatter,
                "that area is too dark to set the white balance from"
            ),
            Self::Develop(error) => write!(formatter, "white balance pick failed: {error}"),
        }
    }
}

impl std::error::Error for PickError {}

/// A resident GPU plane and the white balance it was developed under. Each
/// source tile keeps one version: a tile developed under an earlier white
/// balance is drawn with a colour correction to the current one (exact
/// except where highlight reconstruction touched the pixel) until its
/// redeveloped version replaces it (#59).
#[derive(Clone)]
struct Resident {
    plane: Arc<TilePlane>,
    white_balance: WhiteBalanceKey,
}

/// Stage reruns since the image was opened.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StageRuns {
    pub source: u64,
    /// Planes the spots were blended over (#131): only those under a spot
    /// that changed rerun.
    pub spots: u64,
    /// Spots healed or cloned on one level (#131).
    pub heals: u64,
    pub linear: u64,
    pub spatial: u64,
    pub final_pass: u64,
    /// Histograms of presented frames (#144): counted from the composed
    /// frame, so they never rerun an earlier stage.
    pub histogram: u64,
}

/// The histogram of a presented frame (#144).
#[derive(Clone, Debug, PartialEq)]
pub struct FrameHistogram {
    pub histogram: Histogram,
    /// The frame it was counted from.
    pub key: PresentationKey,
    /// Counts histograms since the image was opened; a later frame's is
    /// larger.
    pub serial: u64,
}

/// Histograms still on the GPU; older ones are dropped beyond this, so a
/// stalled device cannot queue readback buffers without bound.
const PENDING_HISTOGRAMS: usize = 4;

/// What the last composition showed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ComposeReport {
    pub target: LevelKey,
    pub quality: Quality,
    pub zoom: f64,
    pub draws: usize,
    pub visible_tiles: usize,
    pub visible_resident: usize,
    /// Where the film read the margin around the visible tiles.
    pub film_margin: FilmMargin,
    /// CPU time to plan, encode and submit (on the CPU fallback, to
    /// compose).
    pub elapsed: Duration,
    /// Composed on the CPU because the frame did not fit the GPU.
    pub cpu_fallback: bool,
}

/// Where a frame's film reads the margin it blurs in past the visible
/// tiles (#479).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilmMargin {
    /// No film, or it reads nothing past the visible tiles.
    None,
    /// Tiles of this level: the target's while they fit beside the visible
    /// tiles, else a coarser one.
    Tiles(LevelKey),
    /// The whole-frame plane under the tiles.
    Plane,
}

/// The pixels of a composed frame.
pub enum FrameImage {
    /// An RGBA8 texture from the compositor's frame pool. Nothing else
    /// writes it while it is held: hold it while it is on screen and drop
    /// it once replaced, so the pool can reuse it (#25).
    Gpu(Arc<wgpu::Texture>),
    /// Tightly packed RGBA8 rows composed on the CPU because the frame
    /// exceeded the GPU's limits.
    Cpu {
        width: u32,
        height: u32,
        rgba8: Vec<u8>,
    },
}

impl FrameImage {
    pub fn texture(&self) -> Option<&wgpu::Texture> {
        match self {
            Self::Gpu(texture) => Some(texture),
            Self::Cpu { .. } => None,
        }
    }
}

/// A composed frame that passed the presentation gate.
pub struct ComposedFrame {
    pub image: FrameImage,
    pub key: PresentationKey,
    pub report: ComposeReport,
    /// The viewport (physical pixels) it was composed for. A CPU draft's
    /// image is smaller; the display scales it up to this size (#461).
    pub viewport: (u32, u32),
}

#[derive(Debug)]
pub enum ComposeOutcome {
    /// Nothing to show yet (no image, no plane, or an empty viewport).
    NotReady,
    Rejected(PresentationRejection),
}

/// A new [`image_domain::FilmField::content`] generation, unique across sessions: they
/// share one compositor and its film cache.
fn next_film_content() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

struct FilmScope {
    id: u64,
    compositor: Weak<TiledCompositor>,
}

impl Drop for FilmScope {
    fn drop(&mut self) {
        if let Some(compositor) = self.compositor.upgrade() {
            compositor.clear_film_cache(self.id);
        }
    }
}

/// Whether `new` changes what goes into the film: anything but the LUT,
/// the curves, the colour grading, the grain and the post-crop vignette,
/// which only the pass after the film reads.
fn film_reads_change(old: &EditParameters, new: &EditParameters) -> bool {
    *new != EditParameters {
        lut: new.lut,
        curves: new.curves,
        grading: new.grading,
        post_crop_vignette: new.post_crop_vignette,
        grain: new.grain,
        ..*old
    }
}

/// [`film_reads_change`] for stage parameters.
fn film_reads_change_params(old: &StageParams, new: &StageParams) -> bool {
    *new != StageParams {
        final_pass: FinalParams {
            lut: new.final_pass.lut,
            curves: new.final_pass.curves,
            grading: new.final_pass.grading,
            post_crop_vignette: new.final_pass.post_crop_vignette,
            grain: new.final_pass.grain,
            ..old.final_pass
        },
        ..*old
    }
}

/// Everything the diagnostics overlay shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DevelopStats {
    pub report: Option<ComposeReport>,
    pub runs: StageRuns,
    pub pending: usize,
    pub gpu: LruStats,
    pub service: ServiceStats,
    pub rejected_presentations: u64,
    /// From open to the first composed frame.
    pub first_frame_after: Option<Duration>,
    pub view_generation: u64,
    /// Frames composed on the CPU because they did not fit the GPU.
    pub cpu_fallback_frames: u64,
    /// GPU → CPU readbacks on the shared compositor, and their bytes. The
    /// GPU path never reads back; only the CPU fallback, tests and
    /// benchmarks do (#25).
    pub readbacks: (u64, u64),
    /// The shared compositor's frame texture pool.
    pub frame_pool: TexturePoolStats,
    /// 4 KiB histogram readbacks on the shared compositor (#144).
    pub histogram_readbacks: u64,
}

/// What the Develop view frames (#61).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FrameMode {
    /// The cropped, straightened output.
    #[default]
    Output,
    /// The crop tool's view: the whole frame, straightened, in the tool
    /// square ([`Framing::tool_size`]); the crop is an overlay.
    CropTool,
}

/// What [`DevelopView::pump`] changed.
#[derive(Debug, Default)]
pub struct PumpResult {
    pub opened: Option<Box<OpenedImage>>,
    pub tiles: usize,
    pub failed: Option<DevelopServiceError>,
}

/// Whether a tile developed under `arriving` may replace the resident
/// version of its source tile (developed under `resident`, if any) while
/// `current` is the white balance being developed: a stale result never
/// replaces a current one (#28, #59).
/// A staged plane, where it is drawn, and its white balance correction.
type StagedDraw = (Arc<TilePlane>, DrawPlacement, Option<[f32; 9]>);

/// Viewport pixels a CPU fallback draft is composed within.
const CPU_DRAFT_PIXELS: u64 = 2_000_000;

/// The integer factor a CPU fallback draft of a `width` × `height` frame is
/// reduced by: 1 within [`CPU_DRAFT_PIXELS`].
fn cpu_draft_factor(width: u32, height: u32) -> u32 {
    let pixels = u64::from(width) * u64::from(height);
    let mut factor = 1;
    while pixels > CPU_DRAFT_PIXELS * u64::from(factor * factor) {
        factor += 1;
    }
    factor
}

/// `view` composed `factor` times smaller: reduced pixel `(x, y)` covers
/// full pixels `factor·x ..factor·(x + 1)`, and its centre lands on theirs.
fn reduced(view: &ComposeView, factor: u32) -> ComposeView {
    if factor <= 1 {
        return *view;
    }
    let k = f64::from(factor);
    ComposeView {
        width: view.width.div_ceil(factor),
        height: view.height.div_ceil(factor),
        screen_to_stored: view.screen_to_stored.after([k, 0.0, 0.0, k, 0.0, 0.0]),
        clip: view.clip.map(|clip| clip.map(|edge| edge / k)),
        vignettes: view.vignettes.reduced(k),
        ..*view
    }
}

pub(crate) fn admits_tile(
    arriving: WhiteBalanceKey,
    resident: Option<WhiteBalanceKey>,
    current: WhiteBalanceKey,
) -> bool {
    arriving == current || resident != Some(current)
}

/// How much the GPU cache needs a source tile: 0 for the binned planes and
/// the protected tiles, 1 for those only a film's margin reads, else
/// [`UNPROTECTED`] (see [`ByteLru::insert_ranked`]).
fn source_rank(
    source: &SourceKey,
    protected: &HashSet<SourceKey>,
    margin: &HashSet<SourceKey>,
) -> u8 {
    if matches!(source.tile.level, LevelKey::Binned(_)) {
        0
    } else if margin.contains(source) {
        1
    } else if protected.contains(source) {
        0
    } else {
        UNPROTECTED
    }
}

/// An animated zoom under way (#71): the ease, when it started, and, made
/// once by its first compose, the settled plan of the view it lands on and
/// the finest level scale it may draw (the finer of where it starts and
/// lands). The landing tiles are requested from the start; the steps in
/// between draw only what is resident.
#[derive(Clone, Debug)]
struct ZoomEase {
    ease: ViewEase,
    started: Instant,
    landing: Option<(ViewPlan, f64)>,
}

/// A CPU copy of a GPU plane for the CPU fallback, while the plane lives.
struct CpuPlane {
    plane: Weak<TilePlane>,
    rgba16f: Arc<Vec<u16>>,
}

/// What a [`Framing`] is built from.
type FramingInputs = (
    (u32, u32),
    Orientation,
    Geometry,
    Option<LevelRect>,
    Option<image_domain::LensDistortion>,
);

pub struct DevelopView {
    compositor: Arc<TiledCompositor>,
    service: DevelopService,
    opened: Option<Box<OpenedImage>>,
    view: Option<ViewState>,
    viewport: (u32, u32),
    gpu: ByteLru<StageKey, Resident>,
    protected: HashSet<SourceKey>,
    /// The protected tiles only a film's margin reads (#479): they rank
    /// below the visible ones in the GPU cache.
    margin: HashSet<SourceKey>,
    /// A visible tile the GPU cache refused under this view: the visible
    /// tiles alone did not fit, so until the view or the edits change it is
    /// planned within this smaller budget, on a coarser level that fits and
    /// settles.
    starved: Option<(ViewState, u64)>,
    /// The view `protected` was planned for by a compose, and the bytes of
    /// that plan's visible tiles; `None` when another path set it.
    planned: Option<(ViewState, u64)>,
    /// [`Self::planned`] when one of its protected tiles was refused: the
    /// next compose of that view plans below those bytes, one level
    /// coarser, however many of its tiles were refused.
    refused_plan: Option<(ViewState, u64)>,
    /// See [`Self::set_planning_budget`].
    planning_budget: Option<u64>,
    /// [`Self::needed_stage_outputs`] while a compose stages its draws:
    /// caching a stage output changes neither the protected tiles nor the
    /// binned planes, so one set serves every run of the frame (#138).
    needed_while_staging: Option<HashMap<StageKey, u8>>,
    params: StageParams,
    /// The edits `params` were split from, and the spatial preview (#127)
    /// laid over them: a viewport display mode, reset on activation.
    edits: EditParameters,
    detail_preview: SpatialPreview,
    /// The vignetting falloff or vignette mask view (#189), like
    /// `detail_preview` a display mode reset on activation.
    falloff_preview: FalloffPreview,
    /// The Masks tool's tint over one mask (#198), like `falloff_preview`
    /// a display mode reset on activation.
    mask_overlay: Option<MaskOverlay>,
    last_interaction: Option<Instant>,
    /// The last white balance change; until it settles, resident planes
    /// are drawn corrected and nothing is redeveloped.
    white_balance_changed: Option<Instant>,
    /// A control is being dragged (#336): while it moves, the film renders
    /// as a draft ([`Self::set_edit_drag`]).
    edit_drag: bool,
    /// The last change of the edits the film reads.
    edits_changed: Option<Instant>,
    /// The frame on screen has a draft film.
    shown_film_draft: bool,
    /// [`image_domain::FilmField::content`]: moves with the photo and the edits.
    film_content: u64,
    film_scope: FilmScope,
    film_cache_enabled: bool,
    film_base_attempted: bool,
    /// The identity, view generation and Film content of a pending compose.
    film_waiting: Option<(FrameIdentity, u64, u64)>,
    view_generation: u64,
    last_request: Vec<DevelopKey>,
    /// Tiles the GPU cache refused since they were last accepted; each is
    /// asked for once more (#115).
    refused: HashSet<DevelopKey>,
    /// Send the next request even if it equals `last_request`: a tile in it
    /// was refused, so the service has delivered it but it is not resident.
    resend: bool,
    dirty: bool,
    shown_quality: Option<Quality>,
    runs: StageRuns,
    report: Option<ComposeReport>,
    presentation: PresentationGate,
    rejected_presentations: u64,
    opened_at: Instant,
    first_frame_after: Option<Duration>,
    process: ProcessVersion,
    /// The process and chromatic aberration correction the source was
    /// opened for (#167).
    variant: SourceVariant,
    geometry: Geometry,
    /// The last [`Self::framing`] and what it was built from: a warped
    /// framing fits its crop by search (#121), so slider ticks reuse it.
    framing: std::cell::Cell<Option<(FramingInputs, Framing)>>,
    frame_mode: FrameMode,
    /// What the crop tool's view fits (#142): bounds in tool pixels and a
    /// margin in physical pixels, and the ease there under way.
    fit_bounds: Option<(RectF, f64)>,
    fit_ease: Option<(BoundsEase, Instant)>,
    /// An animated Fit / 1:2 / 100 % or click zoom under way (#71).
    zoom_ease: Option<ZoomEase>,
    /// CPU copies of the planes the last CPU fallback frame drew.
    cpu_planes: HashMap<usize, CpuPlane>,
    cpu_fallback_frames: u64,
    /// Count each presented frame's histogram (#144): while the Develop
    /// panel shows it.
    histogram_enabled: bool,
    pending_histograms: VecDeque<(PendingHistogram, PresentationKey, u64)>,
    histogram: Option<FrameHistogram>,
    histogram_serial: u64,
    /// The clipping overlay (#144): a viewport display mode like the detail
    /// preview, laid over the presented frame and never exported.
    clipping: ClippingOverlay,
    /// The photo's Clarity bases (#128) under the latest white balances,
    /// oldest first; each arrives with its draft plane.
    clarity: Vec<(WhiteBalanceKey, Arc<ReadyClarity>)>,
    /// Bases of other sizes (process 9's Clarity ▸ Size, #172), built from
    /// those bases' levels when a look first reads them, by white balance
    /// and blocks per cell, oldest first.
    sized_clarity: Vec<(WhiteBalanceKey, u32, Arc<ReadyClarity>)>,
    /// The current spots' patches on each level (#131), healed from the
    /// planes as developed: a spot change heals only the spot it changes.
    spot_patches: HashMap<PatchKey, Arc<SpotPatchPlane>>,
    /// Visualise spots (#131): a viewport display mode, never exported.
    spot_visualise: SpotVisualise,
}

/// One spot healed on one level under one white balance.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct PatchKey {
    spot: [u32; 8],
    level: LevelKey,
    white_balance: WhiteBalanceKey,
}

/// Clarity bases kept per photo: the current white balance's and those
/// resident planes may still be developed under while a change settles.
const CLARITY_BASES: usize = 4;

impl DevelopView {
    pub fn open(
        path: PathBuf,
        source: SourceId,
        compositor: Arc<TiledCompositor>,
        config: DevelopConfig,
        gpu_cache_bytes: u64,
        edits: EditParameters,
    ) -> Result<Self, DevelopServiceError> {
        Self::open_decoded(
            path,
            source,
            compositor,
            config,
            gpu_cache_bytes,
            edits,
            None,
        )
    }

    /// As [`Self::open`], reusing `decoded`, the RAW of the same file that
    /// another view decoded under its variant, when given: the file is not
    /// read again (#526). `edits` must be ones that variant develops.
    pub fn open_decoded(
        path: PathBuf,
        source: SourceId,
        compositor: Arc<TiledCompositor>,
        config: DevelopConfig,
        gpu_cache_bytes: u64,
        edits: EditParameters,
        decoded: Option<(Arc<raw_loader::MosaicSource>, SourceVariant)>,
    ) -> Result<Self, DevelopServiceError> {
        let (decoded, variant) = match decoded {
            Some((source, variant)) => (Some(source), variant),
            None => (None, SourceVariant::of(&edits)),
        };
        let service = DevelopService::start_variant(
            path,
            source,
            variant,
            edits.white_balance,
            Arc::clone(&compositor),
            config,
            decoded,
        )?;
        Ok(Self {
            film_scope: FilmScope {
                id: next_film_content(),
                compositor: Arc::downgrade(&compositor),
            },
            compositor,
            service,
            opened: None,
            view: None,
            viewport: (0, 0),
            gpu: ByteLru::new(gpu_cache_bytes),
            protected: HashSet::new(),
            margin: HashSet::new(),
            starved: None,
            planned: None,
            refused_plan: None,
            planning_budget: None,
            needed_while_staging: None,
            params: StageParams::from_edits(edits),
            edits,
            detail_preview: SpatialPreview::Off,
            falloff_preview: FalloffPreview::Off,
            mask_overlay: None,
            last_interaction: None,
            white_balance_changed: None,
            edit_drag: false,
            edits_changed: None,
            shown_film_draft: false,
            film_content: next_film_content(),
            film_cache_enabled: true,
            film_base_attempted: false,
            film_waiting: None,
            view_generation: 0,
            last_request: Vec::new(),
            refused: HashSet::new(),
            resend: false,
            dirty: true,
            shown_quality: None,
            runs: StageRuns::default(),
            report: None,
            presentation: PresentationGate::new(),
            rejected_presentations: 0,
            opened_at: Instant::now(),
            first_frame_after: None,
            process: edits.process,
            variant,
            geometry: edits.geometry,
            framing: std::cell::Cell::new(None),
            frame_mode: FrameMode::Output,
            fit_bounds: None,
            fit_ease: None,
            zoom_ease: None,
            cpu_planes: HashMap::new(),
            cpu_fallback_frames: 0,
            histogram_enabled: false,
            pending_histograms: VecDeque::new(),
            histogram: None,
            histogram_serial: 0,
            clipping: ClippingOverlay::OFF,
            clarity: Vec::new(),
            sized_clarity: Vec::new(),
            spot_patches: HashMap::new(),
            spot_visualise: SpotVisualise::OFF,
        })
    }

    pub fn opened(&self) -> Option<&OpenedImage> {
        self.opened.as_deref()
    }

    /// The source this view develops.
    pub fn source_id(&self) -> SourceId {
        self.service.source_id()
    }

    /// Whether the open thread has returned (see
    /// [`DevelopService::open_finished`]).
    pub fn open_finished(&self) -> bool {
        self.service.open_finished()
    }

    /// See [`DevelopService::set_on_screen`].
    pub fn set_on_screen(&mut self, on_screen: bool) {
        self.service.set_on_screen(on_screen);
    }

    pub fn on_screen(&self) -> bool {
        self.service.on_screen()
    }

    /// Whether the binned draft plane is resident on the GPU, so a frame
    /// can be composed right away.
    pub fn has_draft(&self) -> bool {
        self.opened.as_ref().is_some_and(|opened| {
            let key = self.source_key(TileId {
                level: opened.pyramid.draft().key,
                col: 0,
                row: 0,
            });
            self.gpu.contains(&StageKey::Source(key))
        })
    }

    /// Bytes this view keeps resident while parked: the retained mosaic
    /// (CPU) and the GPU planes and tiles.
    pub fn resident_bytes(&self) -> (u64, u64) {
        let mosaic = self
            .opened
            .as_ref()
            .map_or(0, |opened| opened.mosaic_bytes as u64);
        (mosaic, self.gpu.bytes())
    }

    /// The developed-level tiles the Fit view shows once settled.
    fn fit_tiles(&self) -> Option<Vec<SourceKey>> {
        let opened = self.opened.as_ref()?;
        let mut fit = *self.view.as_ref()?;
        if self.viewport.0 == 0 || self.viewport.1 == 0 {
            return None;
        }
        fit.fit();
        let pyramid = &opened.pyramid;
        let budget = self.visible_tile_budget(pyramid);
        let image_to_stored = self.image_to_stored()?;
        let plan = plan_view_within(pyramid, image_to_stored, &fit, Quality::Settled, budget);
        Some(
            plan.visible
                .iter()
                .filter(|tile| matches!(tile.level, LevelKey::Developed(_)))
                .map(|tile| self.source_key(*tile))
                .collect(),
        )
    }

    /// Steps away from this view without closing it: keeps the decoded
    /// source, the binned planes and the tiles the Fit view needs, drops
    /// every other tile, stage output and the CPU tile cache, and stops
    /// requesting tiles. Its last film output stays only while the film
    /// cache's cap has room for it (#526). A parked neighbour costs its
    /// mosaic, its draft and at most its Fit tiles.
    pub fn park(&mut self) {
        // The last film output stays while the film cache has room for it,
        // so stepping back with the same edits does not run the film again
        // (#526).
        self.compositor.park_film(self.film_scope.id);
        self.service.park();
        let keep: HashSet<SourceKey> = self.fit_tiles().unwrap_or_default().into_iter().collect();
        self.gpu.retain(|key| match key {
            StageKey::Source(source) => {
                matches!(source.tile.level, LevelKey::Binned(_)) || keep.contains(source)
            }
            _ => false,
        });
        self.protected = keep;
        self.margin.clear();
        self.last_request.clear();
        self.refused.clear();
        self.starved = None;
        self.planned = None;
        self.refused_plan = None;
        self.resend = false;
        self.last_interaction = None;
        self.finish_zoom_ease();
    }

    /// For a parked view: requests the tiles its Fit view needs to settle,
    /// so showing it later settles at once. Returns how many are not yet
    /// resident, or `None` before the image is open. Once none are
    /// missing, the CPU copies are released.
    pub fn warm_fit(&mut self) -> Option<usize> {
        let tiles = self.fit_tiles()?;
        let mut missing: Vec<DevelopKey> = tiles
            .iter()
            .filter(|key| !self.is_current(**key))
            .map(|key| self.params.develop_key(*key))
            .collect();
        missing.extend(self.stale_planes());
        self.protected = tiles.into_iter().collect();
        self.planned = None;
        self.margin.clear();
        if missing.is_empty() {
            if !self.last_request.is_empty() {
                self.service.park();
                self.last_request.clear();
            }
            self.resend = false;
        } else if (missing != self.last_request || self.resend)
            && self.service.request(&missing).is_ok()
        {
            self.last_request.clone_from(&missing);
            self.resend = false;
        }
        Some(missing.len())
    }

    /// Stops a [`Self::warm_fit`] in progress (tiles already resident stay).
    pub fn stop_warming(&mut self) {
        if !self.last_request.is_empty() {
            let _ = self.service.request(&[]);
            self.last_request.clear();
        }
    }

    /// Tiles requested and not yet delivered.
    pub fn pending(&self) -> usize {
        self.service.pending()
    }

    /// Shows this (possibly prefetched or parked) view as the visible
    /// photo under `edits`, at Fit. The edits must be ones the view's
    /// source develops ([`Self::develops`]). Timings restart here.
    pub fn activate(&mut self, edits: EditParameters) {
        debug_assert!(self.develops(&edits));
        let film_changed = film_reads_change(&self.edits, &edits);
        self.detail_preview = SpatialPreview::Off;
        self.params = self.stage_params(edits);
        self.edits = edits;
        self.falloff_preview = FalloffPreview::Off;
        self.mask_overlay = None;
        self.geometry = edits.geometry;
        self.frame_mode = FrameMode::Output;
        self.zoom_ease = None;
        self.view = self.framed_view();
        self.white_balance_changed = None;
        self.edits_changed = None;
        self.shown_film_draft = false;
        if film_changed {
            self.invalidate_film();
        } else {
            // Its last film output, kept by [`Self::park`], still matches.
            self.compositor.unpark_film(self.film_scope.id);
            self.film_base_attempted = false;
        }
        if let Some(view) = &mut self.view {
            view.set_viewport(self.viewport);
            view.fit();
        }
        self.view_generation += 1;
        self.presentation.reset();
        self.shown_quality = None;
        self.report = None;
        self.last_interaction = None;
        self.last_request.clear();
        self.refused.clear();
        self.starved = None;
        self.planned = None;
        self.refused_plan = None;
        self.resend = false;
        self.dirty = true;
        self.opened_at = Instant::now();
        self.first_frame_after = None;
        self.pending_histograms.clear();
        self.histogram = None;
    }

    /// The decoded mosaic, once the photo is open (see
    /// [`DevelopService::mosaic`]).
    pub fn mosaic(&self) -> Option<Arc<raw_loader::MosaicSource>> {
        self.service.mosaic()
    }

    pub fn view(&self) -> Option<&ViewState> {
        self.view.as_ref()
    }

    /// The EXIF display orientation of the opened image.
    pub fn orientation(&self) -> Orientation {
        self.opened
            .as_ref()
            .map_or(Orientation::NORMAL, |opened| opened.orientation)
    }

    /// The framing of the current geometry, once the image is open.
    pub fn framing(&self) -> Option<Framing> {
        let opened = self.opened.as_ref()?;
        let inputs = (
            opened.pyramid.developed_size(),
            opened.orientation,
            self.geometry,
            opened.default_crop,
            opened.lens,
        );
        if let Some((cached, framing)) = self.framing.get()
            && cached == inputs
        {
            return Some(framing);
        }
        let framing = Framing::with_lens(inputs.0, inputs.1, inputs.2, inputs.3, inputs.4);
        self.framing.set(Some((inputs, framing)));
        Some(framing)
    }

    pub const fn frame_mode(&self) -> FrameMode {
        self.frame_mode
    }

    /// Switches between the output and the crop tool's whole-frame view,
    /// at Fit.
    pub fn set_frame_mode(&mut self, mode: FrameMode) {
        if mode == self.frame_mode {
            return;
        }
        self.frame_mode = mode;
        self.fit_bounds = None;
        self.fit_ease = None;
        self.zoom_ease = None;
        self.reframe(true);
    }

    /// The crop tool's view fits `bounds` (tool pixels) with `margin`
    /// physical pixels around it (#142), easing there over `ease` from
    /// where a fitted view is now; a zoomed view keeps its zoom and is only
    /// clamped. Only in [`FrameMode::CropTool`]; leaving it forgets them.
    pub fn set_fit_bounds(&mut self, bounds: RectF, margin: f64, ease: Duration) {
        if self.frame_mode != FrameMode::CropTool {
            return;
        }
        self.fit_bounds = Some((bounds, margin));
        self.finish_zoom_ease();
        let Some(view) = &self.view else {
            return;
        };
        let from = view.bounds();
        if !ease.is_zero() && view.mode() == ZoomMode::Fit && from != bounds {
            self.fit_ease = Some((BoundsEase::new(from, bounds, ease), Instant::now()));
            self.dirty = true;
        } else {
            self.fit_ease = None;
            self.changed_view(false, |view| {
                view.set_bounds(bounds, margin);
            });
        }
    }

    /// Moves an easing fit on to `now`.
    fn step_fit_ease(&mut self, now: Instant) {
        let Some((ease, started)) = self.fit_ease else {
            return;
        };
        let margin = self.fit_bounds.map_or(0.0, |(_, margin)| margin);
        let (bounds, done) = ease.at(now.saturating_duration_since(started));
        if done {
            self.fit_ease = None;
        }
        // Draft while it moves, like a pinch.
        self.changed_view(!done, |view| {
            view.set_bounds(bounds, margin);
        });
    }

    /// The view image size for the current frame mode.
    fn view_image_size(&self) -> Option<(u32, u32)> {
        let framing = self.framing()?;
        Some(match self.frame_mode {
            FrameMode::Output => framing.output_size(),
            FrameMode::CropTool => framing.tool_size(),
        })
    }

    /// View image pixels → stored pixels for the current frame mode.
    pub fn image_to_stored(&self) -> Option<SourceMap> {
        let framing = self.framing()?;
        Some(match self.frame_mode {
            FrameMode::Output => framing.output_to_stored(),
            FrameMode::CropTool => framing.tool_to_stored(),
        })
    }

    fn framed_view(&self) -> Option<ViewState> {
        let mut view = ViewState::new(self.view_image_size()?, self.viewport);
        if let (FrameMode::CropTool, Some((bounds, margin))) = (self.frame_mode, self.fit_bounds) {
            view.set_bounds(bounds, margin);
        }
        Some(view)
    }

    /// Re-frames after a geometry or mode change: a new view image size
    /// starts again at Fit (or when `refit`); otherwise zoom and pan stay.
    fn reframe(&mut self, refit: bool) {
        let Some(size) = self.view_image_size() else {
            return;
        };
        let same_size = self
            .view
            .as_ref()
            .is_some_and(|view| view.image_size() == (f64::from(size.0), f64::from(size.1)));
        if refit || !same_size {
            self.zoom_ease = None;
            self.view = self.framed_view();
        } else {
            self.finish_zoom_ease();
        }
        self.view_generation += 1;
        self.dirty = true;
        self.last_interaction = None;
    }

    /// Drains service events into the GPU cache.
    pub fn pump(&mut self) -> PumpResult {
        let mut result = PumpResult::default();
        loop {
            match self.service.try_next_event() {
                Ok(Some(event)) => self.accept(event, &mut result),
                Ok(None) => break,
                Err(error) => {
                    result.failed = Some(error);
                    break;
                }
            }
        }
        result
    }

    /// Waits up to `timeout` for one event and accepts it (tests,
    /// benchmarks).
    pub fn pump_wait(&mut self, timeout: Duration) -> PumpResult {
        let mut result = PumpResult::default();
        match self.service.wait_event(timeout) {
            Ok(Some(event)) => self.accept(event, &mut result),
            Ok(None) => {}
            Err(error) => result.failed = Some(error),
        }
        let more = self.pump();
        result.tiles += more.tiles;
        result.opened = result.opened.or(more.opened);
        result.failed = result.failed.or(more.failed);
        result
    }

    fn accept(&mut self, event: DevelopEvent, result: &mut PumpResult) {
        match event {
            DevelopEvent::Opened(opened) => {
                result.opened = Some(opened.clone());
                self.opened = Some(opened);
                // The camera profile (#254) binds to the photo's camera.
                self.params = self.stage_params(self.edits);
                self.invalidate_film();
                self.zoom_ease = None;
                self.view = self.framed_view();
                self.dirty = true;
            }
            DevelopEvent::TileReady(tile) => {
                let source = tile.key.source;
                if source.source != self.service.source_id() {
                    return;
                }
                // Never replace a current version with a stale one.
                let resident = self
                    .gpu
                    .peek(&StageKey::Source(source))
                    .map(|resident| resident.white_balance);
                if !admits_tile(
                    tile.key.white_balance,
                    resident,
                    self.current_white_balance(),
                ) {
                    return;
                }
                if let Some(clarity) = tile.clarity {
                    self.clarity
                        .retain(|(white_balance, _)| *white_balance != tile.key.white_balance);
                    if self.clarity.len() >= CLARITY_BASES {
                        self.clarity.remove(0);
                    }
                    self.clarity.push((tile.key.white_balance, clarity));
                    self.sized_clarity
                        .retain(|(white_balance, ..)| *white_balance != tile.key.white_balance);
                    self.dirty = true;
                }
                let bytes = tile.plane.bytes();
                let binned = matches!(source.tile.level, LevelKey::Binned(_));
                let inserted = self.insert(
                    StageKey::Source(source),
                    Resident {
                        plane: Arc::new(tile.plane),
                        white_balance: tile.key.white_balance,
                    },
                    bytes,
                );
                if inserted.is_ok() || binned {
                    result.tiles += 1;
                    self.dirty = true;
                }
                // A refused tile is still wanted, but the next request may
                // equal the last one, which is not sent again: resend it,
                // once per refusal so a full cache cannot loop (#115).
                match inserted {
                    Ok(_) => {
                        self.refused.remove(&tile.key);
                    }
                    Err(_) if self.refused.insert(tile.key) => {
                        self.resend = true;
                        self.dirty = true;
                    }
                    Err(_) => {}
                }
                // A visible tile refused: the visible tiles alone do not
                // fit beside what else must stay. Asking again would be
                // refused again and the view would never settle, so the
                // next compose plans it one level coarser. Only a tile of
                // the plan made for the current view counts: one refused
                // just after a pan belongs to the view before it.
                if inserted.is_err()
                    && source_rank(&source, &self.protected, &self.margin) == 0
                    && !binned
                    && let Some((planned, bytes)) = self.planned
                    && Some(planned) == self.view
                {
                    self.refused_plan = Some((planned, bytes));
                    self.dirty = true;
                }
            }
            DevelopEvent::Failed(error) => result.failed = Some(error),
        }
    }

    pub fn set_viewport(&mut self, width: u32, height: u32) -> bool {
        if self.viewport == (width, height) {
            return false;
        }
        self.viewport = (width, height);
        self.film_base_attempted = false;
        self.finish_zoom_ease();
        if let Some(view) = &mut self.view {
            view.set_viewport((width, height));
        }
        self.view_generation += 1;
        self.dirty = true;
        true
    }

    /// The process the source was opened for. Edits under another process
    /// need a new view: the source stage (highlight handling) differs.
    pub fn process(&self) -> ProcessVersion {
        self.process
    }

    /// What the source was opened for: its process and chromatic
    /// aberration correction (#167).
    pub fn variant(&self) -> SourceVariant {
        self.variant
    }

    /// Whether this view's source develops `edits` (see
    /// [`SourceVariant::serves`]); otherwise the photo must be opened again.
    pub fn develops(&self, edits: &EditParameters) -> bool {
        self.variant.serves(
            edits,
            self.opened().map(|opened| opened.has_chromatic_profile),
        )
    }

    /// Applies new edits. Exposure only re-runs the final pass; a linear
    /// change re-keys the linear and spatial stages; a geometry change only
    /// re-frames the view (a new output size starts again at Fit). A white
    /// balance change shows at once on the resident planes (corrected while
    /// composing) and redevelops them once it has settled for
    /// [`SETTLE_DELAY`]. A process
    /// change is not applied here; see [`Self::process`]. Any change is
    /// composed again, even one this process ignores (a Texture ▸
    /// Threshold stored under process 7, #172): the edit session has moved
    /// to a new revision, which only a new frame presents.
    pub fn set_edits(&mut self, edits: EditParameters) {
        if edits != self.edits {
            self.dirty = true;
        }
        let stages = self.planning_stages();
        if film_reads_change(&self.edits, &edits) {
            self.edits_changed = Some(Instant::now());
            self.invalidate_film();
        }
        if edits.spots != self.edits.spots {
            // Patches of spots that are gone are never drawn again.
            let current: HashSet<[u32; 8]> = edits.spots.iter().map(Spot::key_bits).collect();
            self.spot_patches
                .retain(|key, _| current.contains(&key.spot));
            self.dirty = true;
        }
        if edits.white_balance != self.edits.white_balance {
            // Patches under the white balance before last are not drawn.
            let (from, to) = (
                WhiteBalanceKey::of(self.edits.white_balance),
                WhiteBalanceKey::of(edits.white_balance),
            );
            self.spot_patches
                .retain(|key, _| key.white_balance == from || key.white_balance == to);
        }
        self.edits = edits;
        let params = self.stage_params(edits);
        if params != self.params {
            if params.linear.white_balance != self.params.linear.white_balance {
                self.white_balance_changed = Some(Instant::now());
            }
            // Also a detail preview (`set_detail_preview`), which redevelops
            // the tiles as its grey image with the edits unchanged.
            let film_reads = film_reads_change_params(&self.params, &params);
            self.params = params;
            self.dirty = true;
            if film_reads {
                self.invalidate_film();
            }
        }
        if self.planning_stages() != stages {
            // What fits depends on how many stages keep a plane per tile:
            // a view made coarser under them is planned afresh once that
            // changes. A value change (exposure, a curve, a slider drag)
            // keeps the coarser level, which would only be refused again.
            self.starved = None;
            self.refused_plan = None;
        }
        if edits.geometry != self.geometry {
            self.geometry = edits.geometry;
            self.reframe(false);
        }
    }

    /// The white balance planes are being developed under.
    /// The Clarity base a spatial run under `white_balance` reads (#128):
    /// none unless the edits have Clarity and the base has arrived. The
    /// base is built from the source plane, which the spatial stage reads
    /// unchanged while the linear matrix is the identity, as it is under
    /// every process.
    fn clarity_base(&mut self, white_balance: WhiteBalanceKey) -> Option<Arc<ReadyClarity>> {
        // Local Clarity (#198) reads the base too.
        let look = self
            .params
            .spatial
            .look
            .filter(|_| self.params.spatial.has_clarity())?;
        let ready = self
            .clarity
            .iter()
            .find(|(key, _)| *key == white_balance)
            .map(|(_, clarity)| Arc::clone(clarity))?;
        let cells_across = look.clarity_cells_across();
        let blocks = ready.level.blocks(cells_across);
        if blocks == ready.level.blocks(CLARITY_CELLS_ACROSS) {
            return Some(ready);
        }
        if let Some((.., sized)) = self
            .sized_clarity
            .iter()
            .find(|(key, sized_blocks, _)| *key == white_balance && *sized_blocks == blocks)
        {
            return Some(Arc::clone(sized));
        }
        let base = ready.level.base(cells_across);
        let sized = Arc::new(ReadyClarity {
            level: Arc::clone(&ready.level),
            texture: self.compositor.upload_clarity_base(&base),
            base: Arc::new(base),
        });
        if self.sized_clarity.len() >= CLARITY_BASES {
            self.sized_clarity.remove(0);
        }
        self.sized_clarity
            .push((white_balance, blocks, Arc::clone(&sized)));
        Some(sized)
    }

    /// Whether a spatial run under `white_balance` reads a Clarity base:
    /// [`Self::clarity_base`] is some.
    fn has_clarity_base(&self, white_balance: WhiteBalanceKey) -> bool {
        self.params.spatial.has_clarity()
            && self.clarity.iter().any(|(key, _)| *key == white_balance)
    }

    fn current_white_balance(&self) -> WhiteBalanceKey {
        WhiteBalanceKey::of(self.params.linear.white_balance)
    }

    /// Whether `source` is resident under the current white balance.
    fn is_current(&self, source: SourceKey) -> bool {
        self.gpu
            .peek(&StageKey::Source(source))
            .is_some_and(|resident| resident.white_balance == self.current_white_balance())
    }

    /// The binned planes resident only under an earlier white balance, as
    /// requests under the current one.
    fn stale_planes(&self) -> Vec<DevelopKey> {
        let Some(opened) = &self.opened else {
            return Vec::new();
        };
        let pyramid = &opened.pyramid;
        let mut levels = vec![pyramid.draft().key];
        if pyramid.has_separate_fit() {
            levels.push(pyramid.fit().key);
        }
        levels
            .into_iter()
            .map(|level| {
                self.source_key(TileId {
                    level,
                    col: 0,
                    row: 0,
                })
            })
            .filter(|key| self.gpu.contains(&StageKey::Source(*key)) && !self.is_current(*key))
            .map(|key| self.params.develop_key(key))
            .collect()
    }

    /// Whether a white balance change is still within [`SETTLE_DELAY`].
    fn white_balance_settling(&self, now: Instant) -> bool {
        self.white_balance_changed
            .is_some_and(|at| now.duration_since(at) < SETTLE_DELAY)
    }

    /// The camera white balance model, once the image is open.
    pub fn camera_white_balance(&self) -> Option<&raw_loader::CameraWhiteBalance> {
        self.opened.as_ref().map(|opened| &opened.white_balance)
    }

    /// The eyedropper sample under `region` (developed-frame pixels); see
    /// [`DevelopService::sample_patch`].
    pub fn sample_patch(&self, region: PixelRect) -> Result<Option<CameraPatch>, DevelopError> {
        self.service.sample_patch(region)
    }

    /// The white balance eyedropper (#59): the temperature and tint that
    /// make the local average around `screen` (physical viewport pixels)
    /// neutral. The patch spans about four screen pixels at the current
    /// zoom, at least [`PICK_RADIUS_MIN`] and at most [`PICK_RADIUS_MAX`]
    /// developed pixels from the centre; pixels at or above the highlight
    /// roll-off are left out.
    pub fn pick_white_balance(&self, screen: (f64, f64)) -> Result<WhiteBalancePick, PickError> {
        let opened = self.opened.as_ref().ok_or(PickError::NotOpen)?;
        let region = self.pick_region(screen)?;
        let patch = self
            .sample_patch(region)
            .map_err(PickError::Develop)?
            .ok_or(PickError::Clipped)?;
        let model = &opened.white_balance;
        let values = model
            .neutralising(patch.mean)
            .and_then(|multipliers| model.temperature_tint(multipliers))
            .ok_or(PickError::NotNeutral)?
            .clamped();
        Ok(WhiteBalancePick {
            values,
            region,
            patch,
        })
    }

    /// The developed-frame patch an eyedropper at `screen` (physical
    /// viewport pixels) reads: about four screen pixels across at the
    /// current zoom, within [`PICK_RADIUS_MIN`] and [`PICK_RADIUS_MAX`]
    /// developed pixels of the centre.
    fn pick_region(&self, screen: (f64, f64)) -> Result<PixelRect, PickError> {
        let opened = self.opened.as_ref().ok_or(PickError::NotOpen)?;
        let map = self.screen_to_stored().ok_or(PickError::NotOpen)?;
        // Cropped-away pixels are letterboxed, so they cannot be picked.
        if let Some([x0, y0, x1, y1]) = self.output_clip()
            && !(screen.0 >= x0.min(x1)
                && screen.0 < x0.max(x1)
                && screen.1 >= y0.min(y1)
                && screen.1 < y0.max(y1))
        {
            return Err(PickError::OutsideImage);
        }
        let (width, height) = opened.pyramid.developed_size();
        let (x, y) = map.apply(screen).ok_or(PickError::OutsideImage)?;
        if !(x >= 0.0 && y >= 0.0 && x < f64::from(width) && y < f64::from(height)) {
            return Err(PickError::OutsideImage);
        }
        let scale = map.scale_at(screen);
        let radius = ((2.0 * scale).ceil() as u32).clamp(PICK_RADIUS_MIN, PICK_RADIUS_MAX);
        let (cx, cy) = (x as u32, y as u32);
        let (x0, y0) = (cx.saturating_sub(radius), cy.saturating_sub(radius));
        let (x1, y1) = ((cx + radius + 1).min(width), (cy + radius + 1).min(height));
        Ok(PixelRect::new(x0, y0, x1 - x0, y1 - y0))
    }

    /// The Tone Curve's target adjustment tool (#248): the display values
    /// (encoded sRGB, `0..=1`) of the photo around `screen` (physical
    /// viewport pixels) as they enter the Tone Curve: the patch's mean
    /// under the current white balance through exposure, the tone
    /// controls, the camera profile, the process's tone curve and the LUT, but not the Tone
    /// Curve itself. Spatial and local edits are left out, so it is the
    /// area's tone rather than one pixel's. A patch at or above the
    /// highlight roll-off reads as white.
    pub fn pick_tone(&self, screen: (f64, f64)) -> Result<[f32; 3], PickError> {
        let opened = self.opened.as_ref().ok_or(PickError::NotOpen)?;
        let region = self.pick_region(screen)?;
        let Some(patch) = self.sample_patch(region).map_err(PickError::Develop)? else {
            return Ok([1.0; 3]);
        };
        let model = &opened.white_balance;
        let multipliers = model.resolved(self.current_white_balance().white_balance());
        let working = model.working(patch.mean, multipliers);
        let matrix = self.params.linear.matrix;
        let linear: [f32; 3] = std::array::from_fn(|row| {
            (0..3)
                .map(|k| matrix[row * 3 + k] * working[k])
                .sum::<f32>()
        });
        let final_pass = &self.params.final_pass;
        let profile = final_pass.profile.as_ref();
        let linear = profile.map_or(linear, |profile| profile.scene(linear));
        let adjusted = final_pass
            .tone
            .prepare_for(final_pass.tone_curve)
            .apply(linear.map(|channel| channel * final_pass.exposure_scale));
        Ok(viewport_renderer::display_rgb(
            adjusted,
            final_pass.tone_curve,
            final_pass
                .lut
                .and_then(|lut| lut.prepare(final_pass.tone_curve))
                .as_ref(),
            None,
            None,
            profile,
        )
        .map(|value| value.clamp(0.0, 1.0)))
    }

    /// A colour range's eyedropper (#198 step 6): the mean working-space
    /// RGB, under the current white balance, of the developed pixels within
    /// [`MASK_PICK_RADIUS`] of `as_shot` (fractions of the as-shot frame,
    /// as masks are placed). Pixels at or above the highlight roll-off are
    /// left out, as for [`Self::pick_white_balance`]. The colour's gain is
    /// arbitrary (a colour range does not depend on it); its hue and
    /// saturation are what [`image_domain::hue_saturation`] reads.
    pub fn pick_mask_colour(&self, as_shot: (f64, f64)) -> Result<[f32; 3], PickError> {
        let opened = self.opened.as_ref().ok_or(PickError::NotOpen)?;
        if !((0.0..1.0).contains(&as_shot.0) && (0.0..1.0).contains(&as_shot.1)) {
            return Err(PickError::OutsideImage);
        }
        let (width, height) = opened.pyramid.developed_size();
        let stored = (f64::from(width), f64::from(height));
        let (shown_width, shown_height) = opened.orientation.displayed_size((width, height));
        let (x, y) = opened.orientation.to_stored(
            (
                as_shot.0 * f64::from(shown_width),
                as_shot.1 * f64::from(shown_height),
            ),
            stored,
        );
        let (cx, cy) = (
            (x.max(0.0) as u32).min(width.saturating_sub(1)),
            (y.max(0.0) as u32).min(height.saturating_sub(1)),
        );
        let (x0, y0) = (
            cx.saturating_sub(MASK_PICK_RADIUS),
            cy.saturating_sub(MASK_PICK_RADIUS),
        );
        let (x1, y1) = (
            (cx + MASK_PICK_RADIUS + 1).min(width),
            (cy + MASK_PICK_RADIUS + 1).min(height),
        );
        let region = PixelRect::new(x0, y0, x1 - x0, y1 - y0);
        let patch = self
            .sample_patch(region)
            .map_err(PickError::Develop)?
            .ok_or(PickError::Clipped)?;
        let model = &opened.white_balance;
        let multipliers = model.resolved(self.current_white_balance().white_balance());
        let colour = model.working(patch.mean, multipliers);
        if colour.iter().all(|value| value.is_finite()) && colour.iter().any(|value| *value > 0.0) {
            Ok(colour)
        } else {
            Err(PickError::NotNeutral)
        }
    }

    /// The temperature and tint `white_balance` develops with on this
    /// photo (the as-shot or Auto values, or the custom ones).
    pub fn white_balance_values(
        &self,
        white_balance: WhiteBalance,
    ) -> Option<image_domain::TemperatureTint> {
        self.camera_white_balance()?
            .temperature_tint_of(white_balance)
    }

    /// The per-draw correction from a plane developed under `from` to the
    /// current white balance, or `None` when it is current.
    fn correction(&self, from: WhiteBalanceKey) -> Option<[f32; 9]> {
        let current = self.current_white_balance();
        if from == current || !self.params.linear.matrix_is_identity() {
            return None;
        }
        let model = self.camera_white_balance()?;
        model.correction(
            model.resolved(from.white_balance()),
            model.resolved(current.white_balance()),
        )
    }

    /// Shows the spatial stage's edge mask or sharpening detail as grey
    /// instead of the image, or the image again (#127). Only the spatial
    /// stage and the final pass change; processes without a spatial stage
    /// ignore it.
    pub fn set_detail_preview(&mut self, preview: SpatialPreview) {
        self.detail_preview = preview;
        self.set_edits(self.edits);
    }

    pub fn detail_preview(&self) -> SpatialPreview {
        if self.params.spatial.is_identity() {
            SpatialPreview::Off
        } else {
            self.detail_preview
        }
    }

    /// Shows Lens ▸ Vignetting's falloff or Effects ▸ Vignette's mask in
    /// greys instead of the image, or the image again (#189). Only the
    /// final pass changes, so nothing is developed again.
    pub fn set_falloff_preview(&mut self, preview: FalloffPreview) {
        if self.falloff_preview != preview {
            self.falloff_preview = preview;
            self.dirty = true;
        }
    }

    /// Tints one mask's weight over the photo (the Masks tool's overlay,
    /// #198), or nothing. Only the final pass changes.
    pub fn set_mask_overlay(&mut self, overlay: Option<MaskOverlay>) {
        if self.mask_overlay != overlay {
            self.mask_overlay = overlay;
            self.dirty = true;
        }
    }

    pub fn mask_overlay(&self) -> Option<MaskOverlay> {
        self.mask_overlay
    }

    /// The falloff view in effect: the lens falloff needs process 10, the
    /// vignette mask the output frame (the crop tool shows neither).
    pub fn falloff_preview(&self) -> FalloffPreview {
        match self.falloff_preview {
            FalloffPreview::Lens if !self.process.has_lens_vignetting() => FalloffPreview::Off,
            FalloffPreview::Vignette if self.output_clip().is_none() => FalloffPreview::Off,
            preview => preview,
        }
    }

    /// The vignettes the final pass applies to the frame on screen: the
    /// lens correction over the developed frame and the post-crop vignette
    /// over the output's screen rectangle, with the falloff view's field
    /// present at any amount, and the photo's grain (#265).
    pub fn vignettes(&self) -> Vignettes {
        let Some(opened) = self.opened.as_ref() else {
            return Vignettes::OFF;
        };
        let (width, height) = opened.pyramid.developed_size();
        let stored = (f64::from(width), f64::from(height));
        let clip = self.output_clip();
        let mut vignettes = self.params.final_pass.vignettes(
            stored,
            opened.orientation,
            clip,
            opened.metadata.grain_seed(),
        );
        vignettes.preview = self.falloff_preview();
        if vignettes.preview == FalloffPreview::Off
            && let Some(overlay) = self.mask_overlay
        {
            let as_shot = if opened.orientation.swaps_axes() {
                (stored.1, stored.0)
            } else {
                stored
            };
            vignettes.overlay = overlay.field(as_shot, opened.orientation.stored_affine(stored));
        }
        match vignettes.preview {
            FalloffPreview::Off => {}
            FalloffPreview::Lens => {
                let lens = self.edits.lens_vignetting;
                vignettes.lens =
                    Some(lens.shape_field(stored, opened.orientation.stored_vector(lens.offset())));
            }
            FalloffPreview::Vignette => {
                vignettes.post_crop =
                    clip.map(|clip| self.edits.post_crop_vignette.shape_field(clip));
            }
        }
        vignettes
    }

    /// Counts the histogram of every presented frame from now on, or stops
    /// (#144). Enabling it composes again, so the frame on screen gets one.
    pub fn set_histogram_enabled(&mut self, enabled: bool) {
        if enabled == self.histogram_enabled {
            return;
        }
        self.histogram_enabled = enabled;
        if enabled {
            self.dirty = true;
        } else {
            self.pending_histograms.clear();
            self.histogram = None;
        }
    }

    pub const fn histogram_enabled(&self) -> bool {
        self.histogram_enabled
    }

    /// The histogram of the latest presented frame whose counts are back;
    /// see [`Self::poll_histogram`].
    pub const fn histogram(&self) -> Option<&FrameHistogram> {
        self.histogram.as_ref()
    }

    /// Whether a presented frame's histogram is still on the GPU.
    pub fn histogram_pending(&self) -> bool {
        !self.pending_histograms.is_empty()
    }

    /// Collects histograms the GPU has finished, without waiting. Returns
    /// whether [`Self::histogram`] changed.
    pub fn poll_histogram(&mut self) -> bool {
        if self.pending_histograms.is_empty() {
            return false;
        }
        self.compositor.poll();
        let mut changed = false;
        while let Some((pending, _, _)) = self.pending_histograms.front() {
            let Some(result) = pending.try_take() else {
                break;
            };
            let (_, key, serial) = self
                .pending_histograms
                .pop_front()
                .expect("a pending histogram");
            if let Some(histogram) = result {
                self.histogram = Some(FrameHistogram {
                    histogram,
                    key,
                    serial,
                });
                changed = true;
            }
        }
        changed
    }

    /// Waits for every pending histogram (tests and benchmarks).
    pub fn wait_histogram(&mut self) -> Result<Option<&FrameHistogram>, RenderError> {
        while let Some((pending, key, serial)) = self.pending_histograms.pop_front() {
            let histogram = self.compositor.wait_histogram(&pending)?;
            self.histogram = Some(FrameHistogram {
                histogram,
                key,
                serial,
            });
        }
        Ok(self.histogram.as_ref())
    }

    /// Shows the clipping overlay's `sides` over the viewport, or nothing
    /// (#144). Only the final presentation changes: no stage reruns.
    /// Visualise spots (#131): shown instead of the photo (and its clipping
    /// overlay) while on.
    pub fn set_spot_visualise(&mut self, visualise: SpotVisualise) {
        if visualise != self.spot_visualise {
            self.spot_visualise = visualise;
            self.dirty = true;
        }
    }

    pub const fn spot_visualise(&self) -> SpotVisualise {
        self.spot_visualise
    }

    pub fn set_clipping_overlay(&mut self, sides: ClippingOverlay) {
        if sides != self.clipping {
            self.clipping = sides;
            self.dirty = true;
        }
    }

    pub const fn clipping_overlay(&self) -> ClippingOverlay {
        self.clipping
    }

    /// The stage parameters for `edits` under the detail preview, with the
    /// camera profile (#254) bound once the photo is open.
    fn stage_params(&self, edits: EditParameters) -> StageParams {
        StageParams::from_edits(edits)
            .with_preview(self.detail_preview)
            .with_profile(self.profile_stage(&edits))
    }

    /// The camera profile `edits` choose (#254), resolved for the open
    /// photo's camera and bound to its camera matrix and the edits' white
    /// balance, as `render_core::profile_stage` binds it for a render.
    /// Never waits: while the folders or the file are read in the
    /// background the photo shows without it, and [`Self::rebind_profile`]
    /// binds it once `camera_profiles::settled` moves.
    fn profile_stage(&self, edits: &EditParameters) -> Option<image_domain::ProfileStage> {
        let opened = self.opened.as_ref()?;
        let multipliers = opened
            .white_balance
            .developed_multipliers(edits.white_balance);
        let camera_to_working = opened.white_balance.camera_to_working_for(multipliers);
        match edits.profile {
            Some(choice) => camera_profiles::try_stage_for(
                Some(choice),
                &camera_profiles::camera_model(&opened.metadata.make, &opened.metadata.model),
                camera_to_working,
                multipliers,
            ),
            None if edits.embedded_profile => opened.metadata.embedded_profile_stage(
                edits.process,
                camera_to_working,
                multipliers,
            ),
            None => None,
        }
    }

    /// Binds the camera profile (#254) again, now that the background has
    /// resolved more (`camera_profiles::settled` moved): a new frame when
    /// the stage changes.
    pub fn rebind_profile(&mut self) {
        if self.edits.profile.is_none() {
            return;
        }
        let params = self.stage_params(self.edits);
        if params != self.params {
            self.params = params;
            self.dirty = true;
            self.invalidate_film();
        }
    }

    /// Whether the edits choose a camera profile that the open photo's
    /// camera does not have (#254), or not yet resolved: it renders
    /// without one.
    pub fn profile_missing(&self) -> bool {
        self.edits.profile.is_some()
            && self.opened.is_some()
            && self.params.final_pass.profile.is_none()
            && self.params.spatial.preview == SpatialPreview::Off
    }

    /// Whether a control is being dragged (#336), so the edits are live
    /// input that will change again. While it moves, a film look renders as
    /// a draft: coarser, so the drag stays interactive. The frame settles
    /// at full quality when the drag ends, or [`SETTLE_DELAY`] after the
    /// last change while the pointer rests.
    pub fn set_edit_drag(&mut self, dragging: bool) {
        self.edit_drag = dragging;
    }

    /// Whether the view keeps film outputs beyond its last one.
    pub fn film_cache_enabled(&self) -> bool {
        self.film_cache_enabled
    }

    /// Whether gestures have a whole-photo film output to move.
    pub fn has_film_base(&self) -> bool {
        self.compositor.has_film_base(self.film_scope.id)
    }

    /// Releases cached film textures when leaving Develop and the Loupe.
    pub fn set_film_cache_enabled(&mut self, enabled: bool) {
        if self.film_cache_enabled != enabled {
            self.film_cache_enabled = enabled;
            if enabled {
                self.film_base_attempted = false;
                self.dirty |= self.params.final_pass.film.is_some();
            } else {
                self.compositor.clear_film_cache(self.film_scope.id);
            }
        }
    }

    fn invalidate_film(&mut self) {
        self.compositor.clear_film_cache(self.film_scope.id);
        self.film_content = next_film_content();
        self.film_base_attempted = false;
    }

    /// Whether the film renders as a draft at `now`: while the view or
    /// the white balance is still moving, or a dragged control changed the
    /// edits within [`SETTLE_DELAY`].
    fn film_draft(&self, now: Instant) -> bool {
        self.quality(now) == Quality::Draft || self.edit_drag_at(now).is_some()
    }

    /// When a dragged control's edits settle, while that is still to come.
    fn edit_drag_at(&self, now: Instant) -> Option<Instant> {
        self.edits_changed
            .filter(|_| self.edit_drag)
            .map(|at| at + SETTLE_DELAY)
            .filter(|settles| *settles > now)
    }

    /// Overrides the stage parameters directly (tests of stage keying).
    pub fn set_stage_params(&mut self, params: StageParams) {
        if params != self.params {
            self.params = params;
            self.dirty = true;
            self.invalidate_film();
        }
    }

    fn changed_view(&mut self, interactive: bool, change: impl FnOnce(&mut ViewState)) {
        let Some(view) = &mut self.view else {
            return;
        };
        let before = (view.zoom(), view.center(), view.mode());
        change(view);
        if before == (view.zoom(), view.center(), view.mode()) {
            return;
        }
        self.view_generation += 1;
        self.dirty = true;
        // Fit is a fixed endpoint: once a gesture reaches it there is
        // nothing left to track, and its final frame can settle now.
        self.last_interaction = (interactive && !view.is_fit()).then(Instant::now);
    }

    /// Fit / 1:2 / 100 %. Settles immediately.
    pub fn apply_preset(&mut self, preset: ZoomPreset) {
        self.apply_preset_over(preset, Duration::ZERO);
    }

    pub fn restore_zoom(&mut self, zoom: f64, center: (f64, f64)) {
        self.zoom_ease = None;
        self.changed_view(false, |view| view.restore_zoom(zoom, center));
    }

    /// Fit / 1:2 / 100 %, gliding there over `duration` (#71, see
    /// [`ViewEase`]); with no duration it jumps and settles immediately.
    /// While a zoom is under way, 1:2 and 100 % keep the centre it is
    /// heading for.
    pub fn apply_preset_over(&mut self, preset: ZoomPreset, duration: Duration) {
        let Some(mut next) = self.view_target().copied() else {
            return;
        };
        next.apply_preset(preset);
        self.ease_to(next, duration, Instant::now());
    }

    /// Click-to-zoom (and Z): Fit ↔ 100 % anchored on `anchor` (physical
    /// viewport pixels). Settles immediately.
    pub fn toggle_at(&mut self, anchor: (f64, f64)) {
        self.toggle_at_over(anchor, Duration::ZERO);
    }

    /// [`Self::toggle_at`], gliding over `duration` (#71). While a zoom is
    /// under way it toggles from where that is heading (so Z, Z returns),
    /// anchored on the pixel under `anchor` now.
    pub fn toggle_at_over(&mut self, anchor: (f64, f64), duration: Duration) {
        self.toggle_to_over(anchor, None, duration);
    }

    /// [`Self::toggle_at_over`], zooming in to `zoom` (the last zoom used,
    /// #196) instead of 100 % when it is given and closer than Fit.
    pub fn toggle_to_over(&mut self, anchor: (f64, f64), zoom: Option<f64>, duration: Duration) {
        let (Some(mut next), Some(heading)) = (self.view, self.view_target().copied()) else {
            return;
        };
        if heading.is_fit() {
            next.zoom_in_to(anchor, zoom);
        } else {
            next.fit();
        }
        self.ease_to(next, duration, Instant::now());
    }

    /// Wheel or pinch zoom around `anchor`, at draft quality until settled.
    /// It takes over from an animated zoom where that has got to.
    pub fn zoom_at(&mut self, factor: f64, anchor: (f64, f64)) {
        self.zoom_ease = None;
        self.changed_view(true, |view| view.zoom_at(factor, anchor));
    }

    /// Drag pan in physical pixels, at draft quality until settled. It
    /// takes over from an animated zoom where that has got to.
    pub fn pan(&mut self, dx: f64, dy: f64) {
        self.zoom_ease = None;
        self.changed_view(true, |view| view.pan(dx, dy));
    }

    /// Follows the other side of a comparison (#57, see
    /// [`ViewState::follow`]). `interactive` keeps this side at draft
    /// quality like the leader while it moves.
    pub fn follow(&mut self, leader: &ViewState, interactive: bool) {
        self.zoom_ease = None;
        self.changed_view(interactive, |view| {
            view.follow(leader);
        });
    }

    /// Follows an animated zoom of the other side of a comparison: glides
    /// to where `leader` is heading in step with it, from the same `started`
    /// over the same `duration`. Following the same zoom again changes
    /// nothing.
    pub fn follow_over(&mut self, leader: &ViewState, started: Instant, duration: Duration) {
        let Some(mut next) = self.view else {
            return;
        };
        next.follow(leader);
        let following = self
            .zoom_ease
            .as_ref()
            .is_some_and(|zoom| zoom.started == started && *zoom.ease.target() == next);
        if !following {
            self.ease_to(next, duration, started);
        }
    }

    /// Where the view is heading: an animated zoom's target, else the view.
    pub fn view_target(&self) -> Option<&ViewState> {
        self.zoom_ease
            .as_ref()
            .map(|zoom| zoom.ease.target())
            .or(self.view.as_ref())
    }

    /// The animated zoom under way (#71): where it lands, when it started
    /// and how long it takes.
    pub fn zoom_ease(&self) -> Option<(ViewState, Instant, Duration)> {
        self.zoom_ease
            .as_ref()
            .map(|zoom| (*zoom.ease.target(), zoom.started, zoom.ease.duration()))
    }

    /// Glides from the view to `next` over `duration` from `started`, or
    /// jumps there (settled at once) with no duration or nowhere to go.
    fn ease_to(&mut self, next: ViewState, duration: Duration, started: Instant) {
        let Some(current) = self.view else {
            return;
        };
        let transform = |view: &ViewState| (view.zoom(), view.center(), view.mode());
        if duration.is_zero() || transform(&current) == transform(&next) {
            self.zoom_ease = None;
            self.changed_view(false, |view| *view = next);
            return;
        }
        self.zoom_ease = Some(ZoomEase {
            ease: ViewEase::new(current, next, duration),
            started,
            landing: None,
        });
        self.view_generation += 1;
        self.dirty = true;
        self.last_interaction = None;
    }

    /// Lands an animated zoom at once (the viewport, frame mode or fit
    /// bounds change under it).
    fn finish_zoom_ease(&mut self) {
        if let Some(zoom) = self.zoom_ease.take() {
            let target = *zoom.ease.target();
            self.changed_view(false, |view| *view = target);
        }
    }

    /// Moves an animated zoom on to `now`; at its end the view is exactly
    /// the target and settles at once.
    fn step_zoom_ease(&mut self, now: Instant) {
        let Some(zoom) = &self.zoom_ease else {
            return;
        };
        let (view, done) = zoom.ease.at(now.saturating_duration_since(zoom.started));
        if done {
            self.zoom_ease = None;
            // Mid-glide the landing tiles share the cache with the tiles
            // still drawn from where it started, so they can be refused
            // twice and never asked for again: the view would stay a draft.
            // Landed, those tiles are no longer protected, so ask again.
            if !self.refused.is_empty() {
                self.refused.clear();
                self.resend = true;
            }
        }
        self.changed_view(false, |current| *current = view);
    }

    /// Composes again even though nothing changed, e.g. when the view moves
    /// to the other pane of a comparison.
    pub fn invalidate(&mut self) {
        self.dirty = true;
    }

    fn quality(&self, now: Instant) -> Quality {
        let interacting = self
            .last_interaction
            .is_some_and(|at| now.duration_since(at) < SETTLE_DELAY);
        if interacting || self.zoom_ease.is_some() || self.white_balance_settling(now) {
            Quality::Draft
        } else {
            Quality::Settled
        }
    }

    /// When the view will settle, if it is still at draft quality.
    pub fn settle_at(&self) -> Option<Instant> {
        let eased = self
            .zoom_ease
            .as_ref()
            .map(|zoom| zoom.started + zoom.ease.duration());
        let film = self
            .edits_changed
            .filter(|_| self.edit_drag)
            .map(|at| at + SETTLE_DELAY);
        self.last_interaction
            .into_iter()
            .chain(self.white_balance_changed)
            .max()
            .map(|at| at + SETTLE_DELAY)
            .into_iter()
            .chain(eased)
            .chain(film)
            .max()
    }

    pub fn needs_compose(&self, now: Instant) -> bool {
        self.dirty
            || self.fit_ease.is_some()
            || self.zoom_ease.is_some()
            || (self.shown_quality == Some(Quality::Draft) && self.quality(now) == Quality::Settled)
            || (self.shown_film_draft && !self.film_draft(now))
    }

    fn source_key(&self, tile: TileId) -> SourceKey {
        let halo = self
            .opened
            .as_ref()
            .and_then(|opened| opened.pyramid.level(tile.level))
            .map_or(0, |level| level.grid.halo());
        SourceKey::new(self.service.source_id(), tile, halo)
    }

    /// The spots on `level`, in level pixels, with their keys.
    fn level_spots(&self, level: &LevelSpec) -> Vec<(Spot, LevelSpot)> {
        let Some(opened) = &self.opened else {
            return Vec::new();
        };
        let stored = opened.pyramid.developed_size();
        self.edits
            .spots
            .iter()
            .map(|spot| (*spot, spot.on_level(stored, level.scale, level.origin)))
            .collect()
    }

    /// The level pixels `tile`'s plane holds.
    fn tile_extent(level: &LevelSpec, tile: TileId) -> Option<PixelBounds> {
        let geometry = level.grid.geometry(tile.col, tile.row)?;
        Some(PixelBounds {
            x0: geometry.expanded.x0 as i32,
            y0: geometry.expanded.y0 as i32,
            x1: geometry.expanded.x1 as i32,
            y1: geometry.expanded.y1 as i32,
        })
    }

    /// The spots whose patches reach `source`'s plane, in order, and a hash
    /// of them (0 when none).
    fn tile_spots(&self, source: SourceKey) -> (Vec<(Spot, LevelSpot)>, u64) {
        if self.edits.spots.is_empty() {
            return (Vec::new(), 0);
        }
        let Some(level) = self
            .opened
            .as_ref()
            .and_then(|opened| opened.pyramid.level(source.tile.level))
        else {
            return (Vec::new(), 0);
        };
        let Some(extent) = Self::tile_extent(level, source.tile) else {
            return (Vec::new(), 0);
        };
        let spots: Vec<_> = self
            .level_spots(level)
            .into_iter()
            .filter(|(_, spot)| spot.patch_bounds().intersects(&extent))
            .collect();
        if spots.is_empty() {
            return (spots, 0);
        }
        let mut hasher = std::hash::DefaultHasher::new();
        for (spot, _) in &spots {
            std::hash::Hash::hash(&spot.key_bits(), &mut hasher);
        }
        let hash = std::hash::Hasher::finish(&hasher).max(1);
        (spots, hash)
    }

    /// The level pixels a spot reads around `bounds`, cut to `level`.
    fn level_cut(level: &LevelSpec, bounds: PixelBounds) -> PixelBounds {
        bounds.intersect(&PixelBounds {
            x0: 0,
            y0: 0,
            x1: level.width as i32,
            y1: level.height as i32,
        })
    }

    /// The tiles of a tiled `level` whose cores hold `bounds`.
    fn tiles_holding(level: &LevelSpec, bounds: PixelBounds) -> Vec<TileId> {
        let rect = RectF::new(
            f64::from(bounds.x0),
            f64::from(bounds.y0),
            f64::from(bounds.x1),
            f64::from(bounds.y1),
        );
        level
            .grid
            .covering(rect)
            .map(|(col, row)| TileId {
                level: level.key,
                col,
                row,
            })
            .collect()
    }

    /// The source tiles a spot's heal on `level` reads: the planes or tiles
    /// around its destination and source.
    fn spot_context_tiles(level: &LevelSpec, spot: &LevelSpot) -> Vec<TileId> {
        if level.storage == LevelStorage::Plane {
            return vec![TileId {
                level: level.key,
                col: 0,
                row: 0,
            }];
        }
        let mut tiles = Self::tiles_holding(level, Self::level_cut(level, spot.dest_context()));
        for tile in Self::tiles_holding(level, Self::level_cut(level, spot.source_context())) {
            if !tiles.contains(&tile) {
                tiles.push(tile);
            }
        }
        tiles
    }

    /// Whether a spot on `level` is healed under `white_balance`, or every
    /// plane its heal reads is resident under it.
    fn spot_ready(
        &self,
        level: &LevelSpec,
        spot: &Spot,
        on_level: &LevelSpot,
        white_balance: WhiteBalanceKey,
    ) -> bool {
        let key = PatchKey {
            spot: spot.key_bits(),
            level: level.key,
            white_balance,
        };
        self.spot_patches.contains_key(&key)
            || Self::spot_context_tiles(level, on_level)
                .into_iter()
                .all(|tile| {
                    self.gpu
                        .peek(&StageKey::Source(self.source_key(tile)))
                        .is_some_and(|resident| resident.white_balance == white_balance)
                })
    }

    /// Whether `source` can be drawn: resident, with every spot that reaches
    /// it ready (#131).
    fn drawable(&self, source: SourceKey) -> bool {
        let Some(resident) = self.gpu.peek(&StageKey::Source(source)) else {
            return false;
        };
        let (spots, hash) = self.tile_spots(source);
        if hash == 0
            || self.gpu.contains(&StageKey::Spots(SpotKey {
                develop: DevelopKey {
                    source,
                    white_balance: resident.white_balance,
                },
                spots: hash,
            }))
        {
            return true;
        }
        let Some(level) = self
            .opened
            .as_ref()
            .and_then(|opened| opened.pyramid.level(source.tile.level))
        else {
            return false;
        };
        spots
            .iter()
            .all(|(spot, on_level)| self.spot_ready(level, spot, on_level, resident.white_balance))
    }

    /// The source tiles the heals of the spots on the visible tiles of a
    /// tiled level read, that are not healed yet (#131).
    fn spot_context_requests(&self, visible: &[TileId]) -> Vec<TileId> {
        if self.edits.spots.is_empty() {
            return Vec::new();
        }
        let Some(opened) = &self.opened else {
            return Vec::new();
        };
        let white_balance = self.current_white_balance();
        let mut wanted = Vec::new();
        for level in opened.pyramid.levels() {
            if level.storage != LevelStorage::Tiled {
                continue;
            }
            let extents: Vec<PixelBounds> = visible
                .iter()
                .filter(|tile| tile.level == level.key)
                .filter_map(|tile| Self::tile_extent(level, *tile))
                .collect();
            if extents.is_empty() {
                continue;
            }
            for (spot, on_level) in self.level_spots(level) {
                let bounds = on_level.patch_bounds();
                let key = PatchKey {
                    spot: spot.key_bits(),
                    level: level.key,
                    white_balance,
                };
                if self.spot_patches.contains_key(&key)
                    || !extents.iter().any(|extent| extent.intersects(&bounds))
                {
                    continue;
                }
                for tile in Self::spot_context_tiles(level, &on_level) {
                    if !wanted.contains(&tile) && !visible.contains(&tile) {
                        wanted.push(tile);
                    }
                }
            }
        }
        wanted
    }

    /// A spot's context on `level` under `white_balance`: the plane, or
    /// the tiles' cores around `bounds` assembled into one.
    fn spot_context(
        &self,
        level: &LevelSpec,
        bounds: PixelBounds,
        white_balance: WhiteBalanceKey,
    ) -> Option<(Arc<TilePlane>, (i32, i32))> {
        let resident = |tile: TileId| {
            self.gpu
                .peek(&StageKey::Source(self.source_key(tile)))
                .filter(|resident| resident.white_balance == white_balance)
                .map(|resident| Arc::clone(&resident.plane))
        };
        if level.storage == LevelStorage::Plane {
            let plane = resident(TileId {
                level: level.key,
                col: 0,
                row: 0,
            })?;
            return Some((plane, (0, 0)));
        }
        let cut = Self::level_cut(level, bounds);
        if cut.is_empty() {
            return None;
        }
        let mut parts = Vec::new();
        for tile in Self::tiles_holding(level, cut) {
            let geometry = level.grid.geometry(tile.col, tile.row)?;
            let core = PixelBounds {
                x0: geometry.core.x0 as i32,
                y0: geometry.core.y0 as i32,
                x1: geometry.core.x1 as i32,
                y1: geometry.core.y1 as i32,
            }
            .intersect(&cut);
            if core.is_empty() {
                continue;
            }
            parts.push((
                resident(tile)?,
                (
                    (core.x0 - geometry.expanded.x0 as i32) as u32,
                    (core.y0 - geometry.expanded.y0 as i32) as u32,
                ),
                ((core.x0 - cut.x0) as u32, (core.y0 - cut.y0) as u32),
                (core.width(), core.height()),
            ));
        }
        let parts: Vec<_> = parts
            .iter()
            .map(|(plane, from, to, size)| (plane.as_ref(), *from, *to, *size))
            .collect();
        let plane = self
            .compositor
            .assemble_plane(cut.width(), cut.height(), &parts);
        Some((Arc::new(plane), (cut.x0, cut.y0)))
    }

    /// A spot healed or cloned on `level` under `white_balance`, healing it
    /// now if its contexts are resident.
    fn spot_patch(
        &mut self,
        level: &LevelSpec,
        spot: &Spot,
        on_level: &LevelSpot,
        white_balance: WhiteBalanceKey,
    ) -> Option<Arc<SpotPatchPlane>> {
        let key = PatchKey {
            spot: spot.key_bits(),
            level: level.key,
            white_balance,
        };
        if let Some(patch) = self.spot_patches.get(&key) {
            return Some(Arc::clone(patch));
        }
        let (dest, dest_origin) =
            self.spot_context(level, on_level.dest_context(), white_balance)?;
        let (source, source_origin) =
            self.spot_context(level, on_level.source_context(), white_balance)?;
        let patch = Arc::new(self.compositor.spot_patch(
            on_level,
            SpotContext {
                plane: &dest,
                origin: dest_origin,
            },
            SpotContext {
                plane: &source,
                origin: source_origin,
            },
        )?);
        self.runs.heals += 1;
        self.spot_patches.insert(key, Arc::clone(&patch));
        Some(patch)
    }

    /// `source`'s plane with the spots that reach it (#131), and their hash
    /// (0 when none reach it: the plane itself). `None` while a spot's
    /// contexts are not resident.
    fn spotted(&mut self, source: SourceKey, resident: &Resident) -> Option<(Arc<TilePlane>, u64)> {
        let (spots, hash) = self.tile_spots(source);
        if hash == 0 {
            return Some((Arc::clone(&resident.plane), 0));
        }
        let key = StageKey::Spots(SpotKey {
            develop: DevelopKey {
                source,
                white_balance: resident.white_balance,
            },
            spots: hash,
        });
        if let Some(spotted) = self.gpu.get(&key) {
            return Some((spotted.plane.clone(), hash));
        }
        let level = *self.opened.as_ref()?.pyramid.level(source.tile.level)?;
        let extent = Self::tile_extent(&level, source.tile)?;
        let mut patches = Vec::with_capacity(spots.len());
        for (spot, on_level) in &spots {
            patches.push(self.spot_patch(&level, spot, on_level, resident.white_balance)?);
        }
        let patches: Vec<&SpotPatchPlane> = patches.iter().map(AsRef::as_ref).collect();
        let spotted = Arc::new(self.compositor.apply_spots(
            &resident.plane,
            (extent.x0, extent.y0),
            &patches,
        ));
        self.runs.spots += 1;
        self.keep(key, &spotted, resident.white_balance);
        Some((spotted, hash))
    }

    /// The plane to draw for `source` after the keyed stages, running any
    /// stage whose output is missing, the correction to draw it with, and
    /// the key the GPU cache keeps that plane under (if it was kept).
    /// Identity stages are fused.
    fn staged(
        &mut self,
        source: SourceKey,
    ) -> Option<(Arc<TilePlane>, Option<[f32; 9]>, StageKey)> {
        let resident = self.gpu.get(&StageKey::Source(source))?.clone();
        let correction = self.correction(resident.white_balance);
        let (plane, spots) = self.spotted(source, &resident)?;
        let spotted_key = if spots == 0 {
            StageKey::Source(source)
        } else {
            StageKey::Spots(SpotKey {
                develop: DevelopKey {
                    source,
                    white_balance: resident.white_balance,
                },
                spots,
            })
        };
        if self.params.linear.matrix_is_identity() && self.params.spatial.is_identity() {
            return Some((plane, correction, spotted_key));
        }
        let linear_key = LinearKey {
            white_balance: resident.white_balance,
            spots,
            ..self.params.linear_key(source)
        };
        let linear_held = if self.params.linear.matrix_is_identity() {
            spotted_key
        } else {
            StageKey::Linear(linear_key)
        };
        let linear = if self.params.linear.matrix_is_identity() {
            plane
        } else if let Some(linear) = self.gpu.get(&StageKey::Linear(linear_key)) {
            linear.plane.clone()
        } else {
            let linear = Arc::new(
                self.compositor
                    .apply_linear(&plane, self.params.linear.matrix),
            );
            self.runs.linear += 1;
            self.keep(
                StageKey::Linear(linear_key),
                &linear,
                resident.white_balance,
            );
            linear
        };
        if self.params.spatial.is_identity() {
            return Some((linear, correction, linear_held));
        }
        // Keyed by the white balance the plane was developed under: while a
        // white balance change settles, the filtered plane is drawn with the
        // same correction as an unfiltered one.
        let clarity = self.clarity_base(resident.white_balance);
        let fields = self.detail_fields();
        let (stage, first, step) = self.spatial_plane(&fields, source);
        let spatial_key = StageKey::Spatial(stage.key(linear_key, clarity.is_some()));
        // A mask or detail preview is grey, not colour to correct.
        let correction = correction.filter(|_| self.params.spatial.preview == SpatialPreview::Off);
        if let Some(spatial) = self.gpu.get(&spatial_key) {
            return Some((spatial.plane.clone(), correction, spatial_key));
        }
        // The kernel is resampled to the plane's level, so every zoom shows
        // the same look; ISO is a fact of the source, which the key names.
        let opened = self.opened.as_ref()?;
        let level = opened.pyramid.level(source.tile.level)?;
        let geometry = level.grid.geometry(source.tile.col, source.tile.row)?;
        // Process 9's coarse cells (#152) lie on the level's grid.
        let kernel = stage
            .kernel(opened.metadata.iso, level.scale)?
            .with_origin(geometry.expanded.x0, geometry.expanded.y0);
        // Clarity reads the base where this plane's pixel centres fall, and
        // local Texture and Clarity (#198) their masks.
        let sampling = clarity.as_ref().map(|clarity| {
            (
                &clarity.texture,
                clarity.base.placement(first, (step, step)),
            )
        });
        let detail = stage.detail(first, (step, step));
        let spatial = Arc::new(self.compositor.apply_spatial_local(
            &linear,
            &kernel,
            sampling,
            detail.as_ref(),
        ));
        self.runs.spatial += 1;
        self.keep(spatial_key, &spatial, resident.white_balance);
        Some((spatial, correction, spatial_key))
    }

    /// Local Texture and Clarity's masks (#198) in the developed frame and
    /// the scene their ranges read under: none before a photo opens, or
    /// without such masks.
    fn detail_fields(&self) -> DetailFields {
        let Some(opened) = self.opened.as_ref() else {
            return DetailFields::NONE;
        };
        let (width, height) = opened.pyramid.developed_size();
        self.params
            .spatial
            .detail_fields((f64::from(width), f64::from(height)), opened.orientation)
    }

    /// The spatial stage of `source`'s plane under the masks of `fields`
    /// that reach it (#198), and where the plane's first pixel centre lies
    /// in the developed frame and its step there. A plane no mask reaches
    /// keeps the stage's key and passes without masks.
    fn spatial_plane(
        &self,
        fields: &DetailFields,
        source: SourceKey,
    ) -> (SpatialPlane, (f64, f64), f64) {
        let frame = self.opened.as_ref().and_then(|opened| {
            let level = opened.pyramid.level(source.tile.level)?;
            let expanded = level
                .grid
                .geometry(source.tile.col, source.tile.row)?
                .expanded;
            let step = 1.0 / level.scale;
            let first = (
                level.origin.0 + (f64::from(expanded.x0) + 0.5) * step,
                level.origin.1 + (f64::from(expanded.y0) + 0.5) * step,
            );
            let rect = [
                first.0,
                first.1,
                first.0 + f64::from(expanded.width().saturating_sub(1)) * step,
                first.1 + f64::from(expanded.height().saturating_sub(1)) * step,
            ];
            Some((first, step, rect))
        });
        match frame {
            Some((first, step, rect)) => (self.params.spatial.plane(fields, rect), first, step),
            None => (
                self.params.spatial.plane(&DetailFields::NONE, [0.0; 4]),
                (0.5, 0.5),
                1.0,
            ),
        }
    }

    /// Whether `source` is resident and can be drawn under the current
    /// edits without running a stage.
    fn stage_ready(&self, source: SourceKey) -> bool {
        let Some(resident) = self.gpu.peek(&StageKey::Source(source)) else {
            return false;
        };
        let linear_key = LinearKey {
            white_balance: resident.white_balance,
            ..self.params.linear_key(source)
        };
        if !self.params.spatial.is_identity() {
            let (stage, ..) = self.spatial_plane(&self.detail_fields(), source);
            return self.gpu.contains(&StageKey::Spatial(
                stage.key(linear_key, self.has_clarity_base(resident.white_balance)),
            ));
        }
        self.params.linear.matrix_is_identity() || self.gpu.contains(&StageKey::Linear(linear_key))
    }

    /// Caches a stage output.
    fn keep(&mut self, key: StageKey, plane: &Arc<TilePlane>, white_balance: WhiteBalanceKey) {
        let _ = self.insert(
            key,
            Resident {
                plane: Arc::clone(plane),
                white_balance,
            },
            plane.bytes(),
        );
    }

    /// Inserts into the GPU cache. Protected from eviction: the binned
    /// planes and the visible tiles (whatever white balance they were
    /// developed under: a stale one is drawn corrected until replaced), and
    /// only those stage outputs that the current edits draw from them. The
    /// outputs of earlier edits are evicted first; protecting them too
    /// filled the budget until visible tiles were refused (#115). The tiles
    /// only a film's margin reads, and their outputs, rank below the visible
    /// ones: a visible tile evicts them rather than being refused.
    fn insert(
        &mut self,
        key: StageKey,
        resident: Resident,
        bytes: u64,
    ) -> Result<Vec<(StageKey, Resident)>, Resident> {
        let computed;
        let needed = match &self.needed_while_staging {
            Some(needed) => needed,
            None => {
                computed = self.needed_stage_outputs();
                &computed
            }
        };
        let (protected, margin) = (&self.protected, &self.margin);
        let rank = |key: &StageKey| match key {
            StageKey::Source(source) => source_rank(source, protected, margin),
            StageKey::Spots(_) | StageKey::Linear(_) | StageKey::Spatial(_) => {
                needed.get(key).copied().unwrap_or(UNPROTECTED)
            }
        };
        self.gpu.insert_ranked(key, resident, bytes, rank)
    }

    /// The linear and spatial outputs [`Self::staged`] draws for the
    /// protected tiles and the binned planes under the current edits, keyed
    /// by the white balance each resident source plane was developed under,
    /// each with the rank of the most needed tile it is drawn for.
    fn needed_stage_outputs(&self) -> HashMap<StageKey, u8> {
        let linear = !self.params.linear.matrix_is_identity();
        let spatial = !self.params.spatial.is_identity();
        if !linear && !spatial && self.edits.spots.is_empty() {
            return HashMap::new();
        }
        let planes = self.gpu.keys().filter_map(|key| match key {
            StageKey::Source(source) if matches!(source.tile.level, LevelKey::Binned(_)) => {
                Some(*source)
            }
            _ => None,
        });
        let fields = if spatial {
            self.detail_fields()
        } else {
            DetailFields::NONE
        };
        let mut needed = HashMap::new();
        let mut need = |key: StageKey, rank: u8| {
            needed
                .entry(key)
                .and_modify(|held: &mut u8| *held = (*held).min(rank))
                .or_insert(rank);
        };
        for source in self.protected.iter().copied().chain(planes) {
            let Some(resident) = self.gpu.peek(&StageKey::Source(source)) else {
                continue;
            };
            let rank = source_rank(&source, &self.protected, &self.margin);
            let (_, spots) = self.tile_spots(source);
            if spots != 0 {
                need(
                    StageKey::Spots(SpotKey {
                        develop: DevelopKey {
                            source,
                            white_balance: resident.white_balance,
                        },
                        spots,
                    }),
                    rank,
                );
            }
            let linear_key = LinearKey {
                white_balance: resident.white_balance,
                spots,
                ..self.params.linear_key(source)
            };
            if linear {
                need(StageKey::Linear(linear_key), rank);
            }
            if spatial {
                let (stage, ..) = self.spatial_plane(&fields, source);
                need(
                    StageKey::Spatial(
                        stage.key(linear_key, self.has_clarity_base(resident.white_balance)),
                    ),
                    rank,
                );
            }
        }
        needed
    }

    fn placement(level: &LevelSpec, tile: TileId, developed: (u32, u32)) -> Option<DrawPlacement> {
        let geometry = level.grid.geometry(tile.col, tile.row)?;
        let core = match level.storage {
            // Planes own the whole developed frame; edge texels extend to
            // the developed pixels a bin grid leaves out.
            LevelStorage::Plane => {
                let frame = level.level_rect(develop_pyramid::RectF::new(
                    0.0,
                    0.0,
                    f64::from(developed.0),
                    f64::from(developed.1),
                ));
                [frame.x0, frame.y0, frame.x1, frame.y1]
            }
            LevelStorage::Tiled => [
                f64::from(geometry.core.x0),
                f64::from(geometry.core.y0),
                f64::from(geometry.core.x1),
                f64::from(geometry.core.y1),
            ],
        };
        Some(DrawPlacement {
            level_scale: level.scale,
            level_origin: level.origin,
            texel_origin: (geometry.expanded.x0, geometry.expanded.y0),
            core,
        })
    }

    /// The screen → developed-frame map of the current view, including
    /// the display orientation and the framing (and its warp, #121).
    pub fn screen_to_stored(&self) -> Option<SourceMap> {
        let view = self.view.as_ref()?;
        Some(view.screen_to_stored(self.image_to_stored()?))
    }

    /// The screen point (physical pixels) that shows stored pixel `point`
    /// in the output view, or `None` where none does (#131: spots are drawn
    /// where they are on the sensor).
    pub fn stored_to_screen(&self, point: (f64, f64)) -> Option<(f64, f64)> {
        if self.frame_mode != FrameMode::Output {
            return None;
        }
        let view = self.view.as_ref()?;
        Some(view.image_to_screen(self.framing()?.stored_to_output(point)?))
    }

    /// The screen rectangle (`x0, y0, x1, y1`, physical pixels) the output
    /// covers; the compositor letterboxes outside it. `None` in the crop
    /// tool, which shows the whole frame.
    pub fn output_clip(&self) -> Option<[f64; 4]> {
        self.output_clip_for(self.view.as_ref()?)
    }

    fn output_clip_for(&self, view: &ViewState) -> Option<[f64; 4]> {
        if self.frame_mode != FrameMode::Output {
            return None;
        }
        let (width, height) = view.image_size();
        let (x0, y0) = view.image_to_screen((0.0, 0.0));
        let (x1, y1) = view.image_to_screen((width, height));
        Some([x0, y0, x1, y1])
    }

    /// Rebuilds the current look's gesture fallback after a settled close-up,
    /// when neither composition nor the GPU has work waiting.
    pub fn warm_film_base(&mut self, now: Instant) -> Result<(), RenderError> {
        let (Some(mut fit), Some(opened), Some(image_to_stored)) =
            (self.view, self.opened.as_ref(), self.image_to_stored())
        else {
            return Ok(());
        };
        if !self.film_cache_enabled
            || self.film_base_attempted
            || self.params.final_pass.film.is_none()
            || self.needs_compose(now)
            // A held slider that rests past the settle delay will move
            // again; a warm-up now would be thrown away and delay its draft.
            || self.edit_drag
            || self.film_draft(now)
            || fit.is_fit()
            || self.has_film_base()
            || self.compositor.film_job_pending()
            || !self.report.is_some_and(|report| {
                report.quality == Quality::Settled
                    && report.visible_resident == report.visible_tiles
            })
        {
            return Ok(());
        }
        fit.fit();
        let compose = self.compose_view(&fit, image_to_stored, false);
        if compose.vignettes.film_field().is_none()
            || !self.compositor.fits(compose.width, compose.height)
        {
            return Ok(());
        }
        let level = opened.pyramid.fit();
        let key = self.source_key(TileId {
            level: level.key,
            col: 0,
            row: 0,
        });
        let Some(placement) = Self::placement(level, key.tile, opened.pyramid.developed_size())
        else {
            return Ok(());
        };
        if !self.is_current(key)
            || (self.params.spatial.has_clarity()
                && !self.has_clarity_base(self.current_white_balance()))
            || !self
                .compositor
                .device()
                .poll(wgpu::PollType::Poll)
                .map_err(|error| RenderError::Poll(error.to_string()))?
                .is_queue_empty()
        {
            return Ok(());
        }
        self.film_base_attempted = true;
        if let Some((plane, correction, _)) = self.staged(key) {
            self.compositor.warm_film_base(
                &compose,
                TileDraw {
                    plane: &plane,
                    placement,
                    correction,
                },
                self.film_scope.id,
            )?;
        }
        Ok(())
    }

    fn compose_view(
        &self,
        view: &ViewState,
        image_to_stored: SourceMap,
        draft: bool,
    ) -> ComposeView {
        let mut vignettes = self.vignettes();
        let clip = self.output_clip_for(view);
        if let Some(film) = &mut vignettes.film {
            film.draft = draft;
            film.content = self.film_content;
            if let Some(clip) = clip {
                film.frame = clip;
            }
        }
        ComposeView {
            width: self.viewport.0,
            height: self.viewport.1,
            screen_to_stored: view.screen_to_stored(image_to_stored),
            exposure_scale: self.params.final_pass.exposure_scale,
            tone_curve: self.params.final_pass.tone_curve,
            tone: self.params.final_pass.tone,
            clip,
            lut: self.params.final_pass.lut,
            curves: self.params.final_pass.curves,
            grading: self.params.final_pass.grading,
            vignettes,
            profile: self.params.final_pass.profile,
            // The Develop view draws sRGB.
            output: image_domain::OutputSpace::Srgb,
        }
    }

    /// GPU source bytes the visible tiles of one level may use: the cache
    /// budget less the pinned planes, with room left for transient stage
    /// outputs. Every non-identity keyed stage keeps one more plane per
    /// source resident, so the budget is shared between them.
    /// Plans views within `bytes` of visible tiles instead of what the GPU
    /// cache holds (`None`: the default). Tests use it to plan more than
    /// fits, as a miscounted budget would.
    #[doc(hidden)]
    pub fn set_planning_budget(&mut self, bytes: Option<u64>) {
        self.planning_budget = bytes;
        self.starved = None;
        self.refused_plan = None;
        self.dirty = true;
    }

    fn visible_tile_budget(&self, pyramid: &Pyramid) -> u64 {
        let plane_bytes =
            |level: &LevelSpec| u64::from(level.width) * u64::from(level.height) * TEXEL_BYTES;
        let mut planes = plane_bytes(pyramid.draft());
        if pyramid.has_separate_fit() {
            planes += plane_bytes(pyramid.fit());
        }
        let stages = self.planning_stages();
        self.gpu.budget().saturating_sub(planes * stages) / 10 * 9 / stages
    }

    /// The planes each visible tile keeps resident, which is all
    /// [`Self::visible_tile_budget`] reads from the edits.
    fn planning_stages(&self) -> u64 {
        1
            // White balance develops into the source plane; only a matrix
            // makes a linear plane.
            + u64::from(!self.params.linear.matrix_is_identity())
            + u64::from(!self.params.spatial.is_identity())
            + u64::from(!self.edits.spots.is_empty())
    }

    /// Requests the visible and overscan tiles not yet resident under the
    /// current white balance, and binned planes left under an earlier one
    /// (first when the view shows a plane, else after the visible tiles).
    /// While a white balance change is settling nothing is redeveloped:
    /// resident planes are drawn corrected instead.
    fn request_tiles(&mut self, plan: &ViewPlan, contexts: &[TileId], now: Instant) {
        let wanted: Vec<DevelopKey> = if self.white_balance_settling(now) {
            Vec::new()
        } else {
            let tiles = |tiles: &[TileId]| -> Vec<DevelopKey> {
                tiles
                    .iter()
                    .filter(|tile| matches!(tile.level, LevelKey::Developed(_)))
                    .map(|tile| self.source_key(*tile))
                    .filter(|key| !self.is_current(*key))
                    .map(|key| self.params.develop_key(key))
                    .collect()
            };
            let (mut visible, overscan) = (tiles(&plan.visible), tiles(&plan.overscan));
            visible.extend(tiles(contexts));
            let planes = self.stale_planes();
            let plane_view = !matches!(plan.target, LevelKey::Developed(_));
            let mut wanted = Vec::with_capacity(visible.len() + overscan.len() + planes.len());
            if plane_view {
                wanted.extend(planes.iter().copied());
            }
            wanted.extend(visible);
            if !plane_view {
                wanted.extend(planes.iter().copied());
            }
            wanted.extend(overscan);
            wanted
        };
        if (wanted != self.last_request || self.resend) && self.service.request(&wanted).is_ok() {
            self.last_request = wanted;
            self.resend = false;
        }
    }

    /// Plans, requests missing tiles, and composes the current view into a
    /// pooled frame for `identity` (the edit state's current frame), or a CPU
    /// image when the frame is beyond the device's limits.
    /// `admit` is the session's exact-current admission check.
    pub fn compose(
        &mut self,
        identity: FrameIdentity,
        admit: impl FnOnce(FrameIdentity) -> Result<(), AdmissionError>,
    ) -> Result<Result<ComposedFrame, ComposeOutcome>, RenderError> {
        self.compose_with(identity, admit, false)
    }

    /// [`Self::compose`] into a texture that can be read back.
    pub fn compose_readable(
        &mut self,
        identity: FrameIdentity,
        admit: impl FnOnce(FrameIdentity) -> Result<(), AdmissionError>,
    ) -> Result<Result<ComposedFrame, ComposeOutcome>, RenderError> {
        self.compose_with(identity, admit, true)
    }

    fn compose_with(
        &mut self,
        identity: FrameIdentity,
        admit: impl FnOnce(FrameIdentity) -> Result<(), AdmissionError>,
        readable: bool,
    ) -> Result<Result<ComposedFrame, ComposeOutcome>, RenderError> {
        let started = Instant::now();
        self.step_fit_ease(started);
        self.step_zoom_ease(started);
        let film_key = (identity, self.view_generation, self.film_content);
        if self.film_waiting == Some(film_key)
            && self.compositor.film_job_running(self.film_scope.id)
        {
            return Ok(Err(ComposeOutcome::NotReady));
        }
        self.film_waiting = None;
        let (Some(opened), Some(view)) = (self.opened.as_ref(), self.view.as_ref()) else {
            return Ok(Err(ComposeOutcome::NotReady));
        };
        if self.viewport.0 == 0 || self.viewport.1 == 0 {
            return Ok(Err(ComposeOutcome::NotReady));
        }
        let pyramid = opened.pyramid.clone();
        let view = *view;
        let Some(image_to_stored) = self.image_to_stored() else {
            return Ok(Err(ComposeOutcome::NotReady));
        };
        let quality = self.quality(started);
        let mut visible_budget = match self.starved {
            Some((starved, cap)) if starved == view => cap,
            _ => self
                .planning_budget
                .unwrap_or_else(|| self.visible_tile_budget(&pyramid)),
        };
        if let Some((refused, bytes)) = self.refused_plan.take()
            && refused == view
        {
            visible_budget = visible_budget.min(bytes.saturating_sub(1));
            self.starved = Some((view, visible_budget));
        }
        let plan = plan_view_within(&pyramid, image_to_stored, &view, quality, visible_budget);
        let settled_target = plan.settled_target;
        let mut finest_scale = pyramid
            .level(settled_target)
            .map_or(0.0, |level| level.scale);

        // An animated zoom (#71) requests the tiles of the view it lands on
        // once, at its start, and draws only what is resident: no tiles of
        // the levels it passes through are developed or staged.
        let landing = self.zoom_ease.as_mut().map(|zoom| {
            let (landing, ceiling) = zoom.landing.get_or_insert_with(|| {
                let landing = plan_view_within(
                    &pyramid,
                    image_to_stored,
                    zoom.ease.target(),
                    Quality::Settled,
                    visible_budget,
                );
                let scale = pyramid
                    .level(landing.target)
                    .map_or(0.0, |level| level.scale);
                (landing, scale.max(finest_scale))
            });
            finest_scale = *ceiling;
            landing.clone()
        });
        let film_draft = self.film_draft(started);
        let compose_view = self.compose_view(&view, image_to_stored, film_draft);
        let film_drafted = film_draft && compose_view.vignettes.film_field().is_some();
        // The film (#479) blurs, so it reads a margin around what is
        // visible. The target's tiles under that margin are wanted and drawn
        // too, and the coarse plane stays under them until all are drawable:
        // otherwise the film reads black past the visible tiles, which
        // changes with the pan and differs from an export.
        let film_area = film_reach(&compose_view)
            .map(|[x0, y0, x1, y1]| RectF::new(x0, y0, x1, y1).union(plan.visible_stored));
        // Those tiles count against the budget with the visible ones: past
        // it they come from a coarser level, or the plane, so that what is
        // protected always fits and no visible tile is refused for them.
        let margin = match (film_area, pyramid.level(plan.target)) {
            (Some(reach), Some(level)) if level.storage == LevelStorage::Tiled => {
                film_margin(&pyramid, &plan, reach, visible_budget)
            }
            _ => Some(Vec::new()),
        };
        let film_on_plane = margin.is_none();
        let film_tiles = margin.unwrap_or_default();
        let margin_level = film_tiles.first().map(|tile| tile.level);
        // The overscan is only a prefetch: as much of it, nearest first, as
        // fits beside them. More would evict itself, be asked for again and
        // never let the view rest.
        let mut room = visible_budget.saturating_sub(
            tiles_bytes(&pyramid, &plan.visible) + tiles_bytes(&pyramid, &film_tiles),
        );
        let mut plan = plan;
        plan.overscan.retain(|tile| {
            if film_tiles.contains(tile) {
                return true;
            }
            let bytes = tiles_bytes(&pyramid, std::slice::from_ref(tile));
            let fits = bytes <= room;
            if fits {
                room -= bytes;
            }
            fits
        });
        // The tiles the spots on visible tiles heal from are protected and
        // wanted with them (#131); mid-glide, those of the landing view.
        if let Some(landing) = &landing {
            let contexts = self.spot_context_requests(&landing.visible);
            self.planned = None;
            self.request_tiles(landing, &contexts, started);
        } else {
            let mut contexts = self.spot_context_requests(&plan.visible);
            let spot_contexts: HashSet<SourceKey> =
                contexts.iter().map(|tile| self.source_key(*tile)).collect();
            self.margin = film_tiles
                .iter()
                .map(|tile| self.source_key(*tile))
                .filter(|key| !spot_contexts.contains(key))
                .collect();
            contexts.extend(film_tiles.iter().copied());
            self.protected = plan
                .visible
                .iter()
                .chain(&contexts)
                .map(|tile| self.source_key(*tile))
                .collect();
            self.planned = pyramid
                .level(plan.target)
                .filter(|level| level.storage == LevelStorage::Tiled)
                .map(|level| (view, visible_tile_bytes(level, plan.visible_stored)));
            self.request_tiles(&plan, &contexts, started);
        }

        // Layers, coarse to fine: the draft plane under the fit plane, then
        // resident tiles of each developed level up to the settled target.
        let developed = pyramid.developed_size();
        let mut layers: Vec<(SourceKey, DrawPlacement)> = Vec::new();
        let draft_key = self.source_key(TileId {
            level: pyramid.draft().key,
            col: 0,
            row: 0,
        });
        let fit_key = self.source_key(TileId {
            level: pyramid.fit().key,
            col: 0,
            row: 0,
        });
        let target_level = pyramid.level(plan.target);
        let target_tiled = target_level.is_some_and(|level| level.storage == LevelStorage::Tiled);
        // Every planned tile is drawable; the film's margin may still be
        // planned on the plane under them.
        let planned_complete = landing.is_none()
            && target_tiled
            && !plan.visible.is_empty()
            && plan
                .visible
                .iter()
                .chain(&film_tiles)
                .all(|tile| self.drawable(self.source_key(*tile)));
        let target_complete = planned_complete && !film_on_plane;
        // A fully resident tiled target covers everything visible, so the
        // coarser layers would only be overdraw.
        if !target_complete {
            let plane_key =
                if pyramid.has_separate_fit() && self.gpu.contains(&StageKey::Source(fit_key)) {
                    fit_key
                } else {
                    draft_key
                };
            let plane_level = if plane_key == fit_key {
                pyramid.fit()
            } else {
                pyramid.draft()
            };
            if let Some(placement) = Self::placement(plane_level, plane_key.tile, developed) {
                layers.push((plane_key, placement));
            }
        }
        let visible_resident = plan
            .visible
            .iter()
            .filter(|tile| {
                let key = self.source_key(**tile);
                self.gpu.contains(&StageKey::Source(key)) && self.is_current(key)
            })
            .count();
        for level in pyramid.levels() {
            if level.storage != LevelStorage::Tiled
                || level.scale > finest_scale
                || (target_complete && level.key != plan.target && Some(level.key) != margin_level)
            {
                continue;
            }
            let drawn = film_area.unwrap_or(plan.visible_stored);
            for tile in level.tiles_covering(drawn, SAMPLE_REACH) {
                // A complete frame draws only what is planned and protected.
                // Other resident tiles (overscan, or 1:2 tiles left under the
                // visible ones by Fit) would change the film's input whenever
                // one is evicted and its stage output made again, and a film
                // job would start over at every compose.
                if target_complete && !plan.visible.contains(&tile) && !film_tiles.contains(&tile) {
                    continue;
                }
                let key = self.source_key(tile);
                if !self.gpu.contains(&StageKey::Source(key)) {
                    continue;
                }
                let drawable = match &landing {
                    None => true,
                    Some(landing) => landing.visible.contains(&tile) || self.stage_ready(key),
                };
                if !drawable {
                    continue;
                }
                if let Some(placement) = Self::placement(level, tile, developed) {
                    layers.push((key, placement));
                }
            }
        }
        if let Some(landing) = &landing {
            let drawn = layers
                .iter()
                .map(|(key, _)| *key)
                .filter(|key| matches!(key.tile.level, LevelKey::Developed(_)));
            self.protected = landing
                .visible
                .iter()
                .map(|tile| self.source_key(*tile))
                .chain(drawn)
                .collect();
            self.planned = None;
            self.margin.clear();
        }
        let layer_count = layers.len();
        let target_ready = if target_tiled {
            planned_complete
        } else {
            layers.iter().any(|(key, _)| key.tile.level == plan.target)
        };
        let film_input_ready = target_ready
            && layers.iter().all(|(key, _)| self.is_current(*key))
            && (!self.params.spatial.has_clarity()
                || self.has_clarity_base(self.current_white_balance()));
        let mut planes = Vec::with_capacity(layer_count);
        let mut held = Vec::with_capacity(layer_count);
        self.needed_while_staging = Some(self.needed_stage_outputs());
        for (key, placement) in layers {
            if let Some((plane, correction, kept_as)) = self.staged(key) {
                planes.push((plane, placement, correction));
                held.push(kept_as);
            }
        }
        self.needed_while_staging = None;
        // A drawn plane the cache did not keep is made again, under a new
        // id, at the next compose: the film's input would never repeat, so
        // such a frame is not retained, and a running film job of the same
        // layout is reused (#513) rather than started over.
        let all_held = held.iter().all(|key| self.gpu.contains(key));
        if planes.is_empty() {
            return Ok(Err(ComposeOutcome::NotReady));
        }
        let draws: Vec<TileDraw<'_>> = planes
            .iter()
            .map(|(plane, placement, correction)| TileDraw {
                plane,
                placement: *placement,
                correction: *correction,
            })
            .collect();
        let gpu = if !self
            .compositor
            .fits(compose_view.width, compose_view.height)
        {
            None
        } else {
            Some(self.compositor.compose_with_film(
                &compose_view,
                &draws,
                readable,
                FilmCachePolicy {
                    scope: self.film_scope.id,
                    enabled: self.film_cache_enabled,
                    retain: film_input_ready && draws.len() == layer_count && all_held,
                    source_scale: target_level.map_or(0.0, |level| level.scale),
                    moving: self.edit_drag_at(started).is_none()
                        && !self.white_balance_settling(started),
                },
            ))
        };
        let (image, image_view) = match gpu {
            Some(Ok(texture)) => (FrameImage::Gpu(texture), compose_view),
            Some(Err(RenderError::FilmPending)) => {
                self.film_waiting = Some(film_key);
                self.dirty = true;
                return Ok(Err(ComposeOutcome::NotReady));
            }
            // Beyond the device's limits: this frame is composed on the CPU.
            None
            | Some(Err(RenderError::DimensionsExceedDevice { .. } | RenderError::OutOfMemory(_))) => {
                self.compose_on_cpu(&compose_view, &planes, quality)?
            }
            Some(Err(error)) => return Err(error),
        };
        let cpu_fallback = matches!(image, FrameImage::Cpu { .. });
        let draw_count = draws.len();
        drop(draws);
        self.runs.final_pass += 1;
        let (visible_tiles, visible_resident) = if !target_tiled {
            let key = self.source_key(TileId {
                level: plan.target,
                col: 0,
                row: 0,
            });
            (1, usize::from(self.is_current(key)))
        } else {
            (plan.visible.len(), visible_resident)
        };
        // A frame with a draft film is a draft, whatever its tiles.
        let shown = if film_drafted {
            Quality::Draft
        } else {
            quality
        };
        let report = ComposeReport {
            target: plan.target,
            quality: shown,
            zoom: view.zoom(),
            draws: draw_count,
            visible_tiles,
            visible_resident,
            film_margin: match margin_level {
                _ if film_on_plane => FilmMargin::Plane,
                Some(level) => FilmMargin::Tiles(level),
                None => FilmMargin::None,
            },
            elapsed: started.elapsed(),
            cpu_fallback,
        };
        self.dirty = false;
        let key = PresentationKey {
            identity,
            view_generation: self.view_generation,
            quality: shown,
        };
        if let Err(rejection) = self.presentation.present(key, admit) {
            self.rejected_presentations += 1;
            return Ok(Err(ComposeOutcome::Rejected(rejection)));
        }
        self.shown_quality = Some(quality);
        self.shown_film_draft = film_drafted;
        self.report = Some(report);
        if self.first_frame_after.is_none() {
            self.first_frame_after = Some(self.opened_at.elapsed());
        }
        // The histogram and the clipping overlay read the presented,
        // output-referred frame; a detail or falloff preview shows no photo
        // (#144, #189).
        let photo = self.detail_preview() == SpatialPreview::Off
            && image_view.vignettes.preview == FalloffPreview::Off;
        // The Masks tool's tint (#198) is not counted and pauses the
        // clipping overlay; the histogram holds until it goes.
        let photo = photo && image_view.vignettes.overlay.is_none();
        if photo && self.histogram_enabled && landing.is_none() {
            self.count_histogram(&image, &image_view, developed, key);
        }
        let image = if photo && self.spot_visualise.enabled {
            match image {
                FrameImage::Gpu(texture) => FrameImage::Gpu(self.compositor.spot_visualise(
                    &texture,
                    self.spot_visualise,
                    readable,
                )?),
                FrameImage::Cpu {
                    width,
                    height,
                    mut rgba8,
                } => {
                    apply_spot_visualise(&mut rgba8, width, height, self.spot_visualise);
                    FrameImage::Cpu {
                        width,
                        height,
                        rgba8,
                    }
                }
            }
        } else if photo && !self.clipping.is_off() {
            match image {
                FrameImage::Gpu(texture) => FrameImage::Gpu(self.compositor.clipping_overlay(
                    &texture,
                    self.clipping,
                    readable,
                )?),
                FrameImage::Cpu {
                    width,
                    height,
                    mut rgba8,
                } => {
                    apply_clipping_overlay(&mut rgba8, width, self.clipping);
                    FrameImage::Cpu {
                        width,
                        height,
                        rgba8,
                    }
                }
            }
        } else {
            image
        };
        Ok(Ok(ComposedFrame {
            image,
            key,
            report,
            viewport: self.viewport,
        }))
    }

    /// Starts counting `image`'s histogram, composed for `view`: on the GPU
    /// from the frame itself, or on the CPU from a CPU fallback frame.
    fn count_histogram(
        &mut self,
        image: &FrameImage,
        view: &ComposeView,
        developed: (u32, u32),
        key: PresentationKey,
    ) {
        self.histogram_serial += 1;
        let serial = self.histogram_serial;
        match image {
            FrameImage::Gpu(texture) => {
                let Some(pending) = self.compositor.histogram(texture, view, developed) else {
                    return;
                };
                self.runs.histogram += 1;
                if self.pending_histograms.len() >= PENDING_HISTOGRAMS {
                    self.pending_histograms.pop_front();
                }
                self.pending_histograms.push_back((pending, key, serial));
            }
            FrameImage::Cpu { rgba8, .. } => {
                self.runs.histogram += 1;
                self.pending_histograms.clear();
                self.histogram = Some(FrameHistogram {
                    histogram: histogram_reference(view, developed, rgba8),
                    key,
                    serial,
                });
            }
        }
    }

    /// Composes `planes` on the CPU, the same way the final pass does
    /// within one display code, for a frame the GPU cannot hold (#25). Each
    /// plane is read back once and kept while it is drawn. A draft frame is
    /// composed at a fraction of the viewport's resolution so a drag stays
    /// interactive; the display stretches it and the settled frame is exact.
    fn compose_on_cpu(
        &mut self,
        view: &ComposeView,
        planes: &[StagedDraw],
        quality: Quality,
    ) -> Result<(FrameImage, ComposeView), RenderError> {
        let view = match quality {
            Quality::Settled => *view,
            Quality::Draft => reduced(view, cpu_draft_factor(view.width, view.height)),
        };
        let view = &view;
        let mut copies = Vec::with_capacity(planes.len());
        let mut kept = HashMap::with_capacity(planes.len());
        for (plane, _, _) in planes {
            let id = Arc::as_ptr(plane) as usize;
            let cached = self
                .cpu_planes
                .remove(&id)
                .filter(|copy| copy.plane.upgrade().is_some_and(|p| Arc::ptr_eq(&p, plane)));
            let rgba16f = match cached {
                Some(copy) => copy.rgba16f,
                None => Arc::new(self.compositor.read_plane_rgba16f(plane)?),
            };
            copies.push(Arc::clone(&rgba16f));
            kept.insert(
                id,
                CpuPlane {
                    plane: Arc::downgrade(plane),
                    rgba16f,
                },
            );
        }
        self.cpu_planes = kept;
        let references: Vec<ReferencePlane<'_>> = planes
            .iter()
            .zip(&copies)
            .map(|((plane, placement, correction), rgba16f)| ReferencePlane {
                width: plane.width(),
                height: plane.height(),
                rgba16f,
                placement: *placement,
                correction: *correction,
            })
            .collect();
        let threads = std::thread::available_parallelism().map_or(4, usize::from);
        let rgba8 = compose_reference_parallel(view, &references, threads);
        self.cpu_fallback_frames += 1;
        Ok((
            FrameImage::Cpu {
                width: view.width,
                height: view.height,
                rgba8,
            },
            *view,
        ))
    }

    /// Reads a composed frame's pixels as tightly packed RGBA8 (tests,
    /// benchmarks and snapshots; a GPU frame must come from
    /// [`Self::compose_readable`]).
    pub fn read_frame(&self, frame: &ComposedFrame) -> Result<Vec<u8>, RenderError> {
        match &frame.image {
            FrameImage::Gpu(texture) => self.compositor.read_rgba8(texture),
            FrameImage::Cpu { rgba8, .. } => Ok(rgba8.clone()),
        }
    }

    pub fn compositor(&self) -> &TiledCompositor {
        &self.compositor
    }

    pub fn stats(&self) -> DevelopStats {
        let service = self.service.stats();
        DevelopStats {
            report: self.report,
            runs: StageRuns {
                source: service.source_runs,
                ..self.runs
            },
            pending: self.service.pending(),
            gpu: self.gpu.stats(),
            service,
            rejected_presentations: self.rejected_presentations,
            first_frame_after: self.first_frame_after,
            view_generation: self.view_generation,
            cpu_fallback_frames: self.cpu_fallback_frames,
            readbacks: self.compositor.readbacks(),
            frame_pool: self.compositor.frame_pool(),
            histogram_readbacks: self.compositor.histogram_readbacks(),
        }
    }

    /// Stops the background threads without waiting for them.
    pub fn request_shutdown(&self) {
        self.compositor.clear_film_cache(self.film_scope.id);
        self.service.request_shutdown();
    }

    /// Stops and joins the background threads.
    pub fn shutdown(self) {
        self.service.shutdown();
    }

    /// Stops the background threads and hands them over without waiting
    /// ([`DevelopService::stop_threads`]).
    pub fn stop_threads(self) -> Vec<std::thread::JoinHandle<()>> {
        self.service.stop_threads()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image_domain::{TemperatureTint, ToneAdjustments};

    #[test]
    fn a_stale_tile_never_replaces_a_current_one() {
        let as_shot = WhiteBalanceKey::of(WhiteBalance::AsShot);
        let warm = WhiteBalanceKey::of(WhiteBalance::Custom(TemperatureTint::new(6500.0, 0.0)));
        let cool = WhiteBalanceKey::of(WhiteBalance::Custom(TemperatureTint::new(3200.0, 0.0)));
        // The settled (current) version is resident; a draft-era tile
        // developed under an earlier white balance arrives late.
        assert!(!admits_tile(as_shot, Some(warm), warm));
        // A current tile replaces a stale one, or fills a gap.
        assert!(admits_tile(warm, Some(as_shot), warm));
        assert!(admits_tile(warm, None, warm));
        assert!(admits_tile(warm, Some(warm), warm));
        // A stale tile may stand in (drawn corrected) where nothing current
        // is resident.
        assert!(admits_tile(as_shot, None, warm));
        assert!(admits_tile(cool, Some(as_shot), warm));
    }

    #[test]
    fn a_cpu_fallback_draft_is_reduced_onto_the_same_image() {
        assert_eq!(cpu_draft_factor(1200, 800), 1);
        assert_eq!(cpu_draft_factor(1920, 1040), 1);
        assert_eq!(cpu_draft_factor(5120, 2880), 3);
        assert_eq!(cpu_draft_factor(10240, 2880), 4);
        let view = ComposeView {
            width: 5120,
            height: 2880,
            screen_to_stored: [0.8, 0.1, -0.1, 0.8, 300.0, -40.0].into(),
            exposure_scale: 1.0,
            tone_curve: None,
            tone: ToneAdjustments::IDENTITY,
            clip: Some([100.0, 0.0, 5000.0, 2880.0]),
            lut: None,
            curves: None,
            grading: None,
            vignettes: Vignettes::OFF,
            profile: None,
            output: image_domain::OutputSpace::Srgb,
        };
        let small = reduced(&view, 3);
        assert_eq!((small.width, small.height), (1707, 960));
        assert_eq!(small.clip, Some([100.0 / 3.0, 0.0, 5000.0 / 3.0, 960.0]));
        let stored = |view: &ComposeView, point: (f64, f64)| {
            view.screen_to_stored.apply(point).expect("affine")
        };
        // A reduced pixel's centre is the centre of the 3×3 it covers.
        let (x, y) = stored(&small, (10.5, 20.5));
        let (fx, fy) = stored(&view, (31.5, 61.5));
        assert!((x - fx).abs() < 1e-9 && (y - fy).abs() < 1e-9);
        assert_eq!(reduced(&view, 1), view);
    }
}
