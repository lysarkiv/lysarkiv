//! The Develop view in the desktop app (#51).
//!
//! [`DevelopController`] owns the [`DevelopView`] for the open photo and
//! connects it to Slint: it starts the view when the renderer is set up,
//! sizes it from the viewport, routes pointer, wheel, pinch and key input to
//! it, pumps finished planes and tiles on a timer, and composes a new frame
//! (admitted against the #38 edit session) whenever the view, the edits or
//! the resident tiles change.

pub mod input;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};

use develop_pyramid::{Quality, SourceId, ViewState};
use image_domain::{Dimensions, EditParameters, ProcessVersion};
use preview_service::develop::{
    ComposeOutcome, ComposeReport, DevelopConfig, DevelopView, GPU_CACHE_BYTES, OpenedImage,
};
use slint::ComponentHandle;
use viewport_renderer::TiledCompositor;

#[cfg(feature = "diagnostics-overlay")]
use crate::diagnostics::DiagnosticsController;
use crate::state::AppState;
use crate::{AppWindow, AvailabilityStatus, DevelopInput, output_dimensions, set_unavailable};
use input::{ViewInput, ViewTarget};

/// How often finished planes and tiles are collected and the draft → settled
/// transition is checked.
const PUMP_INTERVAL: Duration = Duration::from_millis(16);

/// Set to print when the first draft and the first settled frame reach the
/// screen, timed from the renderer starting the view, and the native window
/// properties (see [`crate::window_chrome`]).
const TRACE_VARIABLE: &str = "PHOTO_WORKFLOW_DEVELOP_TRACE";

/// Whether `PHOTO_WORKFLOW_DEVELOP_TRACE` asks for stderr milestones.
pub fn trace_enabled() -> bool {
    std::env::var_os(TRACE_VARIABLE).is_some_and(|value| !value.is_empty())
}

/// Replaced views kept for a joined shutdown; older ones are dropped, which
/// stops their threads without blocking and frees their GPU tiles.
const MAX_RETIRED_VIEWS: usize = 2;

/// Opt-in stderr milestones for measuring the real app by hand.
#[derive(Debug, Default)]
struct Trace {
    started: Option<Instant>,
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

    fn presented(&mut self, report: &ComposeReport) {
        let Some(started) = self.started else {
            return;
        };
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        let draft = is_draft(report);
        let level = format!("{:?}", report.target);
        if !self.drafted {
            self.drafted = true;
            eprintln!(
                "develop: first frame after {elapsed:.0} ms ({}, target {level})",
                if draft { "draft" } else { "settled" }
            );
        }
        if !draft && !self.settled {
            self.settled = true;
            eprintln!("develop: settled after {elapsed:.0} ms (target {level})");
        }
    }
}

/// Gives input handlers the input state and the view, if one is open.
pub trait InputHost {
    fn with_view(&self, action: &mut dyn FnMut(&mut ViewInput, &mut dyn ViewTarget));
}

