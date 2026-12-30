//! The Develop view in the desktop app (#51) and stepping between photos
//! (#52).
//!
//! [`DevelopController`] owns a [`DevelopPool`]: the [`DevelopView`] of the
//! open photo plus prefetched or recently shown neighbours. It connects the
//! pool to Slint: it creates it when the renderer is set up, sizes it from
//! the viewport, routes pointer, scroll, pinch and key input to the open
//! photo, pumps finished planes and tiles on a timer (which also lets the
//! pool start the next decode), and composes a new frame (admitted against
//! the #38 edit session) whenever the view, the edits or the resident tiles
//! change. Until a photo's first frame is composed, its stand-in (see
//! [`standins`]) or the Library's thumbnail is shown.
//!
//! While two photos are compared (#57, see [`compare`]) the pool's compare
//! companion is shown in a second pane with its own frame session, and
//! input goes to the pane it came from (keys to the active pane), with the
//! other pane following when the two are linked.
//!
//! The white balance eyedropper (#59) arms with W or the panel's Pick
//! button: the next click on the open photo (not the compare candidate)
//! reports the neutralising temperature and tint through
//! [`WhiteBalanceEvent`]; Esc cancels. The photo's own As Shot and Auto
//! values are reported the same way once it is open.

pub mod compare;
pub(crate) mod corrections;
pub mod histogram;
pub mod input;
pub(crate) mod panel;
pub mod panel_layout;
pub(crate) mod session_zoom;
pub mod standins;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};

use develop_pyramid::{
    Framing, LevelRect, Orientation, PresentationKey, Quality, RectF, ViewState,
};
use image_domain::{
    Dimensions, EditParameters, FalloffPreview, FrameIdentity, MaskOverlay, SpatialPreview,
    TemperatureTint, WhiteBalance,
};
use preview_service::develop::{
    ComposeOutcome, ComposeReport, DevelopPool, DevelopStats, DevelopView, FrameHistogram,
    FrameImage, FrameMode, OpenedImage, PhotoRequest, PoolConfig, PoolStats, Shown, SourceVariant,
};
use slint::{ComponentHandle, Model};
use viewport_renderer::{ClippingOverlay, SpotVisualise, TiledCompositor};

#[cfg(feature = "diagnostics-overlay")]
use crate::diagnostics::DiagnosticsController;
use crate::edits::PhotoWhiteBalance;
use crate::state::AppState;
use crate::{
    AppWindow, AvailabilityStatus, CompareState, DetailPreview, DevelopInput, HistogramState,
    LayoutState, LibraryState, Palette, PanelLayoutState, WhiteBalanceState, output_dimensions,
    set_unavailable, set_unavailable_because,
};
use input::{ViewInput, ViewTarget};
use preview_service::standin::StandinRequest;
use standins::Standins;

/// How often finished planes and tiles are collected and the draft → settled
/// transition is checked.
const PUMP_INTERVAL: Duration = Duration::from_millis(16);

/// How long a photo on a network drive must stay open before its RAW is
/// read (#526). Reading a large RAW over the network takes seconds and
/// cannot be stopped, so photos passed while stepping must not start one.
/// Deliberate steps come about 250 to 350 ms apart; 400 ms lets them pass,
/// and adds little to a read that takes seconds while the saved preview
/// shows. A zoom or an edit reads at once.
pub const NETWORK_PAUSE: Duration = Duration::from_millis(400);

/// How long the Loupe waits on an edited photo shown without its edits (no
/// saved preview, no developed tile of its own) before it reads the RAW to
/// show them (#526): the same as the pool's rapid-stepping dwell, so a held
/// arrow key reads none. On a network drive it waits [`NETWORK_PAUSE`].
pub const LOUPE_EDITS_PAUSE: Duration = Duration::from_millis(150);

/// How long the crop tool's view takes to glide to a new fit.
const CROP_FIT_EASE: Duration = Duration::from_millis(160);

/// Set to print when the stand-in, the first draft and the first settled
/// frame reach the screen, timed from the step to the photo (or the
/// renderer starting), and the native window properties (see
/// [`crate::window_chrome`]).
fn trace_variable() -> Option<std::ffi::OsString> {
    lysarkiv_env::var_os("LYSARKIV_DEVELOP_TRACE")
}

/// Whether `LYSARKIV_DEVELOP_TRACE` asks for stderr milestones.
pub fn trace_enabled() -> bool {
    trace_variable().is_some_and(|value| !value.is_empty())
}

/// Whether `LYSARKIV_DEVELOP_TRACE=frames` also asks for a line per
/// frame composed and per stand-in shown (#196).
fn trace_frames() -> bool {
    trace_variable().is_some_and(|value| value == "frames")
}

/// Opt-in stderr milestones for measuring the real app by hand.
#[derive(Debug, Default)]
struct Trace {
    started: Option<Instant>,
    /// "prefetched" or "cold", once the pool has the photo.
    kind: &'static str,
    standin: bool,
    drafted: bool,
    settled: bool,
}

impl Trace {
    fn start(&mut self) {
        *self = Self {
            started: trace_enabled().then(Instant::now),
            ..Self::default()
        };
    }

    fn elapsed_ms(&self) -> Option<f64> {
        self.started
            .map(|started| started.elapsed().as_secs_f64() * 1000.0)
    }

    fn shown(&mut self, shown: Shown) {
        self.kind = match shown {
            Shown::Prefetched { draft: true } => "prefetched",
            Shown::Prefetched { draft: false } => "prefetching",
            Shown::Cold => "cold",
            Shown::Unchanged => return,
        };
    }

    fn standin(&mut self, source: &str) {
        let Some(elapsed) = self.elapsed_ms() else {
            return;
        };
        if !self.standin && !self.drafted {
            self.standin = true;
            eprintln!("develop: stand-in ({source}) after {elapsed:.0} ms");
        }
    }

    /// `frames` tracing: the stand-in shown, its size and where `contain`
    /// draws it in the viewport (physical px).
    fn standin_frame(&self, source: &str, size: (u32, u32), viewport: Option<(u32, u32)>) {
        let Some(elapsed) = self.elapsed_ms().filter(|_| trace_frames()) else {
            return;
        };
        let drawn = viewport
            .filter(|_| size.0 > 0 && size.1 > 0)
            .map(|(width, height)| {
                let scale = (f64::from(width) / f64::from(size.0))
                    .min(f64::from(height) / f64::from(size.1));
                let drawn = (f64::from(size.0) * scale, f64::from(size.1) * scale);
                format!(
                    "[{:.0},{:.0} {:.0}x{:.0}]",
                    (f64::from(width) - drawn.0) * 0.5,
                    (f64::from(height) - drawn.1) * 0.5,
                    drawn.0,
                    drawn.1
                )
            })
            .unwrap_or_default();
        eprintln!(
            "develop: stand-in +{elapsed:.0} ms {source} {}x{} drawn {drawn} in {viewport:?}",
            size.0, size.1
        );
    }

    /// `frames` tracing: one line per composed frame: its identity, level,
    /// quality and resident tiles, where the photo lies in the viewport
    /// (physical px) and what became of it (`shown`).
    fn frame(
        &self,
        identity: FrameIdentity,
        report: &ComposeReport,
        view: Option<&ViewState>,
        shown: &str,
    ) {
        let Some(elapsed) = self.elapsed_ms().filter(|_| trace_frames()) else {
            return;
        };
        let photo = view
            .map(|view| {
                let (width, height) = view.image_size();
                let from = view.image_to_screen((0.0, 0.0));
                let to = view.image_to_screen((width, height));
                format!(
                    "[{:.0},{:.0} {:.0}x{:.0}] in {:?}",
                    from.0,
                    from.1,
                    to.0 - from.0,
                    to.1 - from.1,
                    view.viewport()
                )
            })
            .unwrap_or_default();
        eprintln!(
            "develop: frame +{elapsed:.0} ms {identity} {} {:?} tiles {}/{} draws {} zoom {:.4} \
             photo {photo} {shown}",
            report.target.label(),
            report.quality,
            report.visible_resident,
            report.visible_tiles,
            report.draws,
            report.zoom,
        );
    }

    /// `summary` is the edit summary, which the status chip leaves out
    /// (#344).
    fn presented(&mut self, identity: FrameIdentity, report: &ComposeReport, summary: &str) {
        let Some(elapsed) = self.elapsed_ms() else {
            return;
        };
        let draft = is_draft(report);
        let level = format!("{:?}", report.target);
        if !self.drafted {
            self.drafted = true;
            eprintln!(
                "develop: first frame after {elapsed:.0} ms ({}, target {level}, {}, {identity}) \
                 edits: {}",
                if draft { "draft" } else { "settled" },
                self.kind,
                if summary.is_empty() {
                    "as shot"
                } else {
                    summary
                },
            );
        }
        if !draft && !self.settled {
            self.settled = true;
            eprintln!(
                "develop: settled after {elapsed:.0} ms (target {level}, {}, {identity})",
                self.kind
            );
        }
    }
}

/// A headless check's stand-in for a developed photo.
#[derive(Clone, Copy, Debug)]
pub struct TestPhoto {
    pub stored: (u32, u32),
    pub orientation: Orientation,
    pub default_crop: Option<LevelRect>,
    /// The file's embedded lens distortion profile (#92); applied while
    /// the edits' process corrects it.
    pub lens: Option<image_domain::LensDistortion>,
    /// The file's dynamic range setting (#174); its baseline applies while
    /// the edits' process compensates it.
    pub dynamic_range: Option<raw_loader::AsShotDynamicRange>,
    /// Whether the file has a usable lateral chromatic aberration profile
    /// (#167).
    pub chromatic: bool,
}

impl DevelopController {
    pub fn set_test_photo(&self, photo: TestPhoto) {
        self.test_photo.set(Some(photo));
        self.apply_test_session_zoom();
    }

    pub fn clear_test_photo(&self) {
        self.test_photo.set(None);
        self.test_view.set(None);
    }

    /// Headless checks with a GPU adapter: the pool the renderer would
    /// start, on `compositor` instead of Slint's device.
    pub fn start_on(&self, compositor: Arc<TiledCompositor>) {
        self.start_pool(compositor);
    }

    /// One frame and one pump timer tick, as the window would run them.
    pub fn pump(&self) {
        self.before_rendering();
        self.tick();
    }
}

/// What Develop prepares around the photo it opens: the neighbours to
/// prefetch and the stand-ins to decode, nearest first, and the Library's
/// thumbnail to show until the photo's own stand-in is ready.
#[derive(Default)]
pub struct Surroundings {
    pub version: Option<catalog_sqlite::Version>,
    pub prefetch: Vec<PhotoRequest>,
    pub standins: Vec<StandinRequest>,
    pub thumbnail: Option<slint::Image>,
    /// Whether the thumbnail shows the photo's develop edits (#108): it
    /// then stays until the first frame, as the embedded preview does not.
    pub developed_thumbnail: bool,
    /// The catalogued photo, when its original is offline (#227, step 3):
    /// it opens read-only from its offline preview (or thumbnail), never
    /// decoded, its edits read by id.
    pub offline: Option<catalog_sqlite::PhotoId>,
    /// Its original is on a network drive (#526): its RAW is read after
    /// [`NETWORK_PAUSE`] on it, or at once for a zoom or an edit.
    pub network: bool,
    /// The open photo's [`standins::look_of`] its stored edits, so a
    /// stand-in kept under other edits is not shown (#526).
    pub look: Option<u64>,
    /// Whether the open photo's own settings change its look
    /// ([`library_index::shows_develop_edits`]): its camera preview would
    /// show it unedited, so it is never its stand-in (#526).
    pub edited: bool,
}