/// Routes the `DevelopInput` callbacks to `host`.
pub fn install_input(app: &AppWindow, host: Rc<dyn InputHost>) {
    let input = app.global::<DevelopInput>();
    let to = |host: &Rc<dyn InputHost>| Rc::downgrade(host);
    let weak = to(&host);
    input.on_pointer_down(move |x, y| {
        if let Some(host) = weak.upgrade() {
            host.with_view(&mut |input, _| input.pointer_down(f64::from(x), f64::from(y)));
        }
    });
    let weak = to(&host);
    input.on_pointer_move(move |x, y| {
        if let Some(host) = weak.upgrade() {
            host.with_view(&mut |input, view| {
                input.pointer_move(view, f64::from(x), f64::from(y));
            });
        }
    });
    let weak = to(&host);
    input.on_pointer_up(move |x, y| {
        if let Some(host) = weak.upgrade() {
            host.with_view(&mut |input, view| input.pointer_up(view, f64::from(x), f64::from(y)));
        }
    });
    let weak = to(&host);
    input.on_pointer_cancel(move || {
        if let Some(host) = weak.upgrade() {
            host.with_view(&mut |input, _| input.pointer_cancel());
        }
    });
    let weak = to(&host);
    input.on_pointer_exit(move || {
        if let Some(host) = weak.upgrade() {
            host.with_view(&mut |input, _| input.pointer_exit());
        }
    });
    let weak = to(&host);
    input.on_wheel(move |x, y, _dx, dy| {
        if let Some(host) = weak.upgrade() {
            host.with_view(&mut |input, view| {
                input.wheel(view, f64::from(x), f64::from(y), f64::from(dy));
            });
        }
    });
    let weak = to(&host);
    input.on_pinch(move |factor, x, y| {
        if let Some(host) = weak.upgrade() {
            host.with_view(&mut |input, view| {
                input.pinch(view, f64::from(factor), f64::from(x), f64::from(y));
            });
        }
    });
    input.on_pinch_end(|| {});
    let weak = to(&host);
    input.on_preset(move |name| {
        if let Some(host) = weak.upgrade() {
            host.with_view(&mut |input, view| input.preset(view, &name));
        }
    });
    let weak = to(&host);
    input.on_toggle_zoom(move || {
        if let Some(host) = weak.upgrade() {
            host.with_view(&mut |input, view| input.toggle_zoom(view));
        }
    });
}

/// Publishes the zoom label, active preset and quality badge.
pub fn publish_view(app: &AppWindow, view: &ViewState, draft: bool) {
    let input = app.global::<DevelopInput>();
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
    input.set_zoom_label(label.into());
    input.set_active_preset(preset.into());
    input.set_zoomed(!view.is_fit());
    input.set_draft(draft);
    input.set_ready(true);
}

/// Whether edits need the photo re-opened: an open view developed under
/// another process cannot show them.
pub fn needs_reopen(open: Option<ProcessVersion>, edits: EditParameters) -> bool {
    open.is_some_and(|process| process != edits.process)
}

/// A frame is a draft while the view is moving or visible tiles of the
/// target level are still being developed.
pub fn is_draft(report: &ComposeReport) -> bool {
    report.quality == Quality::Draft || report.visible_resident < report.visible_tiles
}