impl Surroundings {
    /// Shows the Library's thumbnail (and whether it is developed) until
    /// the photo's first frame.
    pub fn set_thumbnail(&mut self, thumbnail: Option<(slint::Image, bool)>) {
        self.developed_thumbnail = thumbnail.as_ref().is_some_and(|thumbnail| thumbnail.1);
        self.thumbnail = thumbnail.map(|thumbnail| thumbnail.0);
    }
}

type WhiteBalanceListener = Rc<dyn Fn(WhiteBalanceEvent)>;

/// White balance news for the edit controller.
#[derive(Debug)]
pub enum WhiteBalanceEvent {
    /// The open photo's own As Shot and Auto values.
    Photo(PhotoWhiteBalance),
    /// An eyedropper pick: the neutralising values, or why there are none.
    Picked(Result<TemperatureTint, String>),
    /// Option held while picking (#381): the values under the pointer to
    /// show without recording them, or `None` to show the edit again.
    Preview(Option<TemperatureTint>),
}

/// The photo's own white balances from its camera model.
pub fn photo_white_balance(opened: &OpenedImage) -> Option<PhotoWhiteBalance> {
    let model = &opened.white_balance;
    Some(PhotoWhiteBalance {
        as_shot: model.as_shot()?,
        auto: model.temperature_tint_of(WhiteBalance::Auto),
    })
}

/// Gives input handlers the input state and the view, if one is open.
pub trait InputHost {
    /// Runs `action` on the view in `pane` (0 the open photo, 1 the compare
    /// candidate), or on the active pane for `None` (keys and menus).
    fn with_view(
        &self,
        pane: Option<usize>,
        action: &mut dyn FnMut(&mut ViewInput, &mut dyn ViewTarget),
    );

    /// A press or a zoom button in `pane` makes it the active side of a
    /// comparison.
    fn pane_pressed(&self, _pane: usize) {}

    /// A zoom past Fit was asked for: the photo's RAW is needed (#526).
    fn zoom_wanted(&self) {}
}

/// The pane a pointer callback came from.
fn pointer_pane(input: &DevelopInput<'_>) -> Option<usize> {
    usize::try_from(input.get_pointer_pane()).ok()
}

/// Routes the `DevelopInput` callbacks to `host`.
pub fn install_input(app: &AppWindow, host: Rc<dyn InputHost>) {
    let input = app.global::<DevelopInput>();
    let to = |host: &Rc<dyn InputHost>| Rc::downgrade(host);
    let weak = to(&host);
    input.on_pane_pressed(move |pane| {
        if let (Some(host), Ok(pane)) = (weak.upgrade(), usize::try_from(pane)) {
            host.pane_pressed(pane);
        }
    });
    let (weak, ui) = (to(&host), app.as_weak());
    let pane = move || {
        ui.upgrade()
            .and_then(|app| pointer_pane(&app.global::<DevelopInput>()))
    };
    // Click-to-zoom, Z and the presets glide (#71) for the theme's motion
    // token, read per gesture so Reduce Motion applies at once.
    let ui = app.as_weak();
    let motion = move || {
        ui.upgrade()
            .map_or(Duration::ZERO, |app| crate::motion::zoom_ease(&app))
    };
    let pointer = pane.clone();
    input.on_pointer_down(move |x, y| {
        if let Some(host) = weak.upgrade() {
            host.with_view(pointer(), &mut |input, _| {
                input.pointer_down(f64::from(x), f64::from(y));
            });
        }
    });
    let (weak, pointer) = (to(&host), pane.clone());
    input.on_pointer_move(move |x, y| {
        if let Some(host) = weak.upgrade() {
            host.with_view(pointer(), &mut |input, view| {
                input.pointer_move(view, f64::from(x), f64::from(y));
            });
        }
    });
    let (weak, pointer, glide) = (to(&host), pane.clone(), motion.clone());
    input.on_pointer_up(move |x, y| {
        if let Some(host) = weak.upgrade() {
            // A click zooms in (or pans, once zoomed).
            host.zoom_wanted();
            let glide = glide();
            host.with_view(pointer(), &mut |input, view| {
                input.set_motion(glide);
                input.pointer_up(view, f64::from(x), f64::from(y));
            });
        }
    });
    let (weak, pointer) = (to(&host), pane.clone());
    input.on_pointer_cancel(move || {
        if let Some(host) = weak.upgrade() {
            host.with_view(pointer(), &mut |input, _| input.pointer_cancel());
        }
    });
    let (weak, pointer) = (to(&host), pane.clone());
    input.on_pointer_exit(move || {
        if let Some(host) = weak.upgrade() {
            host.with_view(pointer(), &mut |input, _| input.pointer_exit());
        }
    });
    let (weak, pointer) = (to(&host), pane.clone());
    input.on_scroll(move |x, y, dx, dy, shift| {
        if let Some(host) = weak.upgrade() {
            host.with_view(pointer(), &mut |input, view| {
                let at = (f64::from(x), f64::from(y));
                input.scroll(view, at, (f64::from(dx), f64::from(dy)), shift);
            });
        }
    });
    let (weak, pointer) = (to(&host), pane.clone());
    input.on_pinch(move |factor, x, y| {
        if let Some(host) = weak.upgrade() {
            host.zoom_wanted();
            host.with_view(pointer(), &mut |input, view| {
                input.pinch(view, f64::from(factor), f64::from(x), f64::from(y));
            });
        }
    });
    input.on_pinch_end(|| {});
    let (weak, glide) = (to(&host), motion.clone());
    input.on_preset(move |name| {
        if let Some(host) = weak.upgrade() {
            if name != "fit" {
                host.zoom_wanted();
            }
            let glide = glide();
            host.with_view(None, &mut |input, view| {
                input.set_motion(glide);
                input.preset(view, &name);
            });
        }
    });
    let weak = to(&host);
    input.on_toggle_zoom(move || {
        if let Some(host) = weak.upgrade() {
            host.zoom_wanted();
            let glide = motion();
            host.with_view(None, &mut |input, view| {
                input.set_motion(glide);
                input.toggle_zoom(view);
            });
        }
    });
}

/// Publishes the zoom label, active preset and quality badge.
pub fn publish_view(app: &AppWindow, view: &ViewState, draft: bool) {
    let input = app.global::<DevelopInput>();
    let (label, preset) = zoom_label(view);
    input.set_zoom_label(label.into());
    input.set_active_preset(preset.into());
    input.set_zoomed(!view.is_fit());
    input.set_draft(draft);
    input.set_ready(true);
}

/// The zoom bar's label and active preset ("fit", "half", "full" or "").
pub fn zoom_label(view: &ViewState) -> (String, &'static str) {
    let zoom = view.zoom();
    let percent = if zoom < 0.1 {
        format!("{:.1}%", zoom * 100.0)
    } else {
        format!("{:.0}%", zoom * 100.0)
    };
    let (label, preset) = if view.is_fit() {
        (format!("Fit {percent}"), "fit")
    } else if (zoom - 0.5).abs() < 1e-9 {
        (percent, "half")
    } else if (zoom - 1.0).abs() < 1e-9 {
        (percent, "full")
    } else {
        (percent, "")
    };
    (label, preset)
}

/// Whether edits need the photo re-opened: an open view developed under
/// another process, or (from process 12, for a file with a chromatic
/// aberration profile) with another Profile corrections setting (#167),
/// cannot show them. `open` is the open view's source variant and whether
/// its file has a usable chromatic aberration profile (`None` while it
/// opens).
pub fn needs_reopen(open: Option<(SourceVariant, Option<bool>)>, edits: EditParameters) -> bool {
    open.is_some_and(|(variant, has_chromatic_profile)| {
        !variant.serves(&edits, has_chromatic_profile)
    })
}

/// The status chip while the photo is on its way, after its RAW is
/// decoded. The chip never shows the edit summary (#344): that is in
/// Develop's panels, `ui.inspect`, the trace and the diagnostics overlay.
pub const DEVELOPING: &str = "Developing";

/// A frame is a draft while the view is moving or visible tiles of the
/// target level are still being developed.
pub fn is_draft(report: &ComposeReport) -> bool {
    report.quality == Quality::Draft || report.visible_resident < report.visible_tiles
}

/// Whether a composed frame waits, unseen, under its photo's stand-in
/// (#196): while nothing of the photo has been shown yet, a frame that is
/// not complete (the binned draft upscaled, or Fit tiles still developing)
/// would show a blocky photo that fills in tile by tile. At Fit the
/// stand-in is the same picture at the same place, so it stays until the
/// frame is complete. Zoomed in, or in the crop tool's whole-frame view,
/// the stand-in no longer matches the view and the frame shows at once.
pub fn holds_under_standin(report: &ComposeReport, view: Option<&ViewState>, crop: bool) -> bool {
    is_draft(report) && !crop && view.is_some_and(ViewState::is_fit)
}

/// How the open photo's first shown frame replaced its stand-in (#196).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Handover {
    /// Incomplete frames composed while the stand-in waited, never shown.
    pub held: u32,
    /// The first frame shown, once one is.
    pub shown: Option<ComposeReport>,
    /// Whether it replaced a stand-in (rather than an empty viewport).
    pub over_standin: bool,
}

/// A composed frame as a Slint image. A GPU frame's texture comes from the
/// compositor's pool, which reuses it once every holder has dropped it, so
/// the returned holder must be kept while the image is on screen (#25).
pub fn frame_image(
    image: FrameImage,
) -> Result<(slint::Image, Option<FrameImage>), slint_render_bridge::BridgeError> {
    match image {
        FrameImage::Gpu(texture) => {
            let shown = slint_render_bridge::import_texture((*texture).clone())?;
            Ok((shown, Some(FrameImage::Gpu(texture))))
        }
        FrameImage::Cpu {
            width,
            height,
            rgba8,
        } => Ok((
            slint_render_bridge::import_rgba8(width, height, &rgba8),
            None,
        )),
    }
}

/// A composed frame's viewport size for Slint's `frame-width`/`-height`.
pub fn frame_size(pixels: u32) -> i32 {
    i32::try_from(pixels).unwrap_or(i32::MAX)
}

/// Told the open photo's view after each presented frame (the crop overlay).
type ViewListener = Rc<dyn Fn(&ViewState)>;
type DecodedListener = Rc<dyn Fn(&Path, &Arc<raw_loader::MosaicSource>)>;
type ReadingListener = Rc<dyn Fn(Option<&Path>)>;

/// Slint frames rendered so far (to the window or offscreen) and how long
/// each took, from `BeforeRendering` to `AfterRendering`.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameClock {
    pub count: u64,
    pub last: Duration,
    pub max: Duration,
    pub total: Duration,
}

impl FrameClock {
    fn record(&mut self, elapsed: Duration) {
        self.count += 1;
        self.last = elapsed;
        self.max = self.max.max(elapsed);
        self.total += elapsed;
    }
}

/// The renderer's state for the control channel (#30).
pub struct RenderReport {
    /// The GPU compositor exists (the first frame has been rendered).
    pub started: bool,
    /// The GPU adapter: name, backend and device type.
    pub adapter: Option<String>,
    pub path: Option<PathBuf>,
    pub opened: bool,
    /// The newest frame request and the frame last shown.
    pub current: Option<FrameIdentity>,
    pub presented: Option<FrameIdentity>,
    /// The open photo's newest frame is shown, settled, with no tile
    /// pending (or no photo is open).
    pub settled: bool,
    pub stats: Option<DevelopStats>,
    pub pool: Option<PoolStats>,
    pub frames: FrameClock,
    /// How the open photo's first frame replaced its stand-in (#196).
    pub handover: Handover,
}

/// What the viewport shows in greys instead of the photo, a view mode
/// (`view.detail_preview`): the sharpening edge mask or detail (#127), Lens
/// ▸ Vignetting's falloff or Effects ▸ Vignette's mask (#189), or what
/// Noise Reduction ▸ Luminance smooths (#321).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewPreview {
    #[default]
    Off,
    Mask,
    Detail,
    Falloff,
    Vignette,
    Noise,
}