pub struct DevelopController {
    this: Weak<DevelopController>,
    app: slint::Weak<AppWindow>,
    /// The photo being developed; `None` until the Library opens one.
    path: RefCell<Option<PathBuf>>,
    state: Rc<RefCell<AppState>>,
    fatal_error: Rc<RefCell<Option<String>>>,
    view: RefCell<Option<DevelopView>>,
    retired: RefCell<Vec<DevelopView>>,
    next_source: Cell<u64>,
    edits: Cell<EditParameters>,
    summary: RefCell<String>,
    input: RefCell<ViewInput>,
    compose_scheduled: Cell<bool>,
    compositor: RefCell<Option<Arc<TiledCompositor>>>,
    trace: RefCell<Trace>,
    #[cfg(feature = "diagnostics-overlay")]
    diagnostics: RefCell<DiagnosticsController>,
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
        Rc::new_cyclic(|this| Self {
            this: this.clone(),
            app: app.as_weak(),
            path: RefCell::new(path),
            state,
            fatal_error,
            view: RefCell::new(None),
            retired: RefCell::new(Vec::new()),
            next_source: Cell::new(1),
            edits: Cell::new(edits),
            summary: RefCell::new(summary),
            input: RefCell::new(ViewInput::new(app.window().scale_factor())),
            compose_scheduled: Cell::new(false),
            compositor: RefCell::new(None),
            trace: RefCell::new(Trace::default()),
            #[cfg(feature = "diagnostics-overlay")]
            diagnostics: RefCell::new(DiagnosticsController::default()),
        })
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
                    slint::RenderingState::BeforeRendering => this.before_rendering(),
                    slint::RenderingState::RenderingTeardown => this.teardown(),
                    _ => {}
                }
            })?;
        let timer = slint::Timer::default();
        let weak = Rc::downgrade(self);
        timer.start(slint::TimerMode::Repeated, PUMP_INTERVAL, move || {
            if let Some(this) = weak.upgrade() {
                this.tick();
            }
        });
        Ok(timer)
    }

    /// New edits from the edit controller (live preview or a committed
    /// step). Only the keyed stages they touch re-run, except that a
    /// process change (undoing or redoing a process update) re-opens the
    /// photo: the process decides the source stage's highlight handling.
    pub fn set_edits(&self, edits: EditParameters, summary: String) {
        self.edits.set(edits);
        *self.summary.borrow_mut() = summary;
        let process = self.view.borrow().as_ref().map(DevelopView::process);
        if needs_reopen(process, edits) {
            self.open_view();
            if let Some(app) = self.app.upgrade() {
                app.window().request_redraw();
            }
            return;
        }
        if let Some(view) = self.view.borrow_mut().as_mut() {
            view.set_edits(edits);
        }
        self.schedule_compose();
    }

    /// Develops `path` under `edits` (with its stored process), replacing
    /// the open photo. The compositor, and so Slint's wgpu device, is reused;
    /// before the renderer is set up the photo opens when it is.
    pub fn open_photo(&self, path: PathBuf, edits: EditParameters, summary: String) {
        *self.path.borrow_mut() = Some(path);
        self.edits.set(edits);
        *self.summary.borrow_mut() = summary;
        if let Some(app) = self.app.upgrade() {
            *self.input.borrow_mut() = ViewInput::new(app.window().scale_factor());
            app.set_viewport_texture(slint::Image::default());
            app.window().request_redraw();
        }
        self.open_view();
    }

    /// The photo being developed.
    pub fn path(&self) -> Option<PathBuf> {
        self.path.borrow().clone()
    }

    fn start(&self, graphics_api: &slint::GraphicsAPI<'_>) {
        let compositor = slint_render_bridge::shared_wgpu_context(graphics_api)
            .map_err(|error| error.to_string())
            .and_then(|context| {
                TiledCompositor::new(context.device, context.queue)
                    .map_err(|error| error.to_string())
            });
        match compositor {
            Ok(compositor) => {
                *self.compositor.borrow_mut() = Some(Arc::new(compositor));
                self.open_view();
            }
            Err(error) => set_unavailable(&self.app, &self.fatal_error, error),
        }
    }

    /// Opens the photo under the current edits' process, replacing any
    /// open view.
    fn open_view(&self) {
        let Some(compositor) = self.compositor.borrow().clone() else {
            return;
        };
        let Some(path) = self.path() else {
            return;
        };
        let source = SourceId(self.next_source.get());
        self.next_source.set(source.0 + 1);
        let started = DevelopView::open(
            path,
            source,
            compositor,
            DevelopConfig::default(),
            GPU_CACHE_BYTES,
            self.edits.get(),
        )
        .map_err(|error| error.to_string());
        match started {
            Ok(view) => {
                self.retire(self.view.borrow_mut().replace(view));
                self.trace.borrow_mut().start();
                #[cfg(feature = "diagnostics-overlay")]
                self.diagnostics.borrow_mut().reset();
                if let Some(app) = self.app.upgrade() {
                    app.set_status_label("Decoding RAW".into());
                }
            }
            Err(error) => set_unavailable(&self.app, &self.fatal_error, error),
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
            .view
            .borrow_mut()
            .as_mut()
            .is_some_and(|view| view.set_viewport(dimensions.width(), dimensions.height()));
        if !resized {
            return;
        }
        if let Err(error) = self.state.borrow_mut().resize(dimensions) {
            set_unavailable(&self.app, &self.fatal_error, error.to_string());
            return;
        }
        self.schedule_compose();
    }

    fn teardown(&self) {
        if let Some(app) = self.app.upgrade() {
            app.set_viewport_texture(slint::Image::default());
        }
        let view = self.view.borrow_mut().take();
        self.retire(view);
        self.compositor.borrow_mut().take();
    }

    fn retire(&self, view: Option<DevelopView>) {
        if let Some(view) = view {
            view.request_shutdown();
            let mut retired = self.retired.borrow_mut();
            retired.push(view);
            let excess = retired.len().saturating_sub(MAX_RETIRED_VIEWS);
            retired.drain(..excess);
        }
    }

    /// Collects finished work, then composes if anything changed or the
    /// view has just settled.
    fn tick(&self) {
        let pumped = match self.view.borrow_mut().as_mut() {
            Some(view) => view.pump(),
            None => return,
        };
        if let Some(error) = pumped.failed {
            let view = self.view.borrow_mut().take();
            self.retire(view);
            set_unavailable(&self.app, &self.fatal_error, error.to_string());
            return;
        }
        if let Some(opened) = pumped.opened {
            self.opened(&opened);
        }
        self.compose_if_needed();
        #[cfg(feature = "diagnostics-overlay")]
        if let (Some(app), Some(view)) = (self.app.upgrade(), self.view.borrow().as_ref()) {
            self.diagnostics.borrow_mut().refresh(&app, view);
        }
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
                app.set_status_label(format!("Developing {}", self.summary.borrow()).into());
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
        let needed = self
            .view
            .borrow()
            .as_ref()
            .is_some_and(|view| view.needs_compose(Instant::now()));
        if needed {
            self.compose();
        }
    }

    fn compose(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let Some(identity) = self.state.borrow().current_identity() else {
            return;
        };
        let mut borrowed = self.view.borrow_mut();
        let Some(view) = borrowed.as_mut() else {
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
        if let Some(view_state) = view.view() {
            publish_view(&app, view_state, is_draft(&frame.report));
        }
        self.trace.borrow_mut().presented(&frame.report);
        drop(borrowed);
        match slint_render_bridge::import_texture(frame.texture) {
            Ok(image) => {
                app.set_viewport_texture(image);
                app.set_loading(false);
                app.set_availability_status(AvailabilityStatus::Available);
                app.set_status_label(format!("{identity} | {}", self.summary.borrow()).into());
                app.window().request_redraw();
            }
            Err(error) => set_unavailable(&self.app, &self.fatal_error, error.to_string()),
        }
    }

    /// Stops and joins every view's background threads.
    pub fn shutdown(&self) {
        let current = self.view.borrow_mut().take();
        for view in current
            .into_iter()
            .chain(self.retired.borrow_mut().drain(..))
        {
            view.shutdown();
        }
    }
}

impl InputHost for DevelopController {
    fn with_view(&self, action: &mut dyn FnMut(&mut ViewInput, &mut dyn ViewTarget)) {
        {
            let mut view = self.view.borrow_mut();
            let Some(view) = view.as_mut() else {
                return;
            };
            if view.opened().is_none() {
                return;
            }
            action(&mut self.input.borrow_mut(), view);
        }
        self.schedule_compose();
    }
}

#[cfg(test)]
mod tests {
    use image_domain::ExposureEv;

    use super::*;

    #[test]
    fn only_a_process_change_on_an_open_view_reopens_the_photo() {
        let edits = |process| EditParameters::with_process(process, ExposureEv::new(0.5).unwrap());
        assert!(
            !needs_reopen(None, edits(ProcessVersion::V1)),
            "nothing open yet"
        );
        assert!(!needs_reopen(
            Some(ProcessVersion::V1),
            edits(ProcessVersion::V1)
        ));
        assert!(needs_reopen(
            Some(ProcessVersion::V1),
            edits(ProcessVersion::V2)
        ));
        assert!(needs_reopen(
            Some(ProcessVersion::V2),
            edits(ProcessVersion::V1)
        ));
    }
}