impl ViewPreview {
    pub const NAMES: [&str; 6] = ["off", "mask", "detail", "falloff", "vignette", "noise"];

    /// The spatial stage's part of it.
    pub fn spatial(self) -> SpatialPreview {
        match self {
            Self::Mask => SpatialPreview::Mask,
            Self::Detail => SpatialPreview::Detail,
            Self::Noise => SpatialPreview::Noise,
            _ => SpatialPreview::Off,
        }
    }

    /// The final pass's part of it.
    pub fn falloff(self) -> FalloffPreview {
        match self {
            Self::Falloff => FalloffPreview::Lens,
            Self::Vignette => FalloffPreview::Vignette,
            _ => FalloffPreview::Off,
        }
    }
}

/// `view.detail_preview`'s name for `preview`.
pub fn detail_preview_name(preview: ViewPreview) -> &'static str {
    match preview {
        ViewPreview::Off => "off",
        ViewPreview::Mask => "mask",
        ViewPreview::Detail => "detail",
        ViewPreview::Falloff => "falloff",
        ViewPreview::Vignette => "vignette",
        ViewPreview::Noise => "noise",
    }
}

/// The preview `view.detail_preview` names, if any.
pub fn parse_detail_preview(name: &str) -> Option<ViewPreview> {
    match name {
        "off" => Some(ViewPreview::Off),
        "mask" => Some(ViewPreview::Mask),
        "detail" => Some(ViewPreview::Detail),
        "falloff" => Some(ViewPreview::Falloff),
        "vignette" => Some(ViewPreview::Vignette),
        "noise" => Some(ViewPreview::Noise),
        _ => None,
    }
}

pub struct DevelopController {
    this: Weak<DevelopController>,
    app: slint::Weak<AppWindow>,
    /// The photo being developed; `None` until the Library opens one.
    path: RefCell<Option<PathBuf>>,
    version: RefCell<Option<String>>,
    state: Rc<RefCell<AppState>>,
    fatal_error: Rc<RefCell<Option<String>>>,
    /// Created with the renderer; `None` before and after it.
    pool: RefCell<Option<DevelopPool>>,
    /// The pool of a torn-down renderer, kept for a joined shutdown.
    retired: RefCell<Option<DevelopPool>>,
    /// Neighbours of the open photo to prefetch, nearest first.
    prefetch: RefCell<Vec<PhotoRequest>>,
    standins: RefCell<Standins>,
    /// Whether a frame of the open photo has been presented (which hides
    /// the stand-in).
    presented: Cell<bool>,
    /// How the open photo's first frame replaced its stand-in (#196).
    handover: Cell<Handover>,
    /// Counts photos opened, so a stand-in fading out after one is never
    /// hidden from the next.
    opened_photos: Cell<u64>,
    /// Whether only the photo's saved developed preview may replace its
    /// stand-in: the stand-in is the Library's developed thumbnail (#108),
    /// or the photo is edited and its camera preview would show it
    /// unedited (#526).
    developed_standin: Cell<bool>,
    /// What the open photo's stand-in was last (#526): "saved developed
    /// preview", "developed thumbnail", "embedded preview" or "thumbnail".
    standin_source: Cell<&'static str>,
    /// Whether the open photo's original is offline (#227, step 3): it is
    /// shown from its stand-in only, read-only.
    offline: Cell<bool>,
    /// Whether the open photo is on a network drive (#526).
    network: Cell<bool>,
    /// Whether the open photo's RAW may be read now: a zoom or an edit
    /// asked for it, or Develop showed it after the Loupe (#526).
    read_released: Cell<bool>,
    /// Whether the open photo's own settings change its look (#526).
    edited: Cell<bool>,
    /// Whether the stand-in on screen lacks the open photo's edits: an
    /// edited photo shown from its camera's tile, or nothing (#526).
    edits_missing: Cell<bool>,
    /// Whether the stage shows the Loupe, as last seen (#526): the Loupe
    /// reads no RAW until a zoom asks for it.
    in_loupe: Cell<bool>,
    /// The pool texture of the frame on screen (see [`frame_image`]).
    shown_frame: RefCell<Option<FrameImage>>,
    edits: Cell<EditParameters>,
    summary: RefCell<String>,
    input: RefCell<ViewInput>,
    compose_scheduled: Cell<bool>,
    compositor: RefCell<Option<Arc<TiledCompositor>>>,
    trace: RefCell<Trace>,
    /// The compare candidate's pane (#57), while comparing.
    compare: RefCell<Option<compare::CandidatePane>>,
    /// Whether the two panes zoom and pan together.
    linked: Cell<bool>,
    /// The pane keys and menus apply to: 0 the open photo, 1 the candidate.
    active_pane: Cell<usize>,
    /// Frame-session ids for candidates, apart from the open photo's.
    candidate_images: Cell<u64>,
    /// Whether the open photo shows the crop tool's whole-frame view (#61).
    /// It zooms and pans like Develop (#142), without click-to-zoom: the
    /// crop tool owns clicks.
    crop_mode: Cell<bool>,
    /// The sharpening mask or detail, or the vignetting falloff, the
    /// viewport shows instead of the photo (#127, #189); a view mode, never
    /// part of the edits.
    detail_preview: Cell<ViewPreview>,
    /// The spot tool's visualise mode (#131): edges in greys instead of the
    /// photo, to find dust; a view mode, never part of the edits.
    spot_visualise: Cell<SpotVisualise>,
    /// The Masks tool's tint over one mask (#198).
    mask_overlay: Cell<Option<MaskOverlay>>,
    /// The clipping overlay's sides (#144), toggled with J, the View menu
    /// or a histogram triangle; a view mode like `detail_preview`, kept
    /// from photo to photo.
    clipping: Cell<ClippingOverlay>,
    /// The side a hovered histogram triangle shows meanwhile.
    clipping_hover: Cell<ClippingOverlay>,
    /// The histogram the panel shows: its frame and serial.
    published_histogram: Cell<Option<(PresentationKey, u64)>>,
    /// While the open photo re-opens for new edits (#167), the panel keeps
    /// its histogram until the new view's arrives, as the old frame stays
    /// on screen meanwhile: `Some(presented)`, whether the new view has
    /// presented a frame yet.
    held_histogram: Cell<Option<bool>>,
    /// Told the view of every presented frame of the open photo (the crop
    /// overlay follows it).
    view_listener: RefCell<Option<ViewListener>>,
    /// Told the open photo's decoded mosaic once its first frame is shown:
    /// its developed thumbnail renders from it (#291 review).
    decoded_listener: RefCell<Option<DecodedListener>>,
    /// Told when Develop starts or stops reading the open photo's RAW
    /// (#526), and the photo it last said it reads.
    reading_listener: RefCell<Option<ReadingListener>>,
    reading: RefCell<Option<PathBuf>>,
    /// Headless checks have no GPU and so no pool: a stand-in photo
    /// (stored size, orientation, in-camera crop, viewport) whose Fit view
    /// is derived from the edits like the real one.
    test_photo: Cell<Option<TestPhoto>>,
    /// The stand-in photo's view, which input zooms and pans.
    test_view: Cell<Option<ViewState>>,
    restore_zoom: Cell<Option<session_zoom::SavedZoom>>,
    white_balance_listener: RefCell<Option<WhiteBalanceListener>>,
    /// Option held while picking (#381): the photo shows the white balance
    /// under the pointer until it is released.
    white_balance_hold: Cell<bool>,
    /// The values that preview last reported, so a still pointer or an
    /// unusable patch reports nothing new.
    white_balance_previewed: Cell<Option<TemperatureTint>>,
    #[cfg(feature = "diagnostics-overlay")]
    diagnostics: RefCell<DiagnosticsController>,
    /// The identity of the frame last shown.
    presented_identity: Cell<Option<FrameIdentity>>,
    frames: Cell<FrameClock>,
    frame_begun: Cell<Option<Instant>>,
    /// The GPU the renderer runs on, once it has started.
    adapter: RefCell<Option<String>>,
}

impl DevelopController {
    pub fn new(
        app: &AppWindow,
        path: Option<PathBuf>,
        state: Rc<RefCell<AppState>>,
        fatal_error: Rc<RefCell<Option<String>>>,
        edits: EditParameters,
        summary: String,
    ) -> Rc<Self> {
        let weak = app.as_weak();
        let controller = Rc::new_cyclic(|this| Self {
            this: this.clone(),
            app: app.as_weak(),
            path: RefCell::new(path),
            version: RefCell::new(None),
            state,
            fatal_error,
            pool: RefCell::new(None),
            retired: RefCell::new(None),
            prefetch: RefCell::new(Vec::new()),
            standins: RefCell::new(Standins::new()),
            presented: Cell::new(false),
            handover: Cell::new(Handover::default()),
            opened_photos: Cell::new(0),
            developed_standin: Cell::new(false),
            standin_source: Cell::new(""),
            offline: Cell::new(false),
            network: Cell::new(false),
            read_released: Cell::new(false),
            edited: Cell::new(false),
            edits_missing: Cell::new(false),
            in_loupe: Cell::new(false),
            shown_frame: RefCell::new(None),
            edits: Cell::new(edits),
            summary: RefCell::new(summary),
            input: RefCell::new(ViewInput::new(app.window().scale_factor())),
            compose_scheduled: Cell::new(false),
            compositor: RefCell::new(None),
            trace: RefCell::new(Trace::default()),
            compare: RefCell::new(None),
            linked: Cell::new(true),
            active_pane: Cell::new(0),
            candidate_images: Cell::new(compare::FIRST_CANDIDATE_IMAGE),
            crop_mode: Cell::new(false),
            detail_preview: Cell::new(ViewPreview::Off),
            spot_visualise: Cell::new(SpotVisualise::OFF),
            mask_overlay: Cell::new(None),
            clipping: Cell::new(ClippingOverlay::OFF),
            clipping_hover: Cell::new(ClippingOverlay::OFF),
            published_histogram: Cell::new(None),
            held_histogram: Cell::new(None),
            view_listener: RefCell::new(None),
            decoded_listener: RefCell::new(None),
            reading_listener: RefCell::new(None),
            reading: RefCell::new(None),
            test_photo: Cell::new(None),
            test_view: Cell::new(None),
            restore_zoom: Cell::new(None),
            white_balance_listener: RefCell::new(None),
            white_balance_hold: Cell::new(false),
            white_balance_previewed: Cell::new(None),
            #[cfg(feature = "diagnostics-overlay")]
            diagnostics: RefCell::new(DiagnosticsController::default()),
            presented_identity: Cell::new(None),
            frames: Cell::new(FrameClock::default()),
            frame_begun: Cell::new(None),
            adapter: RefCell::new(None),
        });
        if let Some(app) = weak.upgrade() {
            let this = Rc::downgrade(&controller);
            app.global::<HistogramState>().on_hover(move |side, on| {
                let (Some(this), Some(side)) = (this.upgrade(), histogram::parse_side(&side))
                else {
                    return;
                };
                // Moving from one triangle to the other may report the
                // enter before the leave.
                if on {
                    this.set_clipping_hover(side);
                } else if this.clipping_hover.get() == side {
                    this.set_clipping_hover(ClippingOverlay::OFF);
                }
            });
        }
        controller
    }

    /// Connects input, the renderer lifecycle and the pump timer. Keep the
    /// returned timer alive while the window runs.
    pub fn install(
        self: &Rc<Self>,
        app: &AppWindow,
    ) -> Result<slint::Timer, slint::SetRenderingNotifierError> {
        install_input(app, Rc::clone(self) as Rc<dyn InputHost>);
        let weak = Rc::downgrade(self);
        app.window()
            .set_rendering_notifier(move |rendering_state, graphics_api| {
                let Some(this) = weak.upgrade() else {
                    return;
                };
                match rendering_state {
                    slint::RenderingState::RenderingSetup => this.start(graphics_api),
                    slint::RenderingState::BeforeRendering => {
                        this.frame_begun.set(Some(Instant::now()));
                        this.before_rendering();
                    }
                    slint::RenderingState::AfterRendering => this.frame_rendered(),
                    slint::RenderingState::RenderingTeardown => this.teardown(),
                    _ => {}
                }
            })?;
        let timer = slint::Timer::default();
        let weak = Rc::downgrade(self);
        timer.start(slint::TimerMode::Repeated, PUMP_INTERVAL, move || {
            if let Some(this) = weak.upgrade() {
                crate::slow_turns::timed("Develop's frames", || this.tick());
            }
        });
        Ok(timer)
    }

    /// Where white balance news goes (the edit controller).
    pub fn set_white_balance_listener(&self, listener: impl Fn(WhiteBalanceEvent) + 'static) {
        *self.white_balance_listener.borrow_mut() = Some(Rc::new(listener));
    }

    fn notify_white_balance(&self, event: WhiteBalanceEvent) {
        // Cloned out: the listener may call back into this controller.
        let listener = self.white_balance_listener.borrow().clone();
        if let Some(listener) = listener {
            listener(event);
        }
    }

    /// Arms or disarms the white balance eyedropper.
    /// Whether the crop tool is open on the photo.
    pub fn is_crop_mode(&self) -> bool {
        self.crop_mode.get()
    }

    pub fn set_picking(&self, picking: bool) {
        self.input.borrow_mut().set_picking(picking);
        if let Some(app) = self.app.upgrade() {
            app.global::<WhiteBalanceState>().set_picking(picking);
        }
        if !picking {
            self.set_white_balance_hold(false);
        }
    }

    /// Option pressed or released while picking (#381). Held, the photo
    /// shows the white balance under the pointer as it moves; released
    /// (or picking ended), the edit shows again.
    pub fn set_white_balance_hold(&self, held: bool) {
        let held = held && self.is_picking();
        if self.white_balance_hold.replace(held) == held {
            return;
        }
        if held {
            // Where the pointer last was: the candidate's pane previews nothing.
            let pane = self
                .app
                .upgrade()
                .and_then(|app| pointer_pane(&app.global::<DevelopInput>()));
            self.with_view(pane, &mut |_, _| {});
        } else {
            self.preview_white_balance(None);
        }
    }

    /// Reports a held preview's values when they change.
    fn preview_white_balance(&self, values: Option<TemperatureTint>) {
        if self.white_balance_previewed.replace(values) != values {
            self.notify_white_balance(WhiteBalanceEvent::Preview(values));
        }
    }

    pub fn is_picking(&self) -> bool {
        self.input.borrow().is_picking()
    }

    /// New edits from the edit controller (live preview or a committed
    /// step). Only the keyed stages they touch re-run, except that a
    /// process change (undoing or redoing a process update) re-opens the
    /// photo: the process decides the source stage's highlight handling.
    /// From process 12 toggling Profile corrections re-opens a photo with
    /// a chromatic aberration profile too: the correction is applied to
    /// the mosaic (#167).
    /// Whether the edits come from a control still being dragged (#336):
    /// a film look renders as a draft until it is released or rests.
    pub fn set_edit_drag(&self, dragging: bool) {
        if let Some(view) = self
            .pool
            .borrow_mut()
            .as_mut()
            .and_then(DevelopPool::current_mut)
        {
            view.set_edit_drag(dragging);
        }
    }

    /// The edits last given to render, live input included.
    pub fn edits(&self) -> EditParameters {
        self.edits.get()
    }

    pub fn set_edits(&self, edits: EditParameters, summary: String) {
        if edits != self.edits.get()
            && let Some(path) = self.path()
        {
            // Its stand-in shows other edits now (#526).
            self.standins
                .borrow_mut()
                .forget(&path, self.version.borrow().as_deref());
            // An edit needs the RAW.
            self.read_now();
        }
        self.edits.set(edits);
        *self.summary.borrow_mut() = summary;
        if self.offline.get() {
            // Nothing renders: the original is offline.
            return;
        }
        let open = self
            .pool
            .borrow()
            .as_ref()
            .and_then(DevelopPool::current)
            .map(|view| {
                (
                    view.variant(),
                    view.opened().map(|opened| opened.has_chromatic_profile),
                )
            });
        if needs_reopen(open, edits) {
            if let Some(pool) = self.pool.borrow_mut().as_mut() {
                pool.reopen_current(edits);
            }
            self.held_histogram.set(Some(false));
            self.show_detail_preview(ViewPreview::Off);
            self.trace.borrow_mut().start();
            #[cfg(feature = "diagnostics-overlay")]
            self.diagnostics.borrow_mut().reset();
            if let Some(app) = self.app.upgrade() {
                app.set_status_label("Decoding RAW".into());
                app.window().request_redraw();
            }
            return;
        }
        if let Some(pool) = self.pool.borrow_mut().as_mut() {
            pool.set_current_edits(edits);
        }
        self.schedule_compose();
    }

    /// Binds the open photo's camera profile again (#254), and the compare
    /// companion's, once the background has read the folders or the file,
    /// and draws them.
    pub fn rebind_profile(&self) {
        if let Some(pool) = self.pool.borrow_mut().as_mut() {
            pool.rebind_visible_profiles();
        }
        self.schedule_compose();
    }

    /// The status chip while edits render: "Developing" until the photo's
    /// first frame is shown, then nothing (#344).
    pub fn rendering_status(&self) -> &'static str {
        if self.presented.get() { "" } else { DEVELOPING }
    }

    /// Starts timing a step to another photo (for the trace), before its
    /// edits are loaded.
    pub fn begin_step(&self) {
        self.trace.borrow_mut().start();
    }

    /// Develops `path` under `edits` (with its stored process), replacing
    /// the open photo, and prefetches `around` it. A prefetched photo shows
    /// its draft at once; otherwise its stand-in, or the Library thumbnail,
    /// shows until the first frame. The compositor, and so Slint's wgpu
    /// device, is reused; before the renderer is set up the photo opens
    /// when it is.
    pub fn open_photo(
        &self,
        path: PathBuf,
        edits: EditParameters,
        summary: String,
        around: Surroundings,
    ) {
        self.restore_zoom.set(None);
        self.test_view.set(None);
        if let Some(elapsed) = self.trace.borrow().elapsed_ms() {
            eprintln!(
                "develop: step to {} (edits loaded after {elapsed:.1} ms)",
                path.display()
            );
        }
        *self.path.borrow_mut() = Some(path.clone());
        *self.version.borrow_mut() = around
            .version
            .as_ref()
            .map(|version| version.id.to_string());
        self.edits.set(edits);
        *self.summary.borrow_mut() = summary;
        self.show_detail_preview(ViewPreview::Off);
        *self.prefetch.borrow_mut() = around.prefetch;
        self.presented.set(false);
        self.handover.set(Handover::default());
        self.standin_source.set("");
        self.held_histogram.set(None);
        self.opened_photos.set(self.opened_photos.get() + 1);
        let offline = around.offline.is_some();
        self.offline.set(offline);
        self.network.set(around.network);
        self.read_released.set(false);
        if let Some(loupe) = self.stage_loupe() {
            self.in_loupe.set(loupe);
        }
        // Offline, the stand-in is the offline preview, developed if it was
        // rendered with the photo's settings: it is asked for anyway.
        let developed = !offline && around.developed_thumbnail && around.thumbnail.is_some();
        let edited = !offline && around.edited;
        self.edited.set(edited);
        self.edits_missing.set(edited);
        self.developed_standin.set(developed || edited);
        // An edited photo's embedded preview would show it unedited: its
        // stand-in is its saved preview, rendered with its edits at the
        // screen's size, or meanwhile the Library thumbnail (#526).
        let version = self.version.borrow();
        let open = StandinRequest::new(path.clone(), edits.geometry)
            .with_version(version.as_deref())
            .with_look(around.look);
        let open = if developed || edited {
            open.stored_only()
        } else {
            open
        };
        let window = std::iter::once(open).chain(around.standins);
        self.standins.borrow_mut().set_window(window.collect());
        if let Some(app) = self.app.upgrade() {
            let picking = self.is_picking();
            let zoom_in = self.input.borrow().zoom_in();
            let mut input = ViewInput::new(app.window().scale_factor());
            // The next photo's edits replace any held preview.
            self.white_balance_previewed.set(None);
            input.set_picking(picking);
            input.set_zoom_in(zoom_in);
            *self.input.borrow_mut() = input;
            app.global::<DevelopInput>().set_ready(false);
            app.set_viewport_texture(slint::Image::default());
            self.shown_frame.take();
            let standin = self.standins.borrow().get(&path, version.as_deref());
            let saved = self.standins.borrow().developed(&path, version.as_deref());
            match (standin, around.thumbnail) {
                _ if saved.is_some() => {
                    let saved = saved.expect("checked");
                    self.show_standin(&app, saved, "saved developed preview");
                }
                (_, Some(image)) if developed => {
                    self.show_standin(&app, image, "developed thumbnail");
                }
                (Some(image), _) if !edited => {
                    self.show_standin(&app, image, "embedded preview");
                }
                // An edited photo's tile here is the camera's picture: it
                // shows with a note that the edits are not shown yet.
                (_, Some(image)) => self.show_standin(&app, image, "thumbnail"),
                (_, None) => {
                    app.set_standin_visible(false);
                    app.set_standin_image(slint::Image::default());
                    app.set_frame_held(false);
                }
            }
            app.window().request_redraw();
        }
        if offline {
            self.hide_current();
        } else {
            self.show_current();
        }
    }

    /// Whether `path`'s saved developed preview is among the stand-ins.
    pub fn has_saved_standin(&self, path: &Path) -> bool {
        self.standins.borrow().has_developed(path)
    }

    /// What the open photo's stand-in was last, "" before any.
    pub fn standin_source(&self) -> &'static str {
        self.standin_source.get()
    }

    /// Whether the open photo is shown from its offline preview because
    /// its original is offline (#227, step 3).
    pub fn is_offline(&self) -> bool {
        self.offline.get()
    }

    /// Whether the stage shows the Loupe (`Some(true)`) or Develop
    /// (`Some(false)`); `None` while the grid shows.
    fn stage_loupe(&self) -> Option<bool> {
        let app = self.app.upgrade()?;
        (!app.global::<LibraryState>().get_active()).then(|| crate::loupe::active(&app))
    }

    /// Holds the RAW read of a photo just shown (#526). Develop on a local
    /// disk reads at once; on a network drive after [`NETWORK_PAUSE`]. The
    /// Loupe does not read early ([`Self::hold_loupe_read`]). It
    /// prefetches no neighbour. A photo already decoded (parked or
    /// prefetched) shows at once.
    fn hold_read(&self, pool: &mut DevelopPool, now: Instant) {
        let loupe = self.in_loupe.get();
        pool.set_prefetching(!loupe);
        if self.read_released.get() {
            return;
        }
        if loupe {
            self.hold_loupe_read(pool, now);
        } else if self.network.get() {
            pool.delay_visible(now + NETWORK_PAUSE);
        }
    }

    /// The Loupe shows the photo's stand-in and reads its RAW only for a
    /// zoom past it ([`Self::read_now`]) or when Develop takes over (#526).
    /// An edited photo whose stand-in lacks its edits is read after a
    /// pause on it instead, [`LOUPE_EDITS_PAUSE`] or [`NETWORK_PAUSE`], so
    /// its edits show; that read makes its saved preview too.
    fn hold_loupe_read(&self, pool: &mut DevelopPool, now: Instant) {
        pool.release_visible();
        if !self.edits_missing.get() {
            pool.defer_visible();
            return;
        }
        let pause = if self.network.get() {
            NETWORK_PAUSE
        } else {
            LOUPE_EDITS_PAUSE
        };
        pool.delay_visible(now + pause);
    }

    /// Follows the stage while the open photo's read is held (#526):
    /// Develop after the Loupe reads at once, and the Loupe stops
    /// prefetching.
    fn follow_read_hold(&self) {
        let Some(loupe) = self.stage_loupe() else {
            return;
        };
        if loupe == self.in_loupe.get() {
            return;
        }
        self.in_loupe.set(loupe);
        if !loupe {
            self.read_now();
            return;
        }
        if let Some(pool) = self.pool.borrow_mut().as_mut() {
            pool.set_prefetching(false);
            if !self.read_released.get() {
                self.hold_loupe_read(pool, Instant::now());
            }
        }
    }

    /// Reads the open photo's RAW now, ending any hold (#526): a zoom past
    /// its preview or an edit needs it.
    pub fn read_now(&self) {
        self.read_released.set(true);
        // Only a read that was waiting starts now; one already under way
        // keeps its "Developing" chip.
        let mut held = false;
        if let Some(pool) = self.pool.borrow_mut().as_mut() {
            held = pool.visible_held(Instant::now());
            pool.release_visible();
            pool.set_prefetching(!self.in_loupe.get());
        }
        if held
            && !self.presented.get()
            && let Some(app) = self.app.upgrade()
        {
            app.set_status_label("Decoding RAW".into());
        }
    }

    /// Keeps the open photo's RAW read held until at least `until`, as a
    /// longer pause would (checks: a tile that takes longer than the pause).
    pub fn hold_read_until(&self, until: Instant) {
        if let Some(pool) = self.pool.borrow_mut().as_mut() {
            pool.delay_visible(until);
        }
    }

    /// Whether the open photo's RAW read waits on a hold (#526).
    pub fn read_held(&self) -> bool {
        self.pool
            .borrow()
            .as_ref()
            .is_some_and(|pool| pool.visible_held(Instant::now()))
    }

    /// Develops nothing: the open photo's original is offline. The photo
    /// shown before is parked, so it neither composes over the stand-in
    /// nor is decoded again when stepping back to it.
    fn hide_current(&self) {
        if let Some(pool) = self.pool.borrow_mut().as_mut() {
            let neighbours = self.prefetch.borrow().clone();
            pool.hide_current(neighbours);
        }
    }

    fn show_standin(&self, app: &AppWindow, image: slint::Image, source: &'static str) {
        self.standin_source.set(source);
        self.edits_missing.set(
            self.edited.get()
                && !matches!(source, "saved developed preview" | "developed thumbnail"),
        );
        let size = image.size();
        app.set_standin_image(image);
        app.set_standin_visible(true);
        // Its first frame waits under it (see `holds_under_standin`).
        app.set_frame_held(true);
        let mut trace = self.trace.borrow_mut();
        trace.standin(source);
        let viewport = output_dimensions(app)
            .ok()
            .map(|dimensions| (dimensions.width(), dimensions.height()));
        trace.standin_frame(source, (size.width, size.height), viewport);
    }

    fn hide_standin(&self, app: &AppWindow) {
        if app.get_standin_visible() {
            app.set_standin_visible(false);
            app.set_standin_image(slint::Image::default());
        }
    }

    /// The open photo's first frame is shown: it fades in over the
    /// stand-in (`DevelopMetrics.photo-crossfade`, a cut under Reduce Motion),
    /// which is hidden once the fade is over, unless another photo has
    /// opened meanwhile.
    fn hand_over(&self, app: &AppWindow) {
        let listener = self.decoded_listener.borrow().clone();
        if let (Some(listener), Some(path), Some(mosaic)) = (listener, self.path(), self.mosaic()) {
            listener(&path, &mosaic);
        }
        let over_standin = app.get_frame_held();
        let fade = if over_standin {
            crate::motion::photo_crossfade(app)
        } else {
            Duration::ZERO
        };
        app.set_frame_fade(i64::try_from(fade.as_millis()).unwrap_or(i64::MAX));
        app.set_frame_held(false);
        if fade.is_zero() {
            self.hide_standin(app);
            return;
        }
        let (weak, opened) = (self.this.clone(), self.opened_photos.get());
        slint::Timer::single_shot(fade, move || {
            let Some(this) = weak.upgrade() else {
                return;
            };
            if this.opened_photos.get() == opened
                && let Some(app) = this.app.upgrade()
            {
                this.hide_standin(&app);
            }
        });
    }

    /// The photo being developed.
    pub fn path(&self) -> Option<PathBuf> {
        self.path.borrow().clone()
    }

    /// The open photo's decoded mosaic, once it is decoded: its developed
    /// thumbnail renders from it with no second decode (#108).
    pub fn mosaic(&self) -> Option<Arc<raw_loader::MosaicSource>> {
        let path = self.path()?;
        let pool = self.pool.borrow();
        let pool = pool.as_ref()?;
        if pool.current_path()? != path {
            return None;
        }
        pool.current()?.mosaic()
    }

    /// The open photo's stored size, EXIF orientation and in-camera aspect
    /// crop, once it is open: what the crop tool frames.
    pub fn crop_source(&self) -> Option<((u32, u32), Orientation, Option<LevelRect>)> {
        if let Some(photo) = self.test_photo.get() {
            return Some((photo.stored, photo.orientation, photo.default_crop));
        }
        let pool = self.pool.borrow();
        let opened = pool.as_ref()?.current()?.opened()?;
        Some((
            opened.pyramid.developed_size(),
            opened.orientation,
            opened.default_crop,
        ))
    }

    /// The open photo's lens distortion profile, where the process it was
    /// opened for corrects it (#92), whether or not the edits apply it.
    pub fn lens(&self) -> Option<image_domain::LensDistortion> {
        if let Some(photo) = self.test_photo.get() {
            return photo
                .lens
                .filter(|_| self.edits.get().process.corrects_lens_distortion());
        }
        let pool = self.pool.borrow();
        pool.as_ref()?.current()?.opened()?.lens
    }

    /// Which usable lens profiles the open photo's file embeds: distortion
    /// (#92) and lateral chromatic aberration (#167), whatever its process;
    /// `None` until it is open.
    pub fn lens_profiles(&self) -> Option<crate::edits::LensProfiles> {
        if let Some(photo) = self.test_photo.get() {
            return Some(crate::edits::LensProfiles {
                distortion: photo.lens.is_some(),
                chromatic: photo.chromatic,
            });
        }
        let pool = self.pool.borrow();
        let opened = pool.as_ref()?.current()?.opened()?;
        Some(crate::edits::LensProfiles {
            distortion: opened.has_lens_profile,
            chromatic: opened.has_chromatic_profile,
        })
    }

    /// Whether the open source corrects lateral chromatic aberration
    /// (#167): process 12, Profile corrections and the file's profile.
    pub fn corrects_chromatic_aberration(&self) -> bool {
        if let Some(photo) = self.test_photo.get() {
            let edits = self.edits.get();
            return photo.chromatic
                && edits.geometry.profile_corrections
                && edits.process.corrects_lateral_chromatic_aberration();
        }
        let pool = self.pool.borrow();
        pool.as_ref()
            .and_then(DevelopPool::current)
            .and_then(DevelopView::opened)
            .is_some_and(|opened| opened.chromatic_corrected)
    }

    /// The open photo's camera as camera profiles name it (#254), e.g.
    /// "Fujifilm GFX 50R"; `None` until it is open.
    pub fn camera_model(&self) -> Option<String> {
        let pool = self.pool.borrow();
        let opened = pool.as_ref()?.current()?.opened()?;
        Some(camera_profiles::camera_model(
            &opened.metadata.make,
            &opened.metadata.model,
        ))
    }

    /// The DNG rendering the open photo's source applies (#284): whether
    /// its ProfileGainTableMap applies, and the profile the DNG embeds when
    /// its process renders with it (process 14 and later; a chosen profile,
    /// or *None* (#293), replaces it). `None` until it is open.
    pub fn dng_rendering(&self) -> Option<(bool, Option<String>)> {
        let pool = self.pool.borrow();
        let opened = pool.as_ref()?.current()?.opened()?;
        let embedded = opened
            .metadata
            .embedded_profile
            .filter(|_| opened.process.applies_dng_rendering())
            .map(|profile| profile.profile().name().to_owned());
        Some((opened.gain_map_applied, embedded))
    }

    /// The open photo's dynamic range setting (#174), whatever its process;
    /// `None` until it is open and for files that record none.
    pub fn dynamic_range(&self) -> Option<raw_loader::AsShotDynamicRange> {
        if let Some(photo) = self.test_photo.get() {
            return photo.dynamic_range;
        }
        let pool = self.pool.borrow();
        pool.as_ref()?.current()?.opened()?.metadata.dynamic_range
    }

    /// The baseline exposure the open photo's source applies for its
    /// dynamic range setting (#174): process 8 and later, at DR 200 % or
    /// 400 %.
    pub fn baseline_exposure(&self) -> Option<raw_loader::BaselineExposure> {
        if let Some(photo) = self.test_photo.get() {
            return raw_loader::DynamicRangeCompensation::for_process(self.edits.get().process)
                .baseline(photo.dynamic_range.as_ref());
        }
        let pool = self.pool.borrow();
        pool.as_ref()?.current()?.opened()?.baseline
    }

    /// Shows the crop tool's whole-frame view, or the cropped output.
    pub fn set_crop_mode(&self, on: bool) {
        self.crop_mode.set(on);
        self.test_view.set(None);
        if on {
            // The crop tool owns clicks on the photo.
            self.set_picking(false);
        }
        let mode = if on {
            FrameMode::CropTool
        } else {
            FrameMode::Output
        };
        if let Some(view) = self
            .pool
            .borrow_mut()
            .as_mut()
            .and_then(DevelopPool::current_mut)
        {
            view.set_frame_mode(mode);
        }
        self.schedule_compose();
    }

    /// Shows the open photo's sharpening edge mask or detail, or its
    /// vignetting falloff, in greys instead of the photo, or the photo
    /// again (`Off`). Only the spatial and final stages re-run (the final
    /// pass alone for the falloff); a photo with no spatial stage (process
    /// 5) shows itself for the sharpening previews, one before process 10
    /// for Lens ▸ Vignetting's.
    pub fn set_detail_preview(&self, preview: ViewPreview) {
        if preview == self.detail_preview.get() {
            return;
        }
        if let Some(view) = self
            .pool
            .borrow_mut()
            .as_mut()
            .and_then(DevelopPool::current_mut)
        {
            view.set_detail_preview(preview.spatial());
            view.set_falloff_preview(preview.falloff());
        }
        self.show_detail_preview(preview);
        self.schedule_compose();
    }

    pub fn detail_preview(&self) -> ViewPreview {
        self.detail_preview.get()
    }

    /// Records `preview` and mirrors it into the UI (the View menu check).
    fn show_detail_preview(&self, preview: ViewPreview) {
        self.detail_preview.set(preview);
        if let Some(app) = self.app.upgrade() {
            let global = app.global::<DetailPreview>();
            global.set_mode(detail_preview_name(preview).into());
            global.set_mask_checked(preview == ViewPreview::Mask);
        }
    }

    /// The clipping overlay's sides as toggled (J, the View menu, a
    /// triangle click), without a hover.
    pub fn clipping(&self) -> ClippingOverlay {
        self.clipping.get()
    }

    /// The sides the viewport shows: the toggled ones and a hovered
    /// triangle's.
    pub fn shown_clipping(&self) -> ClippingOverlay {
        self.clipping.get().union(self.clipping_hover.get())
    }

    /// Shows blown highlights and crushed shadows over the open photo
    /// (#144): only the viewport's presentation changes, never the edits
    /// or an export.
    pub fn set_clipping(&self, sides: ClippingOverlay) {
        self.clipping.set(sides);
        self.show_clipping();
    }

    /// Shows `side` while the pointer is on its histogram triangle; `OFF`
    /// once it leaves.
    pub fn set_clipping_hover(&self, side: ClippingOverlay) {
        self.clipping_hover.set(side);
        self.show_clipping();
    }

    /// Shows the open photo's edges in greys (the spot tool's visualise
    /// mode, #131), or the photo again; only the presentation changes.
    pub fn set_spot_visualise(&self, visualise: SpotVisualise) {
        if visualise == self.spot_visualise.get() {
            return;
        }
        self.spot_visualise.set(visualise);
        self.sync_view_modes();
        self.schedule_compose();
    }

    pub fn spot_visualise(&self) -> SpotVisualise {
        self.spot_visualise.get()
    }

    /// Tints one mask's weight over the open photo (the Masks tool's
    /// overlay, #198), or nothing; only the presentation changes.
    pub fn set_mask_overlay(&self, overlay: Option<MaskOverlay>) {
        if overlay == self.mask_overlay.get() {
            return;
        }
        self.mask_overlay.set(overlay);
        self.sync_view_modes();
        self.schedule_compose();
    }

    pub fn mask_overlay(&self) -> Option<MaskOverlay> {
        self.mask_overlay.get()
    }

    /// Mirrors the overlay into the UI and the open photo's view.
    fn show_clipping(&self) {
        if let Some(app) = self.app.upgrade() {
            self.publish_clipping(&app);
        }
        self.sync_view_modes();
        self.schedule_compose();
    }

    fn publish_clipping(&self, app: &AppWindow) {
        let shown = self.shown_clipping();
        let state = app.global::<HistogramState>();
        state.set_show_highlights(shown.highlights);
        state.set_show_shadows(shown.shadows);
        state.set_overlay_checked(!self.clipping.get().is_off());
    }

    /// Whether the Develop panel shows the histogram: Develop is showing
    /// (not the Loupe, whose side panel is its Info panel, #190), with its
    /// side panel open and the histogram shown and expanded.
    fn histogram_visible(app: &AppWindow) -> bool {
        let layout = app.global::<LayoutState>();
        !app.global::<LibraryState>().get_active()
            && !app.global::<crate::LoupeState>().get_active()
            && layout.get_side_panel()
            && app.global::<PanelLayoutState>().get_histogram_shown()
            && layout.get_collapsed().row_data(0) != Some(true)
    }

    /// Gives the open photo's view the panel's histogram and the overlay:
    /// the pool's current view changes from photo to photo.
    fn sync_view_modes(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let histogram = Self::histogram_visible(&app);
        if !histogram && !self.clipping_hover.replace(ClippingOverlay::OFF).is_off() {
            self.publish_clipping(&app);
        }
        // The Loupe shares Develop's renderer, zoom and pan.
        let cache_film = !app.global::<LibraryState>().get_active()
            && !app.global::<crate::SurveyState>().get_active();
        let mut pool = self.pool.borrow_mut();
        Self::sync_surround(&app, pool.as_mut());
        let Some(pool) = pool.as_mut() else { return };
        if let Some(view) = pool.companion_mut() {
            view.set_film_cache_enabled(cache_film);
        }
        if let Some(view) = pool.current_mut() {
            view.set_film_cache_enabled(cache_film);
            view.set_histogram_enabled(histogram);
            view.set_clipping_overlay(self.shown_clipping());
            view.set_spot_visualise(self.spot_visualise.get());
            view.set_mask_overlay(self.mask_overlay.get());
        }
    }

    /// Gives the renderer the theme's surround (`Palette.surround`) to show
    /// around the photo.
    fn sync_surround(app: &AppWindow, pool: Option<&mut DevelopPool>) {
        let surround = app.global::<Palette>().get_surround();
        if let Some(pool) = pool {
            pool.set_letterbox([surround.red(), surround.green(), surround.blue()]);
        }
    }

    /// The colour the renderer draws around the photo, once it runs.
    pub fn letterbox(&self) -> Option<[u8; 3]> {
        let compositor = self.compositor.borrow();
        let [r, g, b, _] = compositor.as_ref()?.letterbox();
        Some([r, g, b])
    }

    /// The theme changed (Settings › Appearance): the photo's surround
    /// follows it.
    pub fn theme_changed(&self) {
        if let Some(app) = self.app.upgrade() {
            Self::sync_surround(&app, self.pool.borrow_mut().as_mut());
        }
        self.schedule_compose();
    }

    /// The open photo's current view composed once more into a frame that
    /// can be read back, as width, height and RGBA8 rows: for checks and
    /// headless screenshots, which draw the window without the GPU photo.
    /// Nothing is shown or recorded as presented.
    pub fn read_current_frame(&self) -> Option<(u32, u32, Vec<u8>)> {
        let identity = self.state.borrow().current_identity()?;
        let mut borrowed = self.pool.borrow_mut();
        let view = borrowed.as_mut().and_then(DevelopPool::current_mut)?;
        let frame = {
            let state = self.state.borrow();
            view.compose_readable(identity, |candidate| state.admit(candidate))
                .ok()?
                .ok()?
        };
        let (width, height) = match &frame.image {
            FrameImage::Gpu(texture) => (texture.width(), texture.height()),
            FrameImage::Cpu { width, height, .. } => (*width, *height),
        };
        let rgba8 = view.read_frame(&frame).ok()?;
        Some((width, height, rgba8))
    }

    /// The open photo's latest histogram, if the panel shows one.
    pub fn histogram(&self) -> Option<FrameHistogram> {
        let pool = self.pool.borrow();
        pool.as_ref()?.current()?.histogram().cloned()
    }

    /// Collects a finished histogram and draws it in the panel.
    fn publish_histogram(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let (latest, pending) = {
            let mut pool = self.pool.borrow_mut();
            let Some(view) = pool.as_mut().and_then(DevelopPool::current_mut) else {
                return;
            };
            view.poll_histogram();
            (view.histogram().cloned(), view.histogram_pending())
        };
        if latest.is_none()
            && self
                .held_histogram
                .get()
                .is_some_and(|presented| pending || !presented)
        {
            return;
        }
        self.held_histogram.set(None);
        let id = latest.as_ref().map(|frame| (frame.key, frame.serial));
        if id == self.published_histogram.get() {
            return;
        }
        self.published_histogram.set(id);
        let state = app.global::<HistogramState>();
        let Some(frame) = latest else {
            state.set_ready(false);
            state.set_paths(crate::HistogramPaths::default());
            state.set_summary("".into());
            state.set_highlights_clipped(false);
            state.set_shadows_clipped(false);
            state.set_highlights_label("Highlight clipping".into());
            state.set_shadows_label("Shadow clipping".into());
            return;
        };
        let counts = &frame.histogram;
        let pixels = counts.pixels();
        let colours = histogram::clipping_colours(&app.global::<Palette>());
        state.set_paths(histogram::paths(counts));
        state.set_ready(true);
        let colour = |pixel: slint::Rgba8Pixel| {
            slint::Color::from_argb_u8(pixel.a, pixel.r, pixel.g, pixel.b)
        };
        let highlights = histogram::indicator("Highlight", counts.highlights(), pixels, &colours);
        let shadows = histogram::indicator("Shadow", counts.shadows(), pixels, &colours);
        let [r, g, b, luminance] = counts.means();
        state.set_summary(
            format!(
                "Mean red {r:.0}, green {g:.0}, blue {b:.0}, luminance {luminance:.0} of 255. {}. {}.",
                highlights.label, shadows.label
            )
            .into(),
        );
        state.set_highlights_clipped(highlights.clipped);
        state.set_highlights_color(colour(highlights.colour));
        state.set_highlights_label(highlights.label.into());
        state.set_shadows_clipped(shadows.clipped);
        state.set_shadows_color(colour(shadows.colour));
        state.set_shadows_label(shadows.label.into());
    }

    /// Whether the panel shows the histogram of the frame on screen.
    fn histogram_current(&self, view: &DevelopView) -> bool {
        !view.histogram_pending()
            && self.published_histogram.get()
                == view.histogram().map(|frame| (frame.key, frame.serial))
    }

    /// The open photo's current view.
    pub fn view_state(&self) -> Option<ViewState> {
        if let Some(photo) = self.test_photo.get() {
            let framing = develop_pyramid::Framing::with_lens(
                photo.stored,
                photo.orientation,
                self.edits.get().geometry,
                photo.default_crop,
                self.lens(),
            );
            let image = if self.crop_mode.get() {
                framing.tool_size()
            } else {
                framing.output_size()
            };
            // The viewport as laid out now (the crop toolbar shrinks it).
            let app = self.app.upgrade()?;
            let viewport = (
                app.get_requested_texture_width().max(1) as u32,
                app.get_requested_texture_height().max(1) as u32,
            );
            let size = (f64::from(image.0), f64::from(image.1));
            let view = match self.test_view.get() {
                Some(mut view) if view.image_size() == size => {
                    view.set_viewport(viewport);
                    view
                }
                _ => ViewState::new(image, viewport),
            };
            self.test_view.set(Some(view));
            return Some(view);
        }
        let pool = self.pool.borrow();
        pool.as_ref()?.current()?.view().copied()
    }

    /// The open photo's framing as the view shows it (the live edits).
    pub fn framing(&self) -> Option<Framing> {
        if let Some(photo) = self.test_photo.get() {
            return Some(Framing::with_lens(
                photo.stored,
                photo.orientation,
                self.edits.get().geometry,
                photo.default_crop,
                self.lens(),
            ));
        }
        let pool = self.pool.borrow();
        pool.as_ref()?.current()?.framing()
    }

    /// The Tone Curve's target adjustment tool (#248) on the open photo:
    /// the display values (`0..=1`) around `screen` (physical viewport
    /// pixels) as they enter the curve.
    pub fn pick_tone(&self, screen: (f64, f64)) -> Result<[f32; 3], String> {
        let pool = self.pool.borrow();
        let view = pool
            .as_ref()
            .and_then(|pool| pool.current())
            .ok_or("no photo is open")?;
        view.pick_tone(screen).map_err(|error| match error {
            preview_service::develop::PickError::Develop(error) => {
                format!("reading the tone failed: {error}")
            }
            other => other.to_string(),
        })
    }

    /// The colour range eyedropper (#198 step 6) on the open photo: the
    /// working RGB around `as_shot` (fractions of the as-shot frame).
    pub fn pick_mask_colour(&self, as_shot: (f64, f64)) -> Result<[f32; 3], String> {
        let pool = self.pool.borrow();
        let view = pool
            .as_ref()
            .and_then(|pool| pool.current())
            .ok_or("no photo is open")?;
        view.pick_mask_colour(as_shot).map_err(|error| match error {
            preview_service::develop::PickError::Clipped => {
                "that area is clipped; pick a colour that is not blown out".into()
            }
            preview_service::develop::PickError::NotNeutral => {
                "that area is too dark to read a colour from".into()
            }
            preview_service::develop::PickError::Develop(error) => {
                format!("the colour pick failed: {error}")
            }
            other => other.to_string(),
        })
    }

    /// The crop tool's view fits `bounds` (tool pixels) with room for the
    /// handles and the rotate zone around it (#142, #186), gliding there
    /// when `ease`.
    pub fn set_crop_fit(&self, bounds: RectF, ease: bool) {
        let scale = self
            .app
            .upgrade()
            .map_or(1.0, |app| f64::from(app.window().scale_factor()));
        let margin = crate::crop::FIT_MARGIN * scale;
        if self.test_photo.get().is_some() {
            if let Some(mut view) = self.view_state() {
                view.set_bounds(bounds, margin);
                self.test_view.set(Some(view));
            }
            return;
        }
        let ease = if ease && !crate::motion::reduced() {
            CROP_FIT_EASE
        } else {
            Duration::ZERO
        };
        if let Some(view) = self
            .pool
            .borrow_mut()
            .as_mut()
            .and_then(DevelopPool::current_mut)
        {
            view.set_fit_bounds(bounds, margin, ease);
        }
        self.schedule_compose();
    }

    /// The pointer is at `at` (physical viewport pixels) over the crop
    /// tool, where Z zooms to.
    pub fn hover(&self, at: (f64, f64)) {
        self.input.borrow_mut().hover_at(at);
    }

    /// Calls `listener` with the view of every presented frame.
    pub fn set_view_listener(&self, listener: impl Fn(&ViewState) + 'static) {
        *self.view_listener.borrow_mut() = Some(Rc::new(listener));
    }

    /// Calls `listener` with the open photo's path and decoded mosaic when
    /// its first frame is shown.
    pub fn set_decoded_listener(
        &self,
        listener: impl Fn(&Path, &Arc<raw_loader::MosaicSource>) + 'static,
    ) {
        *self.decoded_listener.borrow_mut() = Some(Rc::new(listener));
    }

    /// Calls `listener` with the open photo's path when its RAW starts
    /// being read, and with `None` once that read ends: its first frame is
    /// shown, it failed, or another photo or none is open (#526).
    pub fn set_reading_listener(&self, listener: impl Fn(Option<&Path>) + 'static) {
        *self.reading_listener.borrow_mut() = Some(Rc::new(listener));
    }

    /// Tells the reading listener when the open photo's read starts or
    /// ends.
    fn report_reading(&self) {
        let path = self.path();
        let reading = path.filter(|path| {
            !self.offline.get()
                && !self.presented.get()
                && self.pool.borrow().as_ref().is_some_and(|pool| {
                    pool.current_path() == Some(path.as_path()) && pool.current_read_started()
                })
        });
        if *self.reading.borrow() == reading {
            return;
        }
        self.reading.replace(reading.clone());
        let listener = self.reading_listener.borrow().clone();
        if let Some(listener) = listener {
            listener(reading.as_deref());
        }
    }

    fn start(&self, graphics_api: &slint::GraphicsAPI<'_>) {
        let compositor = slint_render_bridge::shared_wgpu_context(graphics_api)
            .map_err(|error| error.to_string())
            .and_then(|context| {
                let info = context.device.adapter_info();
                *self.adapter.borrow_mut() = Some(format!(
                    "{} ({:?}, {:?})",
                    info.name, info.backend, info.device_type
                ));
                TiledCompositor::new(context.device, context.queue)
                    .map_err(|error| error.to_string())
            });
        match compositor {
            Ok(compositor) => {
                let compositor = Arc::new(compositor);
                compositor.enable_interactive_film();
                self.start_pool(compositor);
            }
            Err(error) => set_unavailable(&self.app, &self.fatal_error, error),
        }
    }

    /// Creates the pool on `compositor` and shows the open photo.
    fn start_pool(&self, compositor: Arc<TiledCompositor>) {
        *self.compositor.borrow_mut() = Some(Arc::clone(&compositor));
        let mut pool = DevelopPool::new(compositor, PoolConfig::default());
        if let Some(app) = self.app.upgrade() {
            Self::sync_surround(&app, Some(&mut pool));
        }
        *self.pool.borrow_mut() = Some(pool);
        if self.offline.get() {
            self.hide_current();
        } else {
            self.show_current();
        }
    }

    /// Hands the open photo and its neighbours to the pool. A prefetched
    /// photo composes right away.
    fn show_current(&self) {
        let Some(path) = self.path() else {
            return;
        };
        let shown = {
            let mut pool = self.pool.borrow_mut();
            let Some(pool) = pool.as_mut() else {
                return;
            };
            let request = PhotoRequest::new(path, self.edits.get())
                .with_version(self.version.borrow().as_deref());
            let neighbours = self.prefetch.borrow().clone();
            let now = Instant::now();
            let shown = pool.show(request, neighbours, now);
            self.hold_read(pool, now);
            shown
        };
        self.trace.borrow_mut().shown(shown);
        if shown == Shown::Unchanged {
            // The edit controller was replaced; tell it the photo's values.
            let photo = self
                .pool
                .borrow()
                .as_ref()
                .and_then(DevelopPool::current)
                .and_then(DevelopView::opened)
                .and_then(photo_white_balance);
            if let Some(photo) = photo {
                self.notify_white_balance(WhiteBalanceEvent::Photo(photo));
            }
            return;
        }
        #[cfg(feature = "diagnostics-overlay")]
        self.diagnostics.borrow_mut().reset();
        if let Shown::Prefetched { .. } = shown {
            // `opened` re-enters the controller (white balance news, the
            // compare panes' sync), which borrows the pool again (#103).
            let opened = self
                .pool
                .borrow()
                .as_ref()
                .and_then(DevelopPool::current)
                .and_then(DevelopView::opened)
                .cloned();
            if let Some(opened) = opened {
                self.opened(&opened);
            }
            self.compose_if_needed();
        }
    }

    fn before_rendering(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        self.input
            .borrow_mut()
            .set_scale_factor(app.window().scale_factor());
        let Ok(dimensions) = output_dimensions(&app) else {
            return;
        };
        let resized = self
            .pool
            .borrow_mut()
            .as_mut()
            .is_some_and(|pool| pool.set_viewport(dimensions.width(), dimensions.height()));
        if !resized {
            return;
        }
        if let Err(error) = self.state.borrow_mut().resize(dimensions) {
            set_unavailable(&self.app, &self.fatal_error, error.to_string());
            return;
        }
        self.resize_candidate(dimensions);
        self.schedule_compose();
    }

    fn teardown(&self) {
        if let Some(app) = self.app.upgrade() {
            app.set_viewport_texture(slint::Image::default());
            app.global::<CompareState>()
                .set_candidate_texture(slint::Image::default());
        }
        if let Some(pool) = self.pool.borrow_mut().take() {
            pool.request_shutdown();
            // A pool from an earlier teardown is dropped, which detaches
            // its threads.
            *self.retired.borrow_mut() = Some(pool);
        }
        self.shown_frame.take();
        // Background threads of a retired pool may keep the compositor
        // alive for a while; its idle frames need not stay with it.
        if let Some(compositor) = self.compositor.borrow_mut().take() {
            compositor.trim_frame_pool();
        }
    }

    /// Collects finished work, then composes if anything changed or the
    /// view has just settled.
    fn tick(&self) {
        self.collect_standins();
        self.follow_read_hold();
        let pumped = match self.pool.borrow_mut().as_mut() {
            Some(pool) => pool.pump(Instant::now()),
            None => return,
        };
        self.report_reading();
        if let Some(error) = pumped.failed {
            set_unavailable_because(
                &self.app,
                &self.fatal_error,
                error.to_string(),
                error.reason(),
            );
            return;
        }
        if let Some(opened) = pumped.opened {
            self.opened(&opened);
        }
        if let Some(opened) = pumped.companion_opened {
            self.candidate_opened(&opened);
        }
        if let Some(error) = pumped.companion_failed {
            self.candidate_failed_because(&error.to_string(), error.reason());
        }
        self.compose_if_needed();
        self.publish_histogram();
        if let Some(pool) = self.pool.borrow_mut().as_mut() {
            let now = Instant::now();
            for get_view in [DevelopPool::current_mut, DevelopPool::companion_mut] {
                if let Some(view) = get_view(pool)
                    && let Err(error) = view.warm_film_base(now)
                {
                    eprintln!("develop: could not warm the film preview: {error}");
                }
            }
        }
        #[cfg(feature = "diagnostics-overlay")]
        if let (Some(app), Some(pool)) = (self.app.upgrade(), self.pool.borrow().as_ref()) {
            let presented = self.presented_identity.get();
            let summary = self.summary.borrow();
            self.diagnostics
                .borrow_mut()
                .refresh(&app, pool, presented, &summary);
        }
    }

    /// Shows the open photo's stand-in when it arrives before its first
    /// frame (replacing the Library thumbnail).
    fn collect_standins(&self) {
        let path = self.path();
        let version = self.version.borrow();
        let arrived = self
            .standins
            .borrow_mut()
            .drain(path.as_deref().map(|path| (path, version.as_deref())));
        self.show_candidate_standin();
        if arrived.is_none() || self.presented.get() {
            return;
        }
        let Some(path) = path else {
            return;
        };
        let standins = self.standins.borrow();
        // An edited photo shows its Library thumbnail until its saved
        // preview, rendered with its edits, arrives (#526).
        let saved = standins.developed(&path, version.as_deref());
        let (image, source) = if saved.is_some() || self.developed_standin.get() {
            (saved, "saved developed preview")
        } else {
            (standins.get(&path, version.as_deref()), "embedded preview")
        };
        drop(standins);
        if let (Some(app), Some(image)) = (self.app.upgrade(), image) {
            self.show_standin(&app, image, source);
            // Its edits show now: the Loupe need not read it after all,
            // unless the pause is over and the read has started.
            if self.in_loupe.get()
                && !self.read_released.get()
                && !self.edits_missing.get()
                && let Some(pool) = self.pool.borrow_mut().as_mut()
                && pool.visible_held(Instant::now())
            {
                pool.defer_visible();
            }
        }
    }

    /// Whether the Loupe shows an edited photo without its edits and has
    /// not started reading it (#526): its own developed Library tile would
    /// show them.
    pub fn wants_developed_tile(&self) -> bool {
        self.in_loupe.get()
            && self.edits_missing.get()
            && !self.read_released.get()
            && !self.presented.get()
            && self.read_held()
    }

    /// Shows the open photo's developed Library tile, done during the
    /// Loupe's pause on it: its edits show, so its RAW is not read after
    /// all, until a zoom (#526). The tile shows the photo's current
    /// version; [`Self::wants_developed_tile`] is asked first.
    pub fn show_developed_tile(&self, image: slint::Image) {
        if !self.wants_developed_tile() {
            return;
        }
        let Some(app) = self.app.upgrade() else {
            return;
        };
        self.show_standin(&app, image, "developed thumbnail");
        if let Some(pool) = self.pool.borrow_mut().as_mut() {
            pool.defer_visible();
        }
    }

    /// Whether the open photo's stand-in shows it without its edits: the
    /// Loupe then reads it after a pause (#526).
    pub fn edits_missing(&self) -> bool {
        self.edits_missing.get()
    }

    fn opened(&self, opened: &OpenedImage) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let developed = opened.pyramid.developed_size();
        let displayed = opened.orientation.displayed_size(developed);
        let mut label = format!(
            "{} {} | {}x{}",
            opened.metadata.make, opened.metadata.model, displayed.0, displayed.1
        );
        if opened.orientation.exif_value() != 1 {
            label.push_str(&format!(
                " | orientation {}",
                opened.orientation.exif_value()
            ));
        }
        app.set_metadata_label(label.into());
        if let Some(photo) = photo_white_balance(opened) {
            self.notify_white_balance(WhiteBalanceEvent::Photo(photo));
        }
        let request = Dimensions::new(developed.0, developed.1)
            .map_err(|error| error.to_string())
            .and_then(|source| {
                output_dimensions(&app)
                    .and_then(|output| self.state.borrow_mut().source_ready(source, output))
                    .map_err(|error| error.to_string())
            });
        match request {
            Ok(_) => {
                app.set_controls_enabled(true);
                app.set_status_label(DEVELOPING.into());
                // Opening beside a comparison: take the candidate's view.
                self.sync_panes(1);
            }
            Err(error) => set_unavailable(&self.app, &self.fatal_error, error),
        }
    }

    /// Coalesces bursts of input into one composition per event-loop turn.
    fn schedule_compose(&self) {
        if self.compose_scheduled.replace(true) {
            return;
        }
        let weak = self.this.clone();
        slint::Timer::single_shot(Duration::ZERO, move || {
            if let Some(this) = weak.upgrade() {
                this.compose_if_needed();
            }
        });
    }

    fn compose_if_needed(&self) {
        self.compose_scheduled.set(false);
        self.sync_view_modes();
        self.apply_session_zoom();
        let needed = self
            .pool
            .borrow()
            .as_ref()
            .and_then(DevelopPool::current)
            .is_some_and(|view| view.needs_compose(Instant::now()));
        if needed {
            self.compose();
        }
        self.compose_candidate_if_needed();
    }

    fn compose(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let Some(identity) = self.state.borrow().current_identity() else {
            return;
        };
        let mut borrowed = self.pool.borrow_mut();
        let Some(view) = borrowed.as_mut().and_then(DevelopPool::current_mut) else {
            return;
        };
        let composed = {
            let state = self.state.borrow();
            view.compose(identity, |candidate| state.admit(candidate))
        };
        let frame = match composed {
            Ok(Ok(frame)) => frame,
            Ok(Err(ComposeOutcome::NotReady | ComposeOutcome::Rejected(_))) => return,
            Err(error) => {
                drop(borrowed);
                set_unavailable(&self.app, &self.fatal_error, error.to_string());
                return;
            }
        };
        let view_state = view.view().copied();
        // The zoom bar shows where an animated zoom is heading (#71).
        if let Some(heading) = view.view_target() {
            publish_view(&app, heading, is_draft(&frame.report));
        }
        let waiting = app.get_frame_held() && !self.presented.get();
        if waiting && holds_under_standin(&frame.report, view_state.as_ref(), self.crop_mode.get())
        {
            // Dropped: the tiles it waits for compose the next one.
            drop(borrowed);
            let mut handover = self.handover.get();
            handover.held += 1;
            self.handover.set(handover);
            self.trace
                .borrow()
                .frame(identity, &frame.report, view_state.as_ref(), "held");
            return;
        }
        self.trace
            .borrow_mut()
            .presented(identity, &frame.report, &self.summary.borrow());
        self.presented_identity.set(Some(identity));
        if self.held_histogram.get().is_some() {
            self.held_histogram.set(Some(true));
        }
        drop(borrowed);
        let listener = self.view_listener.borrow().clone();
        if let (Some(listener), Some(view_state)) = (listener, &view_state) {
            listener(view_state);
        }
        match frame_image(frame.image) {
            Ok((image, held)) => {
                app.set_viewport_texture(image);
                app.set_viewport_frame_width(frame_size(frame.viewport.0));
                app.set_viewport_frame_height(frame_size(frame.viewport.1));
                *self.shown_frame.borrow_mut() = held;
                let first = !self.presented.replace(true);
                if first {
                    let mut handover = self.handover.get();
                    handover.shown = Some(frame.report);
                    handover.over_standin = app.get_frame_held();
                    self.handover.set(handover);
                    self.hand_over(&app);
                }
                self.trace.borrow().frame(
                    identity,
                    &frame.report,
                    view_state.as_ref(),
                    match (first, app.get_standin_visible()) {
                        (true, true) => "fading in over the stand-in",
                        (true, false) => "first, no stand-in",
                        (false, _) => "shown",
                    },
                );
                app.set_loading(false);
                app.set_availability_status(AvailabilityStatus::Available);
                // Shown and available: no chip (#344). The edit summary
                // and the frame's identity are in the trace, the
                // diagnostics overlay and ui.inspect.
                app.set_status_label("".into());
                app.window().request_redraw();
            }
            Err(error) => set_unavailable(&self.app, &self.fatal_error, error.to_string()),
        }
    }

    fn frame_rendered(&self) {
        if let Some(begun) = self.frame_begun.take() {
            let mut frames = self.frames.get();
            frames.record(begun.elapsed());
            self.frames.set(frames);
        }
    }

    /// How many Slint frames the window has rendered.
    pub fn frames_rendered(&self) -> u64 {
        self.frames.get().count
    }

    /// Where the renderer is with the open photo (#30).
    /// The view of the open photo and, while comparing, the candidate's.
    /// Whether the open photo's view keeps its film outputs (Develop and
    /// the Loupe), if a photo is open.
    pub fn film_cache_enabled(&self) -> Option<bool> {
        self.pool
            .borrow()
            .as_ref()
            .and_then(DevelopPool::current)
            .map(DevelopView::film_cache_enabled)
    }

    pub fn view_states(&self) -> [Option<ViewState>; 2] {
        let pool = self.pool.borrow();
        let state = |view: Option<&DevelopView>| view.and_then(DevelopView::view).copied();
        match pool.as_ref() {
            Some(pool) => [state(pool.current()), state(pool.companion())],
            None => [None, None],
        }
    }

    /// Each pane's zoom glide, if one is under way: where to, its start
    /// and its length (#71).
    pub fn zoom_eases(&self) -> [Option<(ViewState, Instant, Duration)>; 2] {
        let pool = self.pool.borrow();
        let ease = |view: Option<&DevelopView>| view.and_then(DevelopView::zoom_ease);
        match pool.as_ref() {
            Some(pool) => [ease(pool.current()), ease(pool.companion())],
            None => [None, None],
        }
    }

    pub fn render_report(&self) -> RenderReport {
        let pool = self.pool.borrow();
        let view = pool.as_ref().and_then(DevelopPool::current);
        let stats = view.map(DevelopView::stats);
        let current = self.state.borrow().current_identity();
        let presented = self.presented_identity.get();
        let path = self.path();
        let opened = view.is_some_and(|view| view.opened().is_some());
        let settled = match (&path, view, stats) {
            (None, _, _) => true,
            // Nothing renders while the original is offline (#227 step 3).
            (Some(_), _, _) if self.offline.get() => true,
            (Some(_), Some(view), Some(stats)) => {
                opened
                    && current.is_some()
                    && presented == current
                    && stats.report.is_some_and(|report| !is_draft(&report))
                    && stats.pending == 0
                    && !view.needs_compose(Instant::now())
                    && self.histogram_current(view)
            }
            _ => false,
        };
        RenderReport {
            started: pool.is_some(),
            adapter: self.adapter.borrow().clone(),
            path,
            opened,
            current,
            presented,
            settled,
            stats,
            pool: pool.as_ref().map(DevelopPool::stats),
            frames: self.frames.get(),
            handover: self.handover.get(),
        }
    }

    /// Stops and joins every view's background threads.
    pub fn shutdown(&self) {
        crate::quit::join(self.stop_threads());
    }

    /// Stops the develop pools and hands their threads over without waiting
    /// (#234): they decode and develop, and write nothing.
    pub fn stop_threads(&self) -> crate::quit::Threads {
        // A pool is about 70 KB. Iterator adapters over pools by value
        // copy it into every layer's stack frame in unoptimised builds,
        // which overflowed a 2 MiB test thread (#468); take one at a time.
        let mut threads = crate::quit::Threads::new();
        for pool in [&self.pool, &self.retired] {
            if let Some(pool) = pool.take() {
                threads.extend(pool.stop_threads());
            }
        }
        threads
    }
}

impl InputHost for DevelopController {
    fn with_view(
        &self,
        pane: Option<usize>,
        action: &mut dyn FnMut(&mut ViewInput, &mut dyn ViewTarget),
    ) {
        let comparing = self.compare.borrow().is_some();
        let pane = if comparing {
            pane.unwrap_or(self.active_pane.get())
        } else {
            0
        };
        if self.test_photo.get().is_some() {
            let Some(mut view) = self.view_state() else {
                return;
            };
            action(&mut self.input.borrow_mut(), &mut view);
            self.test_view.set(Some(view));
            // As the frame it would present.
            let listener = self.view_listener.borrow().clone();
            if let Some(listener) = listener {
                listener(&view);
            }
            return;
        }
        let picked;
        let mut previewed = None;
        {
            let mut pool = self.pool.borrow_mut();
            let Some(pool) = pool.as_mut() else {
                return;
            };
            let (current, companion) = pool.visible_mut();
            let (view, other) = if pane == 1 {
                (companion, current)
            } else {
                (current, companion)
            };
            let Some(view) = view else {
                return;
            };
            if view.opened().is_none() {
                return;
            }
            action(&mut self.input.borrow_mut(), view);
            // Only the open photo's white balance can be picked.
            let point = self.input.borrow_mut().take_pick();
            picked = point
                .filter(|_| pane == 0)
                .map(|point| view.pick_white_balance(point));
            // Option held (#381): the white balance under the pointer, or
            // none once it has left the photo. A patch that cannot be
            // picked (clipped, not neutral) keeps the last one shown.
            if self.white_balance_hold.get() {
                let hover = self.input.borrow().hover().filter(|_| pane == 0);
                previewed = Some(match hover {
                    Some(point) => match view.pick_white_balance(point) {
                        Ok(pick) => Some(pick.values),
                        Err(preview_service::develop::PickError::OutsideImage) => None,
                        Err(_) => self.white_balance_previewed.get(),
                    },
                    None => None,
                });
            }
            if comparing && self.linked.get() {
                compare::follow(view, other);
            }
        }
        if let Some(values) = previewed {
            self.preview_white_balance(values);
        }
        if let Some(picked) = picked {
            if picked.is_ok() {
                self.set_picking(false);
            }
            self.notify_white_balance(WhiteBalanceEvent::Picked(
                picked
                    .map(|pick| pick.values)
                    .map_err(|error| error.to_string()),
            ));
        }
        self.schedule_compose();
    }

    fn zoom_wanted(&self) {
        if self.read_held() {
            self.read_now();
        }
    }

    fn pane_pressed(&self, pane: usize) {
        self.set_active_pane(pane);
    }
}

#[cfg(test)]
mod tests {
    use image_domain::{ExposureEv, ProcessVersion};

    use super::*;

    #[test]
    fn only_a_process_change_on_an_open_view_reopens_the_photo() {
        let edits = |process| EditParameters::with_process(process, ExposureEv::new(0.5).unwrap());
        let open = |process| Some((SourceVariant::new(process, true), Some(true)));
        assert!(
            !needs_reopen(None, edits(ProcessVersion::V1)),
            "nothing open yet"
        );
        assert!(!needs_reopen(
            open(ProcessVersion::V1),
            edits(ProcessVersion::V1)
        ));
        assert!(needs_reopen(
            open(ProcessVersion::V1),
            edits(ProcessVersion::V2)
        ));
        assert!(needs_reopen(
            open(ProcessVersion::V2),
            edits(ProcessVersion::V1)
        ));
    }

    /// From process 12 Profile corrections choose the source of a photo
    /// with a chromatic aberration profile (#167), and of no other.
    #[test]
    fn profile_corrections_reopen_a_photo_with_a_chromatic_profile_from_process_twelve() {
        let edits = |process, profile_corrections| {
            let mut edits = EditParameters::with_process(process, ExposureEv::new(0.5).unwrap());
            edits.geometry.profile_corrections = profile_corrections;
            edits
        };
        for process in [ProcessVersion::V11, ProcessVersion::V12] {
            for has_profile in [Some(true), Some(false), None] {
                let open = Some((SourceVariant::new(process, true), has_profile));
                let reopens = needs_reopen(open, edits(process, false));
                let expected = process == ProcessVersion::V12 && has_profile != Some(false);
                assert_eq!(reopens, expected, "{process:?} {has_profile:?}");
                assert!(!needs_reopen(open, edits(process, true)));
            }
        }
    }
}
