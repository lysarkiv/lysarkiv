//! Headless end-to-end checks of the develop panel and the Develop view's
//! zoom input: real `AppWindow`, real edit controller and catalog, synthetic
//! pointer, wheel and key events through a software-rendered window. No GPU,
//! RAW decode, or OS automation is involved, so this runs anywhere
//! `cargo test` does. The view geometry behind the input is the real
//! [`ViewState`]; the GPU side is covered by the preview-service tests.
//! The one exception is the compare check on the develop pool (#103),
//! which decodes the RAW fixtures on a headless GPU adapter and passes
//! without one.
//!
//! Set `PHOTO_WORKFLOW_UI_SNAPSHOT=/path/prefix` to also write BMP snapshots
//! of the window after each stage.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use catalog_sqlite::{ColorLabel, Culling, Flag, PhotoId};
use develop::input::{ViewInput, ViewTarget};
use develop::{InputHost, install_input, publish_view};
use develop_pyramid::{ViewState, ZoomPreset};
use develop_settings::{ControlId, DevelopSettings};
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize};

use super::*;

mod colour_grading_checks;
mod colour_mixer_checks;
mod fake_mounts;
mod flag_toggle_checks;
mod folder_checks;
mod help_checks;
mod icon_checks;
mod import_checks;
mod info_overlay_checks;
mod lightroom_checks;
mod offline_checks;
mod preferences_checks;
mod preset_checks;
mod profile_checks;
mod relink_checks;
mod remove_checks;
mod session_checks;
mod sidebar_checks;
mod sliders_sections_checks;
mod status_chip_checks;
mod tone_curve_checks;
mod unsupported_checks;
mod volume_checks;

const WIDTH: u32 = 1120;
const HEIGHT: u32 = 760;
// Metrics.slider-track-height, in pixels.
const TRACK_HEIGHT: u32 = 2;
// The GFX 50R fixture's developed size.
const IMAGE: (u32, u32) = (8256, 6192);
// The middle of a filmstrip thumbnail, from the bottom of the window.
const FILMSTRIP_TILE_FROM_BOTTOM: f32 = 33.0;

/// A software window plus a manual clock, so click timing (and therefore
/// double-click detection) is deterministic.
struct HeadlessPlatform {
    window: Rc<MinimalSoftwareWindow>,
    clock: Rc<Cell<Duration>>,
    created: Cell<bool>,
}

impl Platform for HeadlessPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        if !self.created.replace(true) {
            Ok(self.window.clone())
        } else {
            let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
            window.set_size(PhysicalSize::new(720, 640));
            Ok(window)
        }
    }

    fn duration_since_start(&self) -> Duration {
        self.clock.get()
    }
}

struct Harness {
    window: Rc<MinimalSoftwareWindow>,
    clock: Rc<Cell<Duration>>,
    app: AppWindow,
    editor: Rc<Editor>,
    pixels: Vec<PremultipliedRgbaColor>,
    /// The window in physical pixels: `WIDTH` by `HEIGHT` until
    /// [`Self::set_scale`].
    size: (u32, u32),
    snapshot_prefix: Option<PathBuf>,
}

impl Drop for Harness {
    /// A shown window keeps its component, and the `Rc<Editor>` and
    /// `Rc<LibraryController>` its callbacks hold with their catalog
    /// connections, alive until hidden: without this every check leaked
    /// about ten descriptors into the next (#180).
    fn drop(&mut self) {
        let _ = self.app.hide();
    }
}

impl Harness {
    /// The develop panel with `source` open, as the command line and the
    /// Library open it.
    fn new(catalog: &Path, source: &Path) -> Self {
        let mut harness = Self::start(catalog);
        harness.open(source);
        harness
    }

    /// Opens `source` in the develop panel.
    fn open(&mut self, source: &Path) {
        self.editor
            .open_photo(source, develop::Surroundings::default());
        assert!(
            self.editor.edits.borrow().is_persistent(),
            "{:?}",
            self.editor.edits.borrow().warning()
        );
        self.app.global::<LibraryState>().set_active(false);
        // Never rendered on a GPU, so nothing opens: enable the controls.
        self.app.set_controls_enabled(true);
        self.app.set_loading(false);
        self.app
            .set_status_label("Headless develop panel check".into());
        self.app.invoke_focus_current();
        self.render();
    }

    /// The window with no photo open, as `run_window` builds it. The
    /// Develop controller is never installed: the software renderer has no
    /// wgpu device.
    fn start(catalog: &Path) -> Self {
        crate::preferences::set_test_path(catalog.with_extension("preferences"));
        // As `main` does: the checks run in parallel, and macOS starts
        // processes with a soft limit of 256 descriptors (#180).
        static RAISE: std::sync::Once = std::sync::Once::new();
        RAISE.call_once(|| {
            crate::open_files::raise_limit();
        });
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let clock = Rc::new(Cell::new(Duration::from_secs(1)));
        slint::platform::set_platform(Box::new(HeadlessPlatform {
            window: window.clone(),
            clock: clock.clone(),
            created: Cell::new(false),
        }))
        .expect("headless platform");
        window.set_size(PhysicalSize::new(WIDTH, HEIGHT));
        let app = AppWindow::new().expect("window");
        let editor = Rc::new(Editor::new(&app, Some(catalog.to_path_buf())));
        // Sections open and shut at once, so a check reads the layout
        // right after a toggle; `sections_grow_open_and_shrink_shut` turns
        // the motion back on.
        crate::motion::pin_appearance(true);
        app.global::<crate::Appearance>().set_reduce_motion(true);
        app.set_controls(editor.controls.clone().into());
        editor.sync_ui(&app);
        install_edit_callbacks(&app, &editor);
        crop::install_callbacks(&app, &editor);
        install_white_balance(&app, &editor);
        app.show().expect("show");
        let mut harness = Self {
            window,
            clock,
            app,
            editor,
            pixels: vec![PremultipliedRgbaColor::default(); (WIDTH * HEIGHT) as usize],
            size: (WIDTH, HEIGHT),
            snapshot_prefix: std::env::var_os("PHOTO_WORKFLOW_UI_SNAPSHOT").map(PathBuf::from),
        };
        harness.render();
        harness
    }

    fn render(&mut self) {
        slint::platform::update_timers_and_animations();
        self.window.request_redraw();
        let pixels = &mut self.pixels;
        let stride = self.size.0 as usize;
        self.window.draw_if_needed(|renderer| {
            renderer.render(pixels, stride);
        });
    }

    /// Shows the window at `scale` physical pixels per logical one (2 for
    /// a Retina screen), keeping its logical `WIDTH` by `HEIGHT`.
    fn set_scale(&mut self, scale: f32) {
        self.dispatch(WindowEvent::ScaleFactorChanged {
            scale_factor: scale,
        });
        let size = (
            (WIDTH as f32 * scale).round() as u32,
            (HEIGHT as f32 * scale).round() as u32,
        );
        self.window.set_size(PhysicalSize::new(size.0, size.1));
        self.size = size;
        self.pixels = vec![PremultipliedRgbaColor::default(); (size.0 * size.1) as usize];
        self.render();
    }

    /// Resizes the window to `width` by `height` logical pixels at scale 1,
    /// with a buffer to draw it in.
    fn resize(&mut self, width: u32, height: u32) {
        self.app
            .window()
            .set_size(slint::LogicalSize::new(width as f32, height as f32));
        self.size = (width, height);
        self.pixels = vec![PremultipliedRgbaColor::default(); (width * height) as usize];
        self.render();
    }

    /// The colour at physical pixel `x`, `y`.
    fn pixel(&self, x: u32, y: u32) -> (u8, u8, u8) {
        let pixel = self.pixels[(y * self.size.0 + x) as usize];
        (pixel.red, pixel.green, pixel.blue)
    }

    /// A point on the Exposure slider's track, left of its default mark:
    /// the run of `Palette.slider-track` inside the slider's widget
    /// rectangle, so the pixels and the accessibility tree agree.
    fn slider_row(&self) -> (f32, f32) {
        let slider = crate::control::widgets::find(&self.app, "slider.light.exposure")
            .expect("exposure slider");
        let (left, top, _, height) = slider.rect();
        let (from, to) = (left as u32 + 10, left as u32 + 36);
        let track = self.app.global::<Palette>().get_slider_track();
        let track = (track.red(), track.green(), track.blue());
        let is_track = |y: u32| (from..to).all(|x| self.pixel(x, y) == track);
        (top as u32..(top + height) as u32 - TRACK_HEIGHT + 1)
            .find(|y| (*y..*y + TRACK_HEIGHT).all(is_track))
            .map(|y| (from as f32, y as f32 + TRACK_HEIGHT as f32 / 2.0))
            .unwrap_or_else(|| panic!("no exposure track in {:?}", slider.rect()))
    }

    fn wait(&self, milliseconds: u64) {
        self.clock
            .set(self.clock.get() + Duration::from_millis(milliseconds));
    }

    fn dispatch(&self, event: WindowEvent) {
        self.app.window().dispatch_event(event);
    }

    fn press(&self, x: f32, y: f32) {
        self.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x, y),
        });
        self.dispatch(WindowEvent::PointerPressed {
            position: LogicalPosition::new(x, y),
            button: PointerEventButton::Left,
        });
    }

    fn release(&self, x: f32, y: f32) {
        self.dispatch(WindowEvent::PointerReleased {
            position: LogicalPosition::new(x, y),
            button: PointerEventButton::Left,
        });
    }

    fn click(&self, x: f32, y: f32) {
        self.press(x, y);
        self.wait(40);
        self.release(x, y);
        // Keep successive clicks apart so none of them is a double-click.
        self.wait(1_000);
    }

    fn press_key(&self, key: Key) {
        self.dispatch(WindowEvent::KeyPressed { text: key.into() });
        self.dispatch(WindowEvent::KeyReleased { text: key.into() });
    }

    fn key(&self, letter: char) {
        self.dispatch(WindowEvent::KeyPressed {
            text: letter.into(),
        });
        self.dispatch(WindowEvent::KeyReleased {
            text: letter.into(),
        });
    }

    /// The bounding box of the active (`Palette.selected`) zoom button in
    /// the zoom bar: the first band of rows below the toolbar that holds
    /// the colour (the Draft chip below shares it).
    fn active_zoom_button(&self) -> Option<(u32, u32, u32, u32)> {
        let selected = self.app.global::<Palette>().get_selected();
        let selected = (selected.red(), selected.green(), selected.blue());
        let mut bounds: Option<(u32, u32, u32, u32)> = None;
        for y in 76..200 {
            let mut row = false;
            for x in 0..WIDTH - 280 {
                if self.pixel(x, y) == selected {
                    row = true;
                    let (left, top, right, bottom) = bounds.unwrap_or((x, y, x, y));
                    bounds = Some((left.min(x), top.min(y), right.max(x), bottom.max(y)));
                }
            }
            if !row && bounds.is_some() {
                break;
            }
        }
        bounds
    }

    fn shortcut(&self, keys: &[Key], letter: char) {
        for key in keys {
            self.dispatch(WindowEvent::KeyPressed {
                text: (*key).into(),
            });
        }
        self.dispatch(WindowEvent::KeyPressed {
            text: letter.into(),
        });
        self.dispatch(WindowEvent::KeyReleased {
            text: letter.into(),
        });
        for key in keys.iter().rev() {
            self.dispatch(WindowEvent::KeyReleased {
                text: (*key).into(),
            });
        }
    }

    fn exposure(&self) -> f32 {
        self.editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .light
            .exposure_ev
    }

    fn live_exposure(&self) -> f32 {
        self.editor
            .edits
            .borrow()
            .document()
            .live()
            .adjustments
            .light
            .exposure_ev
    }

    fn steps(&self) -> (usize, usize) {
        let edits = self.editor.edits.borrow();
        let history = edits.document().history();
        (history.cursor(), history.len())
    }

    fn snapshot(&mut self, stage: &str) {
        // Let widget state animations settle on the manual clock.
        self.wait(500);
        self.render();
        let Some(prefix) = &self.snapshot_prefix else {
            return;
        };
        let path = PathBuf::from(format!("{}-{stage}.bmp", prefix.display()));
        write_bmp(&path, &self.pixels, self.size).expect("snapshot");
    }
}

/// Stands in for the GPU-backed Develop view: the real [`ViewState`]
/// geometry behind the real input routing, publishing the zoom bar after
/// every change exactly as the controller does.
struct ViewHost {
    app: slint::Weak<AppWindow>,
    input: RefCell<ViewInput>,
    view: RefCell<Recorder>,
}

/// A [`ViewState`] that remembers the last zoom anchor and glide it was
/// given.
struct Recorder {
    state: ViewState,
    anchor: Option<(f64, f64)>,
    motion: Option<Duration>,
}

impl ViewTarget for Recorder {
    fn viewport(&self) -> Option<(f64, f64)> {
        Some(self.state.viewport())
    }
    fn pan(&mut self, dx: f64, dy: f64) {
        self.state.pan(dx, dy);
    }
    fn zoom_at(&mut self, factor: f64, anchor: (f64, f64)) {
        self.anchor = Some(anchor);
        self.state.zoom_at(factor, anchor);
    }
    fn heading(&self) -> Option<ViewState> {
        Some(self.state)
    }
    fn toggle_at(&mut self, anchor: (f64, f64), zoom: Option<f64>, motion: Duration) {
        self.anchor = Some(anchor);
        self.motion = Some(motion);
        self.state.toggle_to(anchor, zoom);
    }
    fn apply_preset(&mut self, preset: ZoomPreset, motion: Duration) {
        self.motion = Some(motion);
        self.state.apply_preset(preset);
    }
}

impl InputHost for ViewHost {
    fn with_view(
        &self,
        _pane: Option<usize>,
        action: &mut dyn FnMut(&mut ViewInput, &mut dyn ViewTarget),
    ) {
        let mut view = self.view.borrow_mut();
        action(&mut self.input.borrow_mut(), &mut *view);
        if let Some(app) = self.app.upgrade() {
            publish_view(&app, &view.state, false);
        }
    }
}

impl ViewHost {
    fn state(&self) -> ViewState {
        self.view.borrow().state
    }

    fn take_anchor(&self) -> (f64, f64) {
        self.view.borrow_mut().anchor.take().expect("a zoom anchor")
    }

    fn take_motion(&self) -> Option<Duration> {
        self.view.borrow_mut().motion.take()
    }
}

fn close(a: (f64, f64), b: (f64, f64), tolerance: f64) -> bool {
    (a.0 - b.0).abs() <= tolerance && (a.1 - b.1).abs() <= tolerance
}

fn write_bmp(
    path: &Path,
    pixels: &[PremultipliedRgbaColor],
    (width, height): (u32, u32),
) -> std::io::Result<()> {
    let row = (width * 3).next_multiple_of(4);
    let size = 54 + row * height;
    let mut bytes = Vec::with_capacity(size as usize);
    bytes.extend_from_slice(b"BM");
    bytes.extend_from_slice(&size.to_le_bytes());
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(&54u32.to_le_bytes());
    bytes.extend_from_slice(&40u32.to_le_bytes());
    bytes.extend_from_slice(&(width as i32).to_le_bytes());
    bytes.extend_from_slice(&(height as i32).to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&24u16.to_le_bytes());
    bytes.extend_from_slice(&[0; 24]);
    for y in (0..height).rev() {
        let start = bytes.len();
        for x in 0..width {
            let pixel = pixels[(y * width + x) as usize];
            bytes.extend_from_slice(&[pixel.blue, pixel.green, pixel.red]);
        }
        bytes.resize(start + row as usize, 0);
    }
    std::fs::write(path, bytes)
}

#[test]
fn develop_panel_drag_reset_and_undo_redo_end_to_end() {
    let workspace = std::env::temp_dir().join(format!("desktop-ui-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");

    let mut ui = Harness::new(&catalog, &source);
    ui.snapshot("1-neutral");
    let (x, y) = ui.slider_row();

    // A drag previews live and records nothing until it is released.
    ui.press(x, y);
    for offset in [10.0, 25.0, 40.0] {
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x + offset, y),
        });
        assert_eq!(ui.steps(), (0, 0), "no step while dragging");
    }
    let dragged = ui.live_exposure();
    assert!(
        dragged > 0.5,
        "relative drag moved the live value: {dragged}"
    );
    assert_eq!(ui.exposure(), 0.0, "not committed during the drag");
    ui.release(x + 40.0, y);
    assert_eq!(ui.steps(), (1, 1), "drag = one step");
    assert_eq!(ui.exposure(), dragged);
    assert_eq!(ui.app.get_undo_label(), "Undo Exposure");
    assert!(ui.app.get_can_undo());
    ui.snapshot("2-dragged");

    // A click without movement records nothing.
    ui.wait(2_000);
    ui.press(x, y);
    ui.wait(40);
    ui.release(x, y);
    assert_eq!(ui.steps(), (1, 1));

    // A second click soon after makes a double-click: reset as one step.
    ui.wait(80);
    ui.press(x, y);
    ui.wait(40);
    ui.release(x, y);
    assert_eq!(ui.steps(), (2, 2), "reset = one step");
    assert_eq!(ui.exposure(), 0.0);
    assert_eq!(ui.app.get_undo_label(), "Undo Reset Exposure");
    ui.snapshot("3-reset");

    ui.wait(2_000);
    // Cmd/Ctrl-Z undoes the reset; Shift-Cmd/Ctrl-Z redoes it.
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(ui.steps(), (1, 2), "undo shortcut");
    assert_eq!(ui.exposure(), dragged, "undo restores the exact value");
    assert!(ui.app.get_can_redo());
    ui.snapshot("4-undone");
    ui.shortcut(&[Key::Control, Key::Shift], 'Z');
    assert_eq!(ui.steps(), (2, 2), "redo shortcut");
    assert_eq!(ui.exposure(), 0.0);
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(ui.steps(), (1, 2));

    // Arrow keys on the focused slider: one step per key release.
    ui.dispatch(WindowEvent::KeyPressed {
        text: Key::RightArrow.into(),
    });
    ui.dispatch(WindowEvent::KeyPressed {
        text: Key::RightArrow.into(),
    });
    ui.dispatch(WindowEvent::KeyReleased {
        text: Key::RightArrow.into(),
    });
    assert_eq!(
        ui.steps(),
        (2, 2),
        "held arrow key = one step; redo dropped"
    );
    assert!(!ui.app.get_can_redo(), "a new edit drops the redo branch");
    let after_keys = ui.exposure();
    assert!((after_keys - (dragged + 0.2)).abs() < 1e-4, "{after_keys}");

    drop(ui);
    // History survives reopening the catalog.
    let reopened = EditController::open(&catalog, &source);
    assert_eq!(
        reopened
            .document()
            .committed()
            .adjustments
            .light
            .exposure_ev,
        after_keys
    );
    let history = reopened.document().history();
    assert_eq!((history.cursor(), history.len()), (2, 2));
    assert_ne!(reopened.document().committed(), &DevelopSettings::default());
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Scrolls the develop panel until the widget `id` is in view: the
/// Transform and Lens rows sit below the fold of the check's window. A
/// slider under a collapsed heading (Sharpening starts collapsed, #264) is
/// expanded first, as a click on its heading would.
fn scroll_panel_to(ui: &mut Harness, id: &str) -> crate::control::widgets::Widget {
    use crate::control::widgets;
    let window = ui.app.window();
    let size = window.size().to_logical(window.scale_factor());
    let over = LogicalPosition::new(size.width - 130.0, size.height / 2.0);
    if let Some(control) = id.strip_prefix("slider.") {
        let collapsed = ui.app.global::<LayoutState>().get_collapsed();
        let heading = ui
            .app
            .get_controls()
            .iter()
            .find(|row| row.id == control)
            .filter(|row| {
                usize::try_from(row.heading)
                    .ok()
                    .and_then(|index| collapsed.row_data(index))
                    .unwrap_or(false)
            })
            .map(|row| row.heading_id.to_string());
        if let Some(heading) = heading {
            ui.editor
                .commands
                .execute(
                    "develop.section",
                    &serde_json::json!({ "section": heading, "expanded": true }),
                )
                .expect("develop.section");
            ui.render();
        }
    }
    let mut last = None;
    for _ in 0..40 {
        // Let any scroll animation settle before reading where it is.
        ui.wait(1_000);
        ui.render();
        if let Ok(widget) = widgets::find(&ui.app, id) {
            let y = widget.point(0.5, 0.5).y;
            // Well clear of the bottom edge, or the panel's end.
            if y < size.height * 0.7 || last == Some(y) {
                return widget;
            }
            last = Some(y);
        }
        for (delay, event) in widgets::scroll(over, 0.0, -60.0) {
            ui.wait(delay.as_millis() as u64);
            ui.dispatch(event);
        }
        ui.render();
    }
    panic!("{id} never scrolled into view");
}

/// Scrolls the develop panel back to its top, where the Presets heading
/// is (the histogram above it never scrolls).
fn scroll_panel_home(ui: &mut Harness) {
    use crate::control::widgets;
    let window = ui.app.window();
    let size = window.size().to_logical(window.scale_factor());
    let over = LogicalPosition::new(size.width - 130.0, size.height / 2.0);
    let mut last = None;
    for _ in 0..80 {
        ui.wait(1_000);
        ui.render();
        let at = widgets::find(&ui.app, "develop.section.presets")
            .ok()
            .map(|widget| widget.rect().1);
        if at.is_some() && at == last {
            return;
        }
        last = at;
        for (delay, event) in widgets::scroll(over, 0.0, 600.0) {
            ui.wait(delay.as_millis() as u64);
            ui.dispatch(event);
        }
    }
    panic!("the panel never scrolled back to its top");
}

#[test]
fn white_balance_menu_eyedropper_key_and_escape() {
    let workspace = std::env::temp_dir().join(format!("desktop-wb-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");

    let mut ui = Harness::new(&catalog, &source);
    let app = ui.app.clone_strong();
    let state = app.global::<WhiteBalanceState>();
    assert_eq!(state.get_modes().row_count(), WhiteBalanceMode::ALL.len());
    assert_eq!(state.get_mode_index(), 0);

    // A menu choice is one step and shows the preset's values.
    state.invoke_mode_selected(2);
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(ui.app.get_undo_label(), "Undo White Balance: Daylight");
    assert_eq!(state.get_mode_index(), 2);
    let temperature = ui
        .editor
        .controls
        .iter()
        .find(|row| row.id == "white_balance.temperature")
        .expect("temperature row");
    assert!(!temperature.is_default);
    assert!(
        temperature.display.ends_with(" K"),
        "{}",
        temperature.display
    );
    ui.snapshot("wb-daylight");

    // W arms the eyedropper, Esc disarms it without leaving Develop, and W
    // toggles.
    ui.key('w');
    assert!(state.get_picking());
    ui.dispatch(WindowEvent::KeyPressed {
        text: Key::Escape.into(),
    });
    ui.dispatch(WindowEvent::KeyReleased {
        text: Key::Escape.into(),
    });
    assert!(!state.get_picking());
    assert!(
        !ui.app.global::<LibraryState>().get_active(),
        "still in Develop"
    );
    ui.key('W');
    assert!(state.get_picking());
    ui.key('w');
    assert!(!state.get_picking());

    // Undo returns to As Shot.
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(state.get_mode_index(), 0);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Presence's Detail disclosure (#172): closed by default, so the panel
/// keeps its 13" fit; open, Texture ▸ Threshold and Clarity ▸ Size show as
/// shorter rows beneath the controls they refine, their sliders aligned
/// with the others. Closed again, a change it hides lights it. Before
/// process 9 they are disabled and the first offers Update to Current
/// Process.
#[test]
fn presence_detail_disclosure_shows_threshold_and_size_beneath_their_controls() {
    use crate::control::widgets;
    use catalog_sqlite::EditCatalog;
    use develop_settings::{EditDocument, EditHistory, ProcessVersion};
    const TOGGLE: &str = "develop.section.presence_detail";
    const SUB: [&str; 2] = [
        "slider.detail.texture_threshold",
        "slider.detail.clarity_size",
    ];
    let workspace =
        std::env::temp_dir().join(format!("desktop-presence-detail-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let run = |ui: &Harness, command: &str, params: &str| {
        let params: serde_json::Value = serde_json::from_str(params).expect("params");
        ui.editor.commands.execute(command, &params).expect(command);
    };

    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    for id in SUB {
        assert!(widgets::find(&ui.app, id).is_err(), "{id} starts hidden");
    }
    let toggle = scroll_panel_to(&mut ui, TOGGLE).to_json();
    assert_eq!(
        (&toggle["role"], &toggle["label"], &toggle["expanded"]),
        (&"button".into(), &"Detail".into(), &false.into()),
        "{toggle}"
    );
    click_widget(&mut ui, TOGGLE);
    let rect = |ui: &Harness, id: &str| widgets::find(&ui.app, id).expect(id).rect();
    let order = [
        "slider.detail.texture",
        SUB[0],
        "slider.detail.clarity",
        SUB[1],
    ]
    .map(|id| rect(&ui, id));
    for pair in order.windows(2) {
        assert_eq!((pair[0].0, pair[0].2), (pair[1].0, pair[1].2), "aligned");
        assert!(pair[0].1 < pair[1].1, "in order: {order:?}");
    }
    assert!(order[1].3 < order[0].3, "a sub-control's row is shorter");
    assert_eq!(
        widgets::find(&ui.app, TOGGLE).expect("toggle").to_json()["expanded"],
        true
    );
    for id in SUB {
        assert_eq!(
            widgets::find(&ui.app, id).expect(id).to_json()["enabled"],
            true
        );
    }
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");
    run(
        &ui,
        "develop.set",
        r#"{"detail.texture": 40, "detail.clarity_size": 80}"#,
    );
    ui.render();
    for theme in ["graphite", "warm"] {
        run(&ui, "appearance.theme", &format!(r#"{{"name":"{theme}"}}"#));
        ui.snapshot(&format!("presence-detail-open-{theme}"));
    }

    // Closed, the change it hides lights it.
    click_widget(&mut ui, TOGGLE);
    for id in SUB {
        assert!(widgets::find(&ui.app, id).is_err(), "{id} hidden again");
    }
    let toggle = widgets::find(&ui.app, TOGGLE).expect("toggle").to_json();
    assert!(
        toggle["description"]
            .as_str()
            .is_some_and(|text| text.contains("changed")),
        "{toggle}"
    );
    ui.snapshot("presence-detail-closed-warm");

    // Under process 7 they are disabled; Threshold offers the update.
    let older = workspace.join("older.pef");
    std::fs::write(&older, b"raw").expect("source");
    {
        let mut edits = EditCatalog::open(&catalog).expect("catalog");
        let photo = edits.photo_for_source(&older).expect("photo");
        let document = EditDocument::new(
            DevelopSettings {
                process_version: ProcessVersion::V7,
                ..DevelopSettings::default()
            },
            EditHistory::default(),
        );
        edits.save(&photo, &document).expect("save");
    }
    ui.open(&older);
    run(
        &ui,
        "develop.section",
        r#"{"section":"presence_detail","expanded":true}"#,
    );
    let threshold = scroll_panel_to(&mut ui, SUB[1]);
    assert_eq!(threshold.to_json()["enabled"], false);
    assert_eq!(
        widgets::find(&ui.app, SUB[0]).expect("threshold").to_json()["enabled"],
        false
    );
    let button = widgets::find(&ui.app, "develop.update_process")
        .expect("the Update button")
        .to_json();
    assert_eq!(button["label"], "Update to Current Process", "{button}");
    assert!(
        widgets::find(&ui.app, "develop.update_process#2").is_err(),
        "one Update button"
    );
    assert_eq!(
        widgets::find(&ui.app, "slider.detail.texture")
            .expect("texture")
            .to_json()["enabled"],
        true
    );
    // The pointer leaves the panel, so no tooltip covers it.
    ui.dispatch(WindowEvent::PointerExited);
    ui.render();
    for theme in ["graphite", "warm"] {
        run(&ui, "appearance.theme", &format!(r#"{{"name":"{theme}"}}"#));
        ui.snapshot(&format!("presence-detail-process-7-{theme}"));
    }
    // The button runs `develop.update_process` (SettingsSync, covered by
    // update_process_enables_sharpening_keeps_the_edits_and_undoes).
    ui.editor.edits.borrow_mut().update_process();
    ui.editor.sync_ui(&ui.app);
    ui.render();
    for id in SUB {
        assert_eq!(
            widgets::find(&ui.app, id).expect(id).to_json()["enabled"],
            true,
            "{id}"
        );
    }
    assert!(widgets::find(&ui.app, "develop.update_process").is_err());
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// A mask's Presence rows (#198 step 4) follow the global ones: under
/// process 5 they are disabled and their heading says which process they
/// need; after Update to Current Process they are enabled.
#[test]
fn mask_presence_rows_need_process_six() {
    use crate::control::widgets;
    use catalog_sqlite::EditCatalog;
    use develop_settings::{EditDocument, EditHistory, ProcessVersion};
    let workspace =
        std::env::temp_dir().join(format!("desktop-mask-presence-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    {
        let mut edits = EditCatalog::open(&catalog).expect("catalog");
        let photo = edits.photo_for_source(&source).expect("photo");
        let document = EditDocument::new(
            DevelopSettings {
                process_version: ProcessVersion::V5,
                ..DevelopSettings::default()
            },
            EditHistory::default(),
        );
        edits.save(&photo, &document).expect("save");
    }
    let mut ui = Harness::new(&catalog, &source);
    install_input(&ui.app, Rc::clone(&ui.editor.develop) as Rc<dyn InputHost>);
    ui.editor.develop.set_test_photo(develop::TestPhoto {
        stored: IMAGE,
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: None,
        lens: None,
        dynamic_range: None,
        chromatic: false,
    });
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    assert_eq!(
        ui.editor.edits.borrow().process_version(),
        ProcessVersion::V5
    );
    let commands = Rc::clone(&ui.editor.commands);
    commands
        .execute("develop.mask.add", &serde_json::json!({ "kind": "radial" }))
        .expect("add");
    ui.render();
    click_widget(&mut ui, "develop.masks");
    assert!(ui.app.global::<MaskState>().get_active());
    let enabled =
        |ui: &Harness, id: &str| widgets::find(&ui.app, id).expect(id).to_json()["enabled"] == true;
    for id in ["slider.mask.texture", "slider.mask.clarity"] {
        assert!(!enabled(&ui, id), "{id} needs process 6");
    }
    assert!(enabled(&ui, "slider.mask.exposure"));
    let notes = widgets::list(&ui.app)
        .into_iter()
        .filter(|widget| widget.label.as_deref() == Some("Needs process 6"))
        .count();
    assert_eq!(notes, 1, "the Presence heading says so");

    // As `develop.update_process` does (SettingsSync), with the tool open.
    let change = ui.editor.edits.borrow_mut().update_process();
    ui.editor.apply(Ok(change));
    ui.render();
    for id in ["slider.mask.texture", "slider.mask.clarity"] {
        assert!(enabled(&ui, id), "{id} under the latest process");
    }
    assert!(
        widgets::list(&ui.app)
            .into_iter()
            .all(|widget| widget.label.as_deref() != Some("Needs process 6"))
    );
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Whether the widget `id` reports itself checked to a screen reader,
/// which for a std `Button` is its own `checked`.
fn widget_checked(ui: &Harness, id: &str) -> bool {
    use crate::control::widgets;
    widgets::find(&ui.app, id).expect("widget").to_json()["checked"] == true
}

/// Clicks the widget `id` at its centre, as a person would.
fn click_widget(ui: &mut Harness, id: &str) {
    use crate::control::widgets;
    let at = widgets::find(&ui.app, id).expect("widget").point(0.5, 0.5);
    ui.click(at.x, at.y);
    ui.render();
}

/// The eyedropper's Pick button shows whether picking is armed however it
/// was armed or ended (#113): a checkable `Button` sets its own `checked`
/// on click, which ended a one-way binding to `WhiteBalanceState.picking`.
#[test]
fn white_balance_pick_button_follows_keys_and_clicks() {
    const PICK: &str = "develop.white_balance.pick";
    let workspace =
        std::env::temp_dir().join(format!("desktop-wb-pick-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let mut ui = Harness::new(&workspace.join("catalog.sqlite3"), &source);
    let app = ui.app.clone_strong();
    let state = app.global::<WhiteBalanceState>();
    let follows = |ui: &mut Harness, picking: bool, how: &str| {
        ui.render();
        assert_eq!(state.get_picking(), picking, "{how}: picking");
        assert_eq!(
            widget_checked(ui, PICK),
            picking,
            "{how}: the button follows"
        );
    };
    follows(&mut ui, false, "at first");

    click_widget(&mut ui, PICK);
    follows(&mut ui, true, "clicking Pick");
    ui.press_key(Key::Escape);
    follows(&mut ui, false, "Esc after clicking Pick");

    click_widget(&mut ui, PICK);
    follows(&mut ui, true, "clicking Pick again");
    ui.key('w');
    follows(&mut ui, false, "W after clicking Pick");
    ui.key('w');
    follows(&mut ui, true, "W");
    click_widget(&mut ui, PICK);
    follows(&mut ui, false, "clicking Pick after W");

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Black & White (#130): its button, the Photo menu item and the filter
/// menu follow the photo however it changed — a click, the menu, a filter,
/// a mix slider, undo — and each change is one step that keeps the mix.
#[test]
fn black_white_button_menu_and_filter_follow_the_photo() {
    use crate::control::widgets;
    use develop_settings::{BlackWhiteAdjustments, BlackWhiteFilter};
    use i_slint_core::window::WindowInner;
    const TOGGLE: &str = "develop.black_white.enabled";
    let workspace = std::env::temp_dir().join(format!("desktop-bw-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let mut ui = Harness::new(&workspace.join("catalog.sqlite3"), &source);
    let app = ui.app.clone_strong();
    let state = app.global::<BlackWhiteState>();
    let black_white = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .live()
            .adjustments
            .black_white
            .clone()
    };
    let menu_checked = |ui: &mut Harness| {
        let (_, checked) = menu_item(ui, "Photo", "Black & White");
        WindowInner::from_pub(ui.app.window()).close_all_popups();
        ui.render();
        checked
    };
    let follows = |ui: &mut Harness, on: bool, filter: &str, how: &str| {
        ui.render();
        assert_eq!(black_white(ui).enabled, on, "{how}: the photo");
        assert_eq!(widget_checked(ui, TOGGLE), on, "{how}: the button");
        assert_eq!(menu_checked(ui), on, "{how}: the menu item");
        assert_eq!(
            widgets::find(&ui.app, "slider.black_white.red").is_ok(),
            on,
            "{how}: the mix sliders show while on"
        );
        let filters = state.get_filters();
        let index = state.get_filter_index() as usize;
        assert_eq!(
            filters.row_data(index).map(|label| label.to_string()),
            Some(filter.to_owned()),
            "{how}: the filter menu"
        );
        // "Custom" is offered only while the mix matches no preset.
        assert_eq!(filters.row_count(), if filter == "Custom" { 7 } else { 6 });
    };
    let run = |ui: &Harness, command: &str, params: &str| {
        ui.app
            .global::<Commands>()
            .invoke_run(command.into(), params.into());
    };
    // The row fits the panel like White Balance's menu and Pick button,
    // measured before scrolling, which may take White Balance out of view.
    let right = |ui: &Harness, id: &str| {
        let (x, _, width, _) = widgets::find(&ui.app, id).expect(id).rect();
        x + width
    };
    ui.render();
    let (wb_left, ..) = widgets::find(&ui.app, "develop.white_balance.mode")
        .expect("mode")
        .rect();
    let wb_right = right(&ui, "develop.white_balance.pick");
    scroll_panel_to(&mut ui, TOGGLE);
    follows(&mut ui, false, "Neutral", "at first");
    let (left, ..) = widgets::find(&ui.app, TOGGLE).expect("toggle").rect();
    assert_eq!(left, wb_left);
    assert!(
        right(&ui, "develop.black_white.filter") <= wb_right + 0.5,
        "the filter menu ends inside the panel"
    );

    click_widget(&mut ui, TOGGLE);
    follows(&mut ui, true, "Neutral", "clicking the button");
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(ui.app.get_undo_label(), "Undo Black & White");

    run(&ui, "develop.black_white_filter", r#"{"filter":"red"}"#);
    follows(&mut ui, true, "Red Filter", "the Red filter");
    assert_eq!(ui.steps(), (2, 2));
    assert_eq!(ui.app.get_undo_label(), "Undo Black & White: Red Filter");
    let red = BlackWhiteAdjustments::with_filter(BlackWhiteFilter::Red);
    assert_eq!(black_white(&ui), red);

    // A drag on a mix slider is one step to a custom mix.
    let slider = scroll_panel_to(&mut ui, "slider.black_white.green");
    let from = slider.point(0.5, 0.5);
    let to = LogicalPosition::new(from.x + 30.0, from.y);
    for (delay, event) in widgets::drag(from, to, PointerEventButton::Left) {
        ui.wait(delay.as_millis() as u64);
        ui.dispatch(event);
    }
    follows(&mut ui, true, "Custom", "a mix slider");
    assert_eq!(ui.steps(), (3, 3));
    assert_eq!(ui.app.get_undo_label(), "Undo Green");
    let green = black_white(&ui).green;
    assert!(green > red.green + 5.0, "green {green}");
    scroll_panel_to(&mut ui, TOGGLE);

    // Off keeps the mix, so on again shows the same black & white.
    let (at, _) = menu_item(&mut ui, "Photo", "Black & White");
    ui.click(at.x, at.y);
    follows(&mut ui, false, "Custom", "the menu item");
    assert_eq!(black_white(&ui).green, green, "the mix is kept");
    assert_eq!(ui.steps(), (4, 4));

    ui.shortcut(&[Key::Control], 'z');
    follows(&mut ui, true, "Custom", "undoing off");
    ui.shortcut(&[Key::Control], 'z');
    follows(&mut ui, true, "Red Filter", "undoing the slider");
    click_widget(&mut ui, TOGGLE);
    follows(&mut ui, false, "Red Filter", "clicking the button off");
    assert_eq!(ui.steps(), (3, 3), "the redo branch is replaced");

    // A slider turns black & white on; a filter does too.
    run(&ui, "develop.set", r#"{"black_white.blue": -20}"#);
    follows(&mut ui, true, "Custom", "a slider while off");
    run(&ui, "develop.black_white", r#"{"enabled":false}"#);
    run(&ui, "develop.black_white_filter", r#"{"filter":"yellow"}"#);
    follows(&mut ui, true, "Yellow Filter", "a filter while off");

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The LUT section (#81): it starts collapsed and names the photo's LUT;
/// an import copies the file into the catalog by content and applies it as
/// one step; the menus, the strength slider (a drag is one step), undo,
/// "None" and Reset All follow; a LUT whose file is missing keeps its
/// reference, warns, and comes back when the same file is imported again.
#[test]
fn lut_section_imports_chooses_weakens_and_warns_when_missing() {
    use crate::control::widgets;
    use develop_settings::luts;
    use image_domain::Lut3d;
    let workspace = std::env::temp_dir().join(format!("desktop-lut-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    // A channel swap, and a second LUT only imported later.
    let swap = Lut3d::from_fn(5, |[r, g, b]| [b, r, g]).expect("swap");
    let swap_path = workspace.join("Swap Look.cube");
    std::fs::write(&swap_path, swap.with_title("Swap").to_cube()).expect("cube");
    let later = Lut3d::from_fn(3, |[r, g, b]| [r * 0.5, g, b])
        .expect("later")
        .to_cube();
    let later_id = luts::id_of(later.as_bytes());
    let later_path = workspace.join("ETERNA F-Log2.cube");
    std::fs::write(&later_path, &later).expect("cube");

    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let app = ui.app.clone_strong();
    let state = app.global::<LutState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |command: &str, params: serde_json::Value| {
        commands.execute(command, &params).expect(command);
    };
    let lut = |ui: &Harness| ui.editor.edits.borrow().lut().clone();
    let shown = |ui: &mut Harness, id: &str| {
        ui.render();
        widgets::find(&ui.app, id).is_ok()
    };

    // Collapsed at first: the heading only.
    scroll_panel_to(&mut ui, "develop.section.lut");
    assert!(!shown(&mut ui, "develop.lut.choice"));
    run("develop.section", serde_json::json!({ "section": "lut" }));
    scroll_panel_to(&mut ui, "develop.lut.import");
    assert!(shown(&mut ui, "develop.lut.choice"));
    assert!(
        !shown(&mut ui, "develop.lut.input"),
        "no input without a LUT"
    );
    assert!(
        !shown(&mut ui, "slider.lut.strength"),
        "no strength without a LUT"
    );
    assert_eq!(state.get_names().row_count(), 1, "None only");

    // An import is one step that applies the LUT, copied by content.
    run(
        "develop.lut.import",
        serde_json::json!({ "path": swap_path.to_str().expect("utf-8") }),
    );
    ui.render();
    let applied = lut(&ui);
    let id = applied.id.clone().expect("applied");
    assert_eq!(applied.name, "Swap Look");
    assert_eq!(applied.strength, 100.0);
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(ui.app.get_undo_label(), "Undo LUT: Swap Look");
    let library = luts::library_dir_for(&catalog);
    assert!(library.join(format!("{id}.cube")).is_file());
    assert_eq!(state.get_index(), 1);
    assert!(state.get_has_lut() && !state.get_missing());
    assert!(shown(&mut ui, "develop.lut.input"));
    assert!(ui.editor.edits.borrow().summary().contains("LUT Swap Look"));
    // The original may go: the photo keeps its look.
    std::fs::remove_file(&swap_path).expect("remove the original");
    assert!(!lut(&ui).is_missing());

    // A strength drag is one step.
    let slider = scroll_panel_to(&mut ui, "slider.lut.strength");
    let from = slider.point(0.5, 0.5);
    let to = LogicalPosition::new(from.x - 60.0, from.y);
    for (delay, event) in widgets::drag(from, to, PointerEventButton::Left) {
        ui.wait(delay.as_millis() as u64);
        ui.dispatch(event);
    }
    ui.render();
    let weaker = lut(&ui).strength;
    assert!(weaker < 100.0, "strength {weaker}");
    assert_eq!(ui.steps(), (2, 2));
    assert_eq!(ui.app.get_undo_label(), "Undo Strength");

    // The input menu and the command set the input, one step each.
    run("develop.lut.set", serde_json::json!({ "input": "f_log2" }));
    ui.render();
    assert_eq!(lut(&ui).input, develop_settings::LutInput::FLog2);
    assert_eq!(state.get_input_index(), 2);
    assert_eq!(ui.steps(), (3, 3));
    assert_eq!(ui.app.get_undo_label(), "Undo LUT Input: F-Log2");

    // None (an explicit null) clears it; undo brings it back as it was.
    run("develop.lut.set", serde_json::json!({ "id": null }));
    ui.render();
    assert!(lut(&ui).is_default());
    assert_eq!(state.get_index(), 0);
    assert!(!shown(&mut ui, "slider.lut.strength"));
    assert_eq!(ui.steps(), (4, 4));
    ui.shortcut(&[Key::Control], 'z');
    ui.render();
    assert_eq!(lut(&ui).strength, weaker);
    assert_eq!(lut(&ui).input, develop_settings::LutInput::FLog2);
    assert_eq!(state.get_index(), 1);

    // Collapsed, the heading names the LUT.
    run(
        "develop.section",
        serde_json::json!({ "section": "lut", "expanded": false }),
    );
    assert!(!shown(&mut ui, "develop.lut.choice"));
    run(
        "develop.section",
        serde_json::json!({ "section": "lut", "expanded": true }),
    );

    // Reset All clears it.
    let change = ui.editor.edits.borrow_mut().reset_all();
    ui.editor.apply(Ok(change));
    ui.render();
    assert!(lut(&ui).is_default());
    ui.shortcut(&[Key::Control], 'z');
    ui.render();
    assert_eq!(lut(&ui).id.as_deref(), Some(id.as_str()));

    // A LUT whose file is missing keeps its reference and warns...
    let missing = develop_settings::LutAdjustments::with_lut(
        &later_id,
        "ETERNA F-Log2",
        develop_settings::LutInput::FLog2,
    );
    let change = ui.editor.edits.borrow_mut().set_lut(missing.clone(), "LUT");
    ui.editor.apply(Ok(change));
    ui.render();
    assert_eq!(lut(&ui), missing);
    assert!(state.get_missing());
    assert!(shown(&mut ui, "develop.lut.missing"));
    assert!(ui.editor.edits.borrow().summary().contains("(missing)"));
    assert_eq!(state.get_index(), 2, "listed after the library's LUTs");
    // ...until the same file is imported again.
    run(
        "develop.lut.import",
        serde_json::json!({ "path": later_path.to_str().expect("utf-8") }),
    );
    ui.render();
    assert_eq!(lut(&ui).id.as_deref(), Some(later_id.as_str()));
    assert!(!state.get_missing());
    assert!(!shown(&mut ui, "develop.lut.missing"));
    assert_eq!(state.get_names().row_count(), 3, "None and two LUTs");

    // Unknown LUTs and a strength without a LUT are clear errors.
    let error = commands
        .execute("develop.lut.set", &serde_json::json!({ "id": "Nope" }))
        .expect_err("unknown");
    assert!(error.to_string().contains("Swap Look"), "{error}");
    run("develop.lut.set", serde_json::json!({ "id": "none" }));
    commands
        .execute("develop.lut.set", &serde_json::json!({ "strength": 50 }))
        .expect_err("no LUT");
    let error = commands
        .execute(
            "develop.lut.import",
            &serde_json::json!({ "path": source.to_str().expect("utf-8") }),
        )
        .expect_err("not a LUT");
    assert!(error.to_string().contains("cannot be imported"), "{error}");

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// A long dropdown list (#264 review): at most `Metrics.dropdown-max-rows`
/// rows show and the rest scroll, so the last of 50 LUTs can be reached and
/// chosen with the wheel and with the keys, which keep the highlighted row
/// in view.
#[test]
fn long_dropdown_lists_scroll_by_wheel_and_keys() {
    use crate::control::widgets;
    use image_domain::Lut3d;
    const COUNT: usize = 50;
    let workspace =
        std::env::temp_dir().join(format!("desktop-long-dropdown-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let app = ui.app.clone_strong();
    let state = app.global::<LutState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |command: &str, params: serde_json::Value| {
        commands.execute(command, &params).expect(command);
    };
    for index in 0..COUNT {
        let gain = 0.3 + index as f32 / 100.0;
        let lut = Lut3d::from_fn(2, |[r, g, b]| [r * gain, g, b]).expect("lut");
        let path = workspace.join(format!("Look {index:02}.cube"));
        std::fs::write(&path, lut.to_cube()).expect("cube");
        run(
            "develop.lut.import",
            serde_json::json!({ "path": path.to_str().expect("utf-8") }),
        );
    }
    run("develop.lut.set", serde_json::json!({ "id": null }));
    run("develop.section", serde_json::json!({ "section": "lut" }));
    ui.render();
    let names = state.get_names();
    assert_eq!(names.row_count(), COUNT + 1, "None and every LUT");
    let last = COUNT;
    let last_name = names.row_data(last).expect("last").to_string();
    let lut_name = |ui: &Harness| ui.editor.edits.borrow().lut().name.clone();
    let row = |index: usize| format!("develop.lut.choice.{index}");
    let shown = |ui: &mut Harness, id: &str| {
        ui.render();
        widgets::find(&ui.app, id).is_ok()
    };
    let max_rows = app.global::<Metrics>().get_dropdown_max_rows() as usize;
    assert!(max_rows < COUNT);

    // The list opens on None with as many rows as fit the cap.
    scroll_panel_to(&mut ui, "develop.lut.import");
    click_widget(&mut ui, "develop.lut.choice");
    assert!(shown(&mut ui, &row(0)), "the list is open");
    assert!(shown(&mut ui, &row(max_rows - 1)));
    assert!(!shown(&mut ui, &row(max_rows + 1)), "the rest scroll");
    assert!(!shown(&mut ui, &row(last)));

    // The wheel over the list brings the last row in; a click chooses it.
    let over = widgets::find(&ui.app, &row(2))
        .expect("row")
        .point(0.5, 0.5);
    for _ in 0..40 {
        if shown(&mut ui, &row(last)) {
            break;
        }
        for (delay, event) in widgets::scroll(over, 0.0, -60.0) {
            ui.wait(delay.as_millis() as u64);
            ui.dispatch(event);
        }
    }
    assert!(shown(&mut ui, &row(last)), "the wheel reaches the last row");
    assert!(!shown(&mut ui, &row(0)));
    click_widget(&mut ui, &row(last));
    assert!(!shown(&mut ui, &row(last)), "the list closed");
    assert_eq!(state.get_index(), last as i32);
    assert_eq!(lut_name(&ui), last_name);

    // Back to None; the keys walk down to the last row, keeping the
    // highlighted one in view, and Return chooses it.
    run("develop.lut.set", serde_json::json!({ "id": null }));
    ui.render();
    assert_eq!(state.get_index(), 0);
    click_widget(&mut ui, "develop.lut.choice");
    assert!(shown(&mut ui, &row(0)));
    for _ in 0..last {
        ui.press_key(Key::DownArrow);
    }
    assert!(shown(&mut ui, &row(last)), "Down follows the highlight");
    assert!(!shown(&mut ui, &row(0)));
    for _ in 0..max_rows + 2 {
        ui.press_key(Key::UpArrow);
    }
    let up = last - max_rows - 2;
    assert!(shown(&mut ui, &row(up)), "Up follows the highlight");
    assert!(!shown(&mut ui, &row(last)));
    ui.press_key(Key::Home);
    assert!(shown(&mut ui, &row(0)), "Home");
    ui.press_key(Key::End);
    assert!(shown(&mut ui, &row(last)), "End");
    ui.press_key(Key::Return);
    assert!(!shown(&mut ui, &row(last)), "the list closed");
    assert_eq!(state.get_index(), last as i32);
    assert_eq!(lut_name(&ui), last_name);

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// A long list of items (#264 review), here the crop aspects with every
/// saved ratio: it opens scrolled to the current choice, which is highlighted,
/// so Down goes on from there, as in a list of labels.
#[test]
fn long_item_dropdowns_open_on_the_current_choice() {
    use crate::control::widgets;
    let (mut ui, workspace, _library) = lens_crop_harness("long-item-dropdown");
    layout::install(&ui.app, &ui.editor.commands, None, || {});
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let shown = |ui: &mut Harness, id: &str| {
        ui.render();
        widgets::find(&ui.app, id).is_ok()
    };
    ui.render();
    ui.key('r');
    ui.render();
    assert!(crop.get_active());
    for index in 0..crate::crop::CropPresets::MAX_SAVED {
        let ratio = format!("{}:100", 101 + index);
        assert!(crop.invoke_save_custom(ratio.as_str().into()), "{ratio}");
    }
    let items: Vec<_> = crop.get_aspect_items().iter().collect();
    let max_rows = app.global::<Metrics>().get_dropdown_max_rows() as usize;
    // The last saved ratio but one, past the rows that show.
    let current = items.len() - 3;
    assert!(current >= max_rows, "{} items", items.len());
    assert!(items[current].removable && items[current + 1].removable);
    let row = |index: usize| format!("crop.aspect.{}", items[index].id);
    let preset = |index: usize| crop.get_preset() == items[index].label;
    crop.invoke_apply_custom(items[current].label.clone());
    ui.render();
    assert!(preset(current));

    let at = widgets::find(&ui.app, "crop.aspect")
        .expect("crop.aspect")
        .point(0.5, 0.5);
    ui.click(at.x, at.y);
    assert!(
        shown(&mut ui, &row(current)),
        "the current choice is in view"
    );
    assert!(!shown(&mut ui, &row(0)), "scrolled to it");
    ui.press_key(Key::DownArrow);
    ui.press_key(Key::Return);
    assert!(!shown(&mut ui, &row(current + 1)), "the list closed");
    assert!(preset(current + 1), "Down went on from the current choice");
    // Every opening finds the current row again.
    ui.click(at.x, at.y);
    assert!(
        shown(&mut ui, &row(current + 1)),
        "reopened on the new choice"
    );
    ui.press_key(Key::Escape);
    assert!(!shown(&mut ui, &row(current + 1)), "Esc closes");

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Whether the keyboard focus ring (B, #264) shows round widget `id`: its
/// colour in the band just above the widget's top edge.
fn ringed(ui: &Harness, id: &str) -> bool {
    let Ok(widget) = crate::control::widgets::find(&ui.app, id) else {
        return false;
    };
    let (left, top, width, _) = widget.rect();
    let ring = ui.app.global::<Palette>().get_focus_ring();
    let ring = (ring.red(), ring.green(), ring.blue());
    let y = (top - 2.0).floor() as u32;
    ((left + width * 0.3) as u32..(left + width * 0.7) as u32).any(|x| ui.pixel(x, y) == ring)
}

/// Tab and Shift+Tab in the Export, Lightroom and Preset Import dialogs
/// (#264 review): they go round the dialog's own controls, showing the
/// focus ring, with the dialog itself as the one stop between the last and
/// the first; they never reach the window under it, and Esc still closes.
#[test]
fn dialogs_take_tab_and_shift_tab_round_their_own_controls() {
    let workspace = std::env::temp_dir().join(format!("desktop-dialog-tab-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let app = ui.app.clone_strong();
    let side = |ui: &mut Harness| {
        ui.render();
        crate::control::widgets::find(&ui.app, "splitter.side").is_ok()
    };
    assert!(side(&mut ui));
    let closed = Rc::new(Cell::new(0));

    let export = app.global::<ExportState>();
    let lightroom = app.global::<LightroomState>();
    let presets = app.global::<PresetImportState>();
    for close in 0..3 {
        let count = Rc::clone(&closed);
        let weak = app.as_weak();
        let closed = move || {
            count.set(count.get() + 1);
            let app = weak.upgrade().expect("app");
            app.global::<ExportState>().set_dialog_open(false);
            app.global::<LightroomState>().set_dialog_open(false);
            app.global::<PresetImportState>().set_open(false);
        };
        match close {
            0 => export.on_close_dialog(closed),
            1 => lightroom.on_close_dialog(closed),
            _ => presets.on_cancel(closed),
        }
    }

    // The dialog's name, how to open it, and its first, second and last
    // controls in Tab order.
    type Dialog<'a> = (&'a str, &'a dyn Fn(bool), [&'a str; 3]);
    let dialogs: [Dialog; 3] = [
        (
            "Export",
            &|open| export.set_dialog_open(open),
            ["export.choose_folder", "export.size", "export.start"],
        ),
        (
            "Lightroom",
            &|open| lightroom.set_dialog_open(open),
            ["lightroom.close", "lightroom.import", "lightroom.import"],
        ),
        (
            "Preset Import",
            &|open| presets.set_open(open),
            [
                "preset_import.group",
                "preset_import.close",
                "preset_import.import",
            ],
        ),
    ];
    for (name, open, [first, second, last]) in dialogs {
        open(true);
        ui.render();
        let ring = |ui: &mut Harness| {
            ui.render();
            [first, second, last]
                .into_iter()
                .filter(|id| ringed(ui, id))
                .collect::<Vec<_>>()
        };
        assert_eq!(ring(&mut ui), Vec::<&str>::new(), "{name}: opened");
        ui.press_key(Key::Tab);
        assert_eq!(ring(&mut ui), [first], "{name}: Tab");
        ui.press_key(Key::Tab);
        assert!(ring(&mut ui).contains(&second), "{name}: Tab again");
        ui.shortcut(&[Key::Shift], Key::Tab.into());
        assert_eq!(ring(&mut ui), [first], "{name}: Shift+Tab");
        // Before the first control: the dialog, then round to its last.
        ui.shortcut(&[Key::Shift], Key::Tab.into());
        assert_eq!(ring(&mut ui), Vec::<&str>::new(), "{name}: the dialog");
        ui.shortcut(&[Key::Shift], Key::Tab.into());
        assert!(ring(&mut ui).contains(&last), "{name}: round to the last");
        // After the last: the dialog, then the first again.
        ui.press_key(Key::Tab);
        assert_eq!(ring(&mut ui), Vec::<&str>::new(), "{name}: the dialog");
        ui.press_key(Key::Tab);
        assert_eq!(ring(&mut ui), [first], "{name}: round to the first");
        assert!(side(&mut ui), "{name}: Tab never reached the window");
        let before = closed.get();
        ui.press_key(Key::Escape);
        assert_eq!(closed.get(), before + 1, "{name}: Esc closes");
        open(false);
        ui.render();
    }

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The Lens panel's "Profile corrections" checkbox and its Photo
/// menu item (#92) follow the photo, toggle in one undo step, and are
/// disabled, with the reason as their hint, while the photo opens, where
/// its file has no profile, and under an older process until it updates.
/// A file with only a chromatic aberration profile (#167) can use it too.
#[test]
fn lens_profile_checkbox_follows_the_photo_and_explains_when_disabled() {
    use crate::control::widgets;
    use catalog_sqlite::EditCatalog;
    use develop_settings::{EditDocument, EditHistory, ProcessVersion};
    use i_slint_core::window::WindowInner;
    const CHECKBOX: &str = "develop.lens.profile";
    let workspace = std::env::temp_dir().join(format!("desktop-lens-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let source = workspace.join("photo.raf");
    let older = workspace.join("older.raf");
    for path in [&source, &older] {
        std::fs::write(path, b"raw").expect("source");
    }
    {
        // `older` was edited under process 6.
        let mut edits = EditCatalog::open(&catalog).expect("catalog");
        let photo = edits.photo_for_source(&older).expect("photo");
        let document = EditDocument::new(
            DevelopSettings {
                process_version: ProcessVersion::V6,
                ..DevelopSettings::default()
            },
            EditHistory::default(),
        );
        edits.save(&photo, &document).expect("save");
    }
    let lens = image_domain::LensDistortion::new(IMAGE, [-0.04, 0.0, 0.006]).expect("barrel");
    let mut ui = Harness::new(&catalog, &source);
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let state = app.global::<LensState>();
    let photo = |lens| develop::TestPhoto {
        stored: IMAGE,
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: None,
        lens,
        dynamic_range: None,
        chromatic: false,
    };
    let inspect = |ui: &Harness| crate::control::lens_report(&ui.editor);
    let menu = |ui: &mut Harness| {
        let (at, checked) = menu_item(ui, "Photo", "Lens Profile Corrections");
        WindowInner::from_pub(ui.app.window()).close_all_popups();
        ui.render();
        (at, checked)
    };
    let follows = |ui: &mut Harness, on: bool, how: &str| {
        ui.render();
        assert_eq!(
            ui.editor.edits.borrow().profile_corrections(),
            on,
            "{how}: the photo"
        );
        assert_eq!(widget_checked(ui, CHECKBOX), on, "{how}: the checkbox");
        assert_eq!(menu(ui).1, on, "{how}: the menu item");
        let lens = inspect(ui);
        assert_eq!(lens["enabled"], on, "{how}: {lens}");
        assert_eq!(lens["applied"], on, "{how}: {lens}");
        assert_eq!(
            ui.editor
                .develop
                .framing()
                .expect("framing")
                .lens()
                .is_some(),
            on,
            "{how}: the framing"
        );
    };
    let disabled = |ui: &mut Harness, reason: &str, how: &str| {
        ui.render();
        assert!(!state.get_available(), "{how}");
        let checkbox = widgets::find(&ui.app, CHECKBOX)
            .expect("checkbox")
            .to_json();
        assert_eq!(checkbox["enabled"], false, "{how}: {checkbox}");
        assert!(
            checkbox["description"]
                .as_str()
                .is_some_and(|text| text.contains(reason)),
            "{how}: {checkbox}"
        );
        assert!(!commands.is_enabled(CHECKBOX), "{how}");
        assert_eq!(inspect(ui)["available"], false, "{how}");
        assert!(
            inspect(ui)["reason"]
                .as_str()
                .is_some_and(|text| text.contains(reason)),
            "{how}"
        );
    };

    // Where the panel's rows end, measured before scrolling (as the black
    // & white row is).
    ui.render();
    let (x, _, width, _) = widgets::find(&ui.app, "develop.white_balance.pick")
        .expect("pick")
        .rect();
    let panel_right = x + width;
    // Lens starts collapsed (#204); open, the box is its first row.
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.render();
    assert!(widgets::find(&ui.app, CHECKBOX).is_err(), "collapsed");
    commands
        .execute(
            "develop.section",
            &serde_json::json!({ "section": "lens", "expanded": true }),
        )
        .expect("open Lens");
    // Headless, the photo never opens: the box waits for it.
    let checkbox = scroll_panel_to(&mut ui, CHECKBOX).to_json();
    assert_eq!(
        (&checkbox["role"], &checkbox["label"]),
        (&"checkbox".into(), &"Profile corrections".into()),
        "{checkbox}"
    );
    disabled(&mut ui, "still opening", "while opening");
    assert_eq!(inspect(&ui)["has_profile"], serde_json::Value::Null);
    // Its own row beneath the Lens heading (#204), nothing beside the
    // heading, inside the panel: it ends where the rows do.
    let right = |ui: &Harness, id: &str| {
        let (x, _, width, _) = widgets::find(&ui.app, id).expect(id).rect();
        x + width
    };
    let (_, heading_top, _, heading_height) = widgets::find(&ui.app, "develop.section.lens")
        .expect("heading")
        .rect();
    let (_, top, _, height) = widgets::find(&ui.app, CHECKBOX).expect("checkbox").rect();
    assert_eq!(
        (top, height),
        (
            heading_top + heading_height,
            ui.app.global::<Metrics>().get_group_heading_height()
        ),
        "a sub-heading's height under the heading"
    );
    assert!(
        right(&ui, CHECKBOX) <= panel_right + 0.5,
        "{:?} ends past the panel's {panel_right}",
        widgets::find(&ui.app, CHECKBOX).expect("checkbox").rect()
    );

    // A file with a profile, new under process 7: on.
    ui.editor.develop.set_test_photo(photo(Some(lens)));
    ui.editor.sync_ui(&app);
    assert!(state.get_available());
    assert_eq!(inspect(&ui)["has_profile"], true);
    assert!((inspect(&ui)["corner_percent"].as_f64().unwrap() + 3.4).abs() < 1e-9);
    follows(&mut ui, true, "at first");
    ui.snapshot("lens-1-on");

    click_widget(&mut ui, CHECKBOX);
    follows(&mut ui, false, "clicking the checkbox");
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(ui.app.get_undo_label(), "Undo Profile Corrections");
    assert_eq!(inspect(&ui)["corner_percent"], serde_json::Value::Null);
    ui.snapshot("lens-2-off");

    let (at, _) = menu_item(&mut ui, "Photo", "Lens Profile Corrections");
    ui.click(at.x, at.y);
    follows(&mut ui, true, "the menu item");
    assert_eq!(ui.steps(), (2, 2));
    ui.shortcut(&[Key::Control], 'z');
    follows(&mut ui, false, "undo");
    commands
        .execute(CHECKBOX, &serde_json::json!({ "enabled": true }))
        .expect("on");
    follows(&mut ui, true, "the command");
    // Without `enabled` it toggles.
    commands
        .execute(CHECKBOX, &serde_json::Value::Null)
        .expect("toggle");
    follows(&mut ui, false, "the command toggling");

    // A file without a profile (a PEF, an older RAF): disabled, unchecked
    // is not forced, and the manual slider still works.
    ui.editor.develop.set_test_photo(photo(None));
    ui.editor.sync_ui(&app);
    disabled(&mut ui, "no lens profile", "without a profile");
    assert_eq!(inspect(&ui)["has_profile"], false);
    assert_eq!(inspect(&ui)["applied"], false);
    assert!(
        commands
            .execute(CHECKBOX, &serde_json::json!({ "enabled": true }))
            .is_err()
    );

    // Edited under process 6: disabled until the photo updates.
    ui.open(&older);
    ui.editor.develop.set_test_photo(photo(Some(lens)));
    ui.editor.sync_ui(&app);
    scroll_panel_to(&mut ui, CHECKBOX);
    disabled(&mut ui, "need process 7", "under process 6");
    assert_eq!(inspect(&ui)["applied"], false);
    assert!(
        ui.editor
            .develop
            .framing()
            .expect("framing")
            .lens()
            .is_none()
    );
    // As Photo ▸ Update to Current Process does in Develop.
    let change = ui.editor.edits.borrow_mut().update_process();
    ui.editor.apply(Ok(change));
    ui.editor.sync_ui(&app);
    assert!(state.get_available());
    follows(&mut ui, true, "after updating the process");
    assert_eq!(inspect(&ui)["chromatic"]["has_profile"], false);
    assert_eq!(inspect(&ui)["chromatic"]["applied"], false);

    // A file with only a lateral chromatic aberration profile (an XF10
    // RAF, #167): available from process 12, where it corrects the colour
    // fringes and no distortion.
    ui.editor.develop.set_test_photo(develop::TestPhoto {
        chromatic: true,
        ..photo(None)
    });
    ui.editor.sync_ui(&app);
    ui.render();
    assert!(state.get_available(), "{}", inspect(&ui));
    let lens = inspect(&ui);
    assert_eq!(lens["has_profile"], false, "{lens}");
    assert_eq!(lens["applied"], false, "{lens}");
    assert_eq!(lens["chromatic"]["has_profile"], true, "{lens}");
    assert_eq!(lens["chromatic"]["applied"], true, "{lens}");
    click_widget(&mut ui, CHECKBOX);
    ui.render();
    assert!(!ui.editor.edits.borrow().profile_corrections());
    assert_eq!(inspect(&ui)["chromatic"]["applied"], false);

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The Light heading's as-shot dynamic range note (#174): a read-only
/// "DR 200 %: +1 EV" on photos the camera exposed darker, inside the
/// heading's row (no row of its own, collapsed or not), with its meaning
/// as the accessible description. Under an older process it says the
/// photo needs process 8 until it updates. The baseline belongs to each
/// photo's file: pasted Exposure stays relative, and a DR 100 % photo
/// shows no note and gets no baseline.
#[test]
fn dynamic_range_note_follows_the_photo_and_its_process() {
    use crate::control::widgets;
    use catalog_sqlite::EditCatalog;
    use develop_settings::{EditDocument, EditHistory, ProcessVersion, Section, SettingsTransfer};
    use raw_loader::{AsShotDynamicRange, DynamicRangeMode};
    const NOTE: &str = "develop.light.dynamic_range";
    let workspace = std::env::temp_dir().join(format!(
        "desktop-dynamic-range-check-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let source = workspace.join("dr200.raf");
    let plain = workspace.join("dr100.raf");
    let older = workspace.join("older.raf");
    for path in [&source, &plain, &older] {
        std::fs::write(path, b"raw").expect("source");
    }
    {
        // `older` was edited under process 7.
        let mut edits = EditCatalog::open(&catalog).expect("catalog");
        let photo = edits.photo_for_source(&older).expect("photo");
        let document = EditDocument::new(
            DevelopSettings {
                process_version: ProcessVersion::V7,
                ..DevelopSettings::default()
            },
            EditHistory::default(),
        );
        edits.save(&photo, &document).expect("save");
    }
    let dr = |mode, development, auto| AsShotDynamicRange {
        mode,
        development: Some(development),
        auto,
    };
    let dr200 = dr(DynamicRangeMode::Auto, 100, Some(200));
    let dr100 = dr(DynamicRangeMode::Manual, 100, None);
    let dr400 = dr(DynamicRangeMode::Manual, 400, None);
    let photo = |dynamic_range| develop::TestPhoto {
        stored: IMAGE,
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: None,
        lens: None,
        dynamic_range,
        chromatic: false,
    };
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let state = app.global::<DynamicRangeState>();
    let inspect = |ui: &Harness| crate::control::dynamic_range_report(&ui.editor);
    let shown = |ui: &mut Harness, text: &str, how: &str| {
        ui.render();
        assert!(state.get_shown(), "{how}");
        let note = widgets::find(&ui.app, NOTE)
            .unwrap_or_else(|error| panic!("{how}: {error}"))
            .to_json();
        assert_eq!(
            (&note["role"], &note["label"]),
            (&"text".into(), &text.into()),
            "{how}: {note}"
        );
        assert!(
            note["description"]
                .as_str()
                .is_some_and(|text| text.contains("darker to keep its highlights")),
            "{how}: {note}"
        );
        assert_eq!(inspect(ui)["note"], text, "{how}");
    };
    let hidden = |ui: &mut Harness, how: &str| {
        ui.render();
        assert!(!state.get_shown(), "{how}");
        assert!(widgets::find(&ui.app, NOTE).is_err(), "{how}");
        assert_eq!(inspect(ui)["note"], serde_json::Value::Null, "{how}");
        assert_eq!(inspect(ui)["applied"], false, "{how}");
        assert_eq!(inspect(ui)["applied_ev"], 0.0, "{how}");
    };

    // Where the panel's rows end, measured before scrolling.
    ui.render();
    let (x, _, width, _) = widgets::find(&ui.app, "develop.white_balance.pick")
        .expect("pick")
        .rect();
    let panel_right = x + width;
    // Headless, the photo never opens: nothing to note yet.
    hidden(&mut ui, "while opening");
    assert_eq!(inspect(&ui)["setting"], serde_json::Value::Null);

    // DR Auto chose 200 %, new under process 8: +1 EV, applied.
    ui.editor.develop.set_test_photo(photo(Some(dr200)));
    ui.editor.sync_ui(&app);
    assert_eq!(
        ui.editor.edits.borrow().process_version(),
        ProcessVersion::LATEST
    );
    shown(&mut ui, "DR Auto 200 %: +1 EV", "DR Auto 200 %");
    let report = inspect(&ui);
    assert_eq!(report["setting"], "auto", "{report}");
    assert_eq!(report["development_percent"], 100, "{report}");
    assert_eq!(report["auto_percent"], 200, "{report}");
    assert_eq!(report["percent"], 200, "{report}");
    assert_eq!(report["baseline_ev"], 1.0, "{report}");
    assert_eq!(report["applied"], true, "{report}");
    assert_eq!(report["applied_ev"], 1.0, "{report}");
    // In the Light heading's row, inside the panel: no row of its own.
    let heading = widgets::find(&ui.app, "develop.section.light")
        .expect("heading")
        .rect();
    let note = widgets::find(&ui.app, NOTE).expect("note").rect();
    assert_eq!(
        (note.1, note.3),
        (heading.1, heading.3),
        "{note:?} {heading:?}"
    );
    assert!(note.0 >= heading.0 + heading.2, "{note:?} {heading:?}");
    assert!(
        note.0 + note.2 <= panel_right + 0.5,
        "{note:?} ends past the panel's {panel_right}"
    );
    let exposure = widgets::find(&ui.app, "slider.light.exposure")
        .expect("exposure")
        .rect();
    assert!(exposure.1 >= heading.1 + heading.3, "the rows stay put");
    // The Exposure slider still starts, and resets, at 0: the baseline
    // is the file's, not an adjustment.
    assert_eq!(ui.exposure(), 0.0);
    // Hovering shows what it means, above the row, inside the panel.
    const HINT: &str = "develop.light.dynamic_range_hint";
    assert!(widgets::find(&ui.app, HINT).is_err());
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(note.0 + note.2 / 2.0, note.1 + note.3 / 2.0),
    });
    ui.wait(600);
    ui.render();
    let hint = widgets::find(&ui.app, HINT).expect("hint");
    assert!(
        hint.label
            .as_deref()
            .is_some_and(|text| text.contains("1 stop darker")),
        "{}",
        hint.to_json()
    );
    let (hint_x, hint_y, hint_width, hint_height) = hint.rect();
    assert!(hint_y + hint_height <= note.1, "above the note");
    assert!(hint_x >= heading.0 - 0.5 && hint_x + hint_width <= panel_right + 0.5);
    let unlabelled = widgets::unlabelled(&ui.app);
    assert!(unlabelled.is_empty(), "{unlabelled:#?}");
    ui.snapshot("dynamic-range-1-dr200");
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(4.0, 4.0),
    });
    ui.render();
    assert!(widgets::find(&ui.app, HINT).is_err());
    // Both themes draw it from their palette.
    commands
        .execute("appearance.theme", &serde_json::json!({ "name": "warm" }))
        .expect("theme");
    shown(&mut ui, "DR Auto 200 %: +1 EV", "Warm");
    ui.snapshot("dynamic-range-2-warm");
    commands
        .execute(
            "appearance.theme",
            &serde_json::json!({ "name": "graphite" }),
        )
        .expect("theme");
    // Collapsed, the heading still notes it.
    commands
        .execute(
            "develop.section",
            &serde_json::json!({ "section": "light" }),
        )
        .expect("collapse");
    shown(&mut ui, "DR Auto 200 %: +1 EV", "collapsed");
    assert!(widgets::find(&ui.app, "slider.light.exposure").is_err());
    ui.snapshot("dynamic-range-3-collapsed");
    commands
        .execute(
            "develop.section",
            &serde_json::json!({ "section": "light" }),
        )
        .expect("expand");

    // +0.5 EV on top of the baseline, copied to a DR 100 % photo: the
    // paste carries the 0.5, never the baseline, and no note shows.
    let exposure = ControlId::EXPOSURE.as_str();
    app.invoke_control_changed(exposure.into(), 0.5);
    app.invoke_control_released(exposure.into());
    let copied = SettingsTransfer::new(
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .clone(),
        Section::ALL,
    );
    ui.open(&plain);
    ui.editor.develop.set_test_photo(photo(Some(dr100)));
    ui.editor.sync_ui(&app);
    hidden(&mut ui, "DR 100 %");
    assert_eq!(inspect(&ui)["percent"], 100);
    assert_eq!(inspect(&ui)["baseline_ev"], 0.0);
    let change = ui
        .editor
        .edits
        .borrow_mut()
        .paste(&copied, "Paste Settings");
    ui.editor.apply(Ok(change));
    assert_eq!(ui.exposure(), 0.5);
    hidden(&mut ui, "DR 100 % after the paste");

    // And back: a DR 400 % photo gets its own +2 EV under the same paste.
    ui.open(&source);
    ui.editor.develop.set_test_photo(photo(Some(dr400)));
    ui.editor.sync_ui(&app);
    let change = ui
        .editor
        .edits
        .borrow_mut()
        .paste(&copied, "Paste Settings");
    ui.editor.apply(Ok(change));
    assert_eq!(ui.exposure(), 0.5);
    shown(&mut ui, "DR 400 %: +2 EV", "DR 400 % after the paste");
    assert_eq!(inspect(&ui)["applied_ev"], 2.0);

    // Edited under process 7: the note says what it needs, and the
    // baseline waits until the photo updates.
    ui.open(&older);
    ui.editor.develop.set_test_photo(photo(Some(dr200)));
    ui.editor.sync_ui(&app);
    shown(&mut ui, "DR Auto 200 %: needs process 8", "under process 7");
    assert!(!state.get_applied());
    let report = inspect(&ui);
    assert_eq!(report["baseline_ev"], 1.0, "{report}");
    assert_eq!(report["applied"], false, "{report}");
    assert_eq!(report["applied_ev"], 0.0, "{report}");
    assert!(
        report["description"]
            .as_str()
            .is_some_and(|text| text.contains("Update to Current Process")),
        "{report}"
    );
    ui.snapshot("dynamic-range-4-needs-process");
    // As Photo ▸ Update to Current Process does in Develop.
    let change = ui.editor.edits.borrow_mut().update_process();
    ui.editor.apply(Ok(change));
    ui.editor.sync_ui(&app);
    shown(
        &mut ui,
        "DR Auto 200 %: +1 EV",
        "after updating the process",
    );
    assert!(state.get_applied());
    assert_eq!(inspect(&ui)["applied_ev"], 1.0);

    // A file without the tags (a PEF): nothing.
    ui.editor.develop.set_test_photo(photo(None));
    ui.editor.sync_ui(&app);
    hidden(&mut ui, "no dynamic range");
    assert_eq!(inspect(&ui)["setting"], serde_json::Value::Null);

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// A click on the photo picks its white balance and ends picking, and the
/// Pick button follows (#113). Picking needs the opened photo, so this runs
/// the develop pool on a headless GPU adapter and passes without one.
#[test]
fn white_balance_pick_button_follows_a_pick_on_the_photo() {
    const PICK: &str = "develop.white_balance.pick";
    let Some(compositor) = headless_compositor() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef");
    let workspace = std::env::temp_dir().join(format!(
        "desktop-wb-photo-pick-check-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let mut ui = Harness::start(&workspace.join("catalog.sqlite3"));
    ui.editor.develop.start_on(compositor);
    install_input(&ui.app, Rc::clone(&ui.editor.develop) as Rc<dyn InputHost>);
    ui.app.global::<LibraryState>().set_active(false);
    ui.editor
        .open_photo(&source, develop::Surroundings::default());
    let deadline = Instant::now() + Duration::from_secs(300);
    while !(ui.editor.develop.render_report().opened && ui.app.get_controls_enabled()) {
        assert!(Instant::now() < deadline, "the photo did not open");
        assert_eq!(*ui.editor.fatal_error.borrow(), None);
        ui.editor.develop.pump();
        slint::platform::update_timers_and_animations();
        std::thread::sleep(Duration::from_millis(2));
    }
    ui.render();
    let app = ui.app.clone_strong();
    let state = app.global::<WhiteBalanceState>();
    let undo = ui.steps().0;

    click_widget(&mut ui, PICK);
    assert!(state.get_picking());
    assert!(widget_checked(&ui, PICK), "clicking Pick checks it");
    click_widget(&mut ui, "develop.viewport");
    assert!(!state.get_picking(), "a click on the photo picks");
    assert!(!widget_checked(&ui, PICK), "the button follows the pick");
    assert_eq!(ui.steps().0, undo + 1, "the pick is one step");

    ui.key('w');
    assert!(widget_checked(&ui, PICK), "W checks it");
    click_widget(&mut ui, "develop.viewport");
    assert!(!state.get_picking());
    assert!(!widget_checked(&ui, PICK), "the button follows the pick");

    // The crop tool owns clicks on the photo, so opening it ends picking.
    click_widget(&mut ui, PICK);
    assert!(state.get_picking());
    ui.key('r');
    assert!(
        app.global::<CropState>().get_active(),
        "the crop tool is open"
    );
    assert!(!state.get_picking(), "the crop tool ends picking");
    ui.render();
    assert!(
        crate::control::widgets::find(&ui.app, PICK).is_err(),
        "the crop panel (#177) hides White Balance"
    );
    ui.press_key(Key::Escape);
    assert!(!app.global::<CropState>().get_active());
    ui.render();
    assert!(
        !widget_checked(&ui, PICK),
        "the button followed the crop tool"
    );

    ui.editor.develop.shutdown();
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn develop_view_click_drag_scroll_keys_and_buttons() {
    let workspace = std::env::temp_dir().join(format!("desktop-view-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.raf");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");

    let mut ui = Harness::new(&catalog, &source);
    let viewport = (
        ui.app.get_requested_texture_width() as u32,
        ui.app.get_requested_texture_height() as u32,
    );
    assert!(viewport.0 > 400 && viewport.1 > 400, "{viewport:?}");
    let host = Rc::new(ViewHost {
        app: ui.app.as_weak(),
        input: RefCell::new(ViewInput::new(1.0)),
        view: RefCell::new(Recorder {
            state: ViewState::new(IMAGE, viewport),
            anchor: None,
            motion: None,
        }),
    });
    install_input(&ui.app, Rc::clone(&host) as Rc<dyn InputHost>);
    publish_view(&ui.app, &host.state(), true);
    ui.snapshot("view-1-fit-draft");
    assert!(
        ui.app
            .global::<DevelopInput>()
            .get_zoom_label()
            .starts_with("Fit ")
    );
    assert_eq!(ui.app.global::<DevelopInput>().get_active_preset(), "fit");
    let fit_button = ui.active_zoom_button().expect("active Fit button");
    let fit_zoom = host.state().zoom();
    assert!(fit_zoom < 0.2, "{fit_zoom}");

    // A click zooms to 100 % with the clicked pixel kept under the pointer.
    let (click_x, click_y) = (220.0, 300.0);
    let before = host.state();
    ui.click(click_x, click_y);
    let anchor = host.take_anchor();
    let after = host.state();
    assert_eq!(after.zoom(), 1.0, "click = 100 %");
    // It glides for the theme's motion token, or jumps under Reduce
    // Motion (#71).
    let glide = crate::motion::zoom_ease(&ui.app);
    assert_eq!(host.take_motion(), Some(glide));
    assert!(
        close(
            before.screen_to_image(anchor),
            after.screen_to_image(anchor),
            1e-6
        ),
        "the clicked image pixel stays under the pointer"
    );
    assert_eq!(ui.app.global::<DevelopInput>().get_zoom_label(), "100%");
    assert_eq!(ui.app.global::<DevelopInput>().get_active_preset(), "full");
    assert!(ui.app.global::<DevelopInput>().get_zoomed());
    ui.snapshot("view-2-clicked-100");

    // A drag pans and never zooms; releasing it does not toggle.
    let centre = (f64::from(viewport.0) / 2.0, f64::from(viewport.1) / 2.0);
    let centre_before = host.state().screen_to_image(centre);
    ui.press(400.0, 400.0);
    for step in 1..=10 {
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(400.0 - 12.0 * step as f32, 400.0 - 8.0 * step as f32),
        });
    }
    ui.release(280.0, 320.0);
    ui.wait(1_000);
    let dragged = host.state();
    assert_eq!(dragged.zoom(), 1.0, "a drag never zooms");
    assert_eq!(host.take_motion(), None);
    assert!(
        close(
            dragged.screen_to_image(centre),
            (centre_before.0 + 120.0, centre_before.1 + 80.0),
            1e-6
        ),
        "the drag panned by the pointer travel: {:?} -> {:?}",
        centre_before,
        dragged.screen_to_image(centre)
    );

    // A small wobble during a click is still a click (toggle back to Fit).
    ui.press(300.0, 300.0);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(302.0, 301.0),
    });
    ui.wait(40);
    ui.release(302.0, 301.0);
    ui.wait(1_000);
    let _ = host.take_anchor();
    assert!(host.state().is_fit(), "click at 100 % returns to Fit");

    // A two-finger drag or the wheel pans and never zooms (#119): at Fit
    // it does nothing at all.
    let scroll_at = (260.0, 280.0);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(scroll_at.0, scroll_at.1),
    });
    let scroll = |delta_x: f32, delta_y: f32| {
        ui.dispatch(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(scroll_at.0, scroll_at.1),
            delta_x,
            delta_y,
        });
    };
    let _ = host.take_motion();
    scroll(0.0, 300.0);
    assert!(host.state().is_fit(), "the wheel no longer zooms");
    assert_eq!(host.take_motion(), None, "the wheel stays direct");
    ui.click(scroll_at.0, scroll_at.1);
    let _ = host.take_anchor();
    let before = host.state().screen_to_image(centre);
    scroll(30.0, -20.0);
    let scrolled = host.state();
    assert_eq!(scrolled.zoom(), 1.0, "scrolling never zooms");
    assert!(
        close(
            scrolled.screen_to_image(centre),
            (before.0 - 30.0, before.1 + 20.0),
            1e-6
        ),
        "the image moves with the fingers: {before:?} -> {:?}",
        scrolled.screen_to_image(centre)
    );
    // Shift turns a plain wheel sideways; Cmd-scroll pans too (no
    // modifier zoom).
    let before = scrolled.screen_to_image(centre);
    ui.dispatch(WindowEvent::KeyPressed {
        text: Key::Shift.into(),
    });
    scroll(0.0, 40.0);
    ui.dispatch(WindowEvent::KeyReleased {
        text: Key::Shift.into(),
    });
    ui.dispatch(WindowEvent::KeyPressed {
        text: Key::Control.into(),
    });
    scroll(0.0, 10.0);
    ui.dispatch(WindowEvent::KeyReleased {
        text: Key::Control.into(),
    });
    let scrolled = host.state();
    assert_eq!(scrolled.zoom(), 1.0);
    assert!(
        close(
            scrolled.screen_to_image(centre),
            (before.0 - 40.0, before.1 - 10.0),
            1e-6
        ),
        "Shift pans sideways: {before:?} -> {:?}",
        scrolled.screen_to_image(centre)
    );
    ui.click(scroll_at.0, scroll_at.1);
    assert!(host.state().is_fit());

    // The zoom bar buttons: 100 %, 1:2, then Fit.
    let (left, top, right, bottom) = fit_button;
    let (button_x, button_y) = ((left + right) as f32 / 2.0, (top + bottom) as f32 / 2.0);
    ui.click(button_x + 94.0, button_y);
    assert_eq!(host.state().zoom(), 1.0, "100% button");
    assert_eq!(host.take_motion(), Some(glide), "buttons glide");
    assert_eq!(ui.app.global::<DevelopInput>().get_active_preset(), "full");
    ui.snapshot("view-3-button-100");
    let active = ui.active_zoom_button().expect("active 100% button");
    assert!(active.0 > fit_button.0 + 80, "100% is highlighted");
    ui.click(button_x + 47.0, button_y);
    assert_eq!(host.state().zoom(), 0.5, "1:2 button");
    assert_eq!(ui.app.global::<DevelopInput>().get_zoom_label(), "50%");
    ui.click(button_x, button_y);
    assert!(host.state().is_fit(), "Fit button");

    // Z toggles at the pointer to the last zoom used (#196: the Fit button
    // left 1:2), F fits, Cmd/Ctrl-1, -2 and -0 pick 100 %, 1:2 and Fit,
    // even after a slider took keyboard focus. The bare digits are star
    // ratings.
    let (slider_x, slider_y) = ui.slider_row();
    ui.click(slider_x, slider_y);
    assert_eq!(ui.steps(), (0, 0), "a click on a slider records nothing");
    let _ = host.take_motion();
    ui.key('z');
    assert_eq!(host.state().zoom(), 0.5, "Z returns to the last zoom used");
    assert_eq!(host.take_motion(), Some(glide), "Z glides");
    ui.key('f');
    assert!(host.state().is_fit(), "F fits");
    ui.shortcut(&[Key::Control], '2');
    assert_eq!(host.state().zoom(), 0.5, "Cmd-2 = 1:2");
    assert_eq!(host.take_motion(), Some(glide), "Cmd-2 glides");
    ui.shortcut(&[Key::Control], '1');
    assert_eq!(host.state().zoom(), 1.0, "Cmd-1 = 100 %");
    ui.shortcut(&[Key::Control], '0');
    assert!(host.state().is_fit(), "Cmd-0 = Fit");
    ui.key('2');
    assert!(
        host.state().is_fit(),
        "a bare digit is a rating, not a zoom"
    );
    ui.key('Z');
    assert_eq!(host.state().zoom(), 1.0, "Caps-Lock Z still toggles");
    ui.key('z');
    assert!(host.state().is_fit(), "Z returns to Fit");
    assert_eq!(ui.exposure(), 0.0, "zoom keys never edit");

    // Cmd/Ctrl-Z still reaches undo through the zoom shortcuts.
    let (x, y) = ui.slider_row();
    ui.press(x, y);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(x + 40.0, y),
    });
    ui.release(x + 40.0, y);
    assert_eq!(ui.steps(), (1, 1));
    ui.wait(2_000);
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(ui.steps(), (0, 1), "undo shortcut");
    assert!(host.state().is_fit(), "Ctrl-Z does not toggle zoom");
    ui.snapshot("view-4-after-undo");

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The control channel (#30) names widgets by id from the accessibility
/// tree, at the rectangles the user sees, and its pointer gestures reach
/// them like real input.
#[test]
fn control_widgets_name_and_drag_the_exposure_slider() {
    use crate::control::widgets;

    let workspace =
        std::env::temp_dir().join(format!("desktop-widgets-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.raf");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    // The zoom bar shows once a view is ready.
    ui.app.global::<DevelopInput>().set_ready(true);
    ui.render();

    let list = widgets::list(&ui.app);
    let ids: Vec<&str> = list.iter().map(|widget| widget.id.as_str()).collect();
    for id in [
        "slider.light.exposure",
        "slider.color.saturation",
        "button:Fit",
        "button:1:2",
        "button:100%",
        "develop.viewport",
    ] {
        assert!(ids.contains(&id), "{id} missing from {ids:?}");
    }
    let unique: std::collections::HashSet<&str> = ids.iter().copied().collect();
    assert_eq!(unique.len(), ids.len(), "ids repeat: {ids:?}");

    let slider = widgets::find(&ui.app, "slider.light.exposure").expect("slider");
    assert_eq!(slider.role.as_deref(), Some("slider"));
    assert!(widgets::matches(&slider, Some("slider"), Some("exposure")));
    let json = slider.to_json();
    assert_eq!(json["value"], 0.0, "{json}");
    assert_eq!(json["minimum"], -5.0, "{json}");
    // The rectangle is where the pixels are: the track found by colour
    // lies inside it.
    let (_, track_y) = ui.slider_row();
    let rect = &json["rect"];
    let (top, height) = (
        rect["y"].as_f64().expect("y") as f32,
        rect["height"].as_f64().expect("height") as f32,
    );
    assert!(
        top <= track_y && track_y <= top + height,
        "track at {track_y}, rect {rect}"
    );

    let from = slider.point(0.5, 0.5);
    let to = LogicalPosition::new(from.x + 40.0, from.y);
    for (delay, event) in widgets::drag(from, to, PointerEventButton::Left) {
        ui.wait(delay.as_millis() as u64);
        ui.dispatch(event);
    }
    ui.render();
    assert!(ui.exposure() > 0.5, "exposure {}", ui.exposure());

    // A perspective slider (#121): live while dragging, one step on
    // release, through the registry like the tone sliders.
    let slider = scroll_panel_to(&mut ui, "slider.geometry.perspective_vertical");
    let (steps, _) = ui.steps();
    let from = slider.point(0.5, 0.5);
    let to = LogicalPosition::new(from.x - 40.0, from.y);
    for (delay, event) in widgets::drag(from, to, PointerEventButton::Left) {
        ui.wait(delay.as_millis() as u64);
        ui.dispatch(event);
    }
    ui.render();
    let geometry = ui.editor.edits.borrow().geometry();
    assert!(
        geometry.perspective_vertical < -10.0,
        "vertical {}",
        geometry.perspective_vertical
    );
    assert_eq!(geometry.perspective_vertical.fract(), 0.0, "whole steps");
    assert_eq!(ui.steps().0, steps + 1, "drag = one step");
    assert_eq!(ui.app.get_undo_label(), "Undo Vertical");
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Every interactive element has an accessible role and label (#104), on
/// every screen: the Library's empty state, grid and filter bar, Develop
/// with the filmstrip, the crop tool, compare, and the export and settings
/// dialogs. The stable widget ids the control channel documents are there,
/// and clicking a filter chip by id reaches it.
/// A photo that cannot be decoded says why in its banner (#109), and the
/// next photo starts without the old reason.
#[test]
fn an_unavailable_photo_says_why_in_the_banner() {
    use crate::control::widgets;
    let workspace =
        std::env::temp_dir().join(format!("desktop-banner-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let mut ui = Harness::new(&workspace.join("catalog.sqlite3"), &source);
    let banner = |ui: &Harness| -> Vec<String> {
        widgets::list(&ui.app)
            .into_iter()
            .filter_map(|widget| widget.label)
            .filter(|label| label.starts_with("Unavailable"))
            .collect()
    };
    assert!(banner(&ui).is_empty(), "{:?}", banner(&ui));

    let fatal = RefCell::new(None);
    set_unavailable_because(
        &ui.app.as_weak(),
        &fatal,
        "RAW decode failed: Malformed: offset is behind EOF".to_owned(),
        "file truncated",
    );
    ui.render();
    assert_eq!(banner(&ui), ["Unavailable: file truncated"]);
    assert_eq!(
        ui.app.get_status_label().as_str(),
        "RAW decode failed: Malformed: offset is behind EOF",
        "the full error stays in the status for ui.inspect"
    );

    // Without a reason the banner stays as it was.
    set_unavailable(&ui.app.as_weak(), &fatal, "no GPU".to_owned());
    ui.render();
    assert_eq!(banner(&ui), ["Unavailable"]);

    set_unavailable_because(&ui.app.as_weak(), &fatal, "x".to_owned(), "file corrupt");
    ui.editor
        .open_photo(&source, develop::Surroundings::default());
    assert_eq!(ui.app.get_unavailable_reason().as_str(), "");
    ui.render();
    assert!(banner(&ui).is_empty(), "{:?}", banner(&ui));
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn every_interactive_element_has_a_role_and_a_label() {
    use crate::control::widgets;
    use serde_json::Value;
    use slint::Model;

    fn check(ui: &mut Harness, screen: &str, expected: &[&str]) -> Vec<widgets::Widget> {
        ui.render();
        let problems = widgets::unlabelled(&ui.app);
        assert!(problems.is_empty(), "{screen}: {problems:#?}");
        let list = widgets::list(&ui.app);
        let ids: Vec<&str> = list.iter().map(|widget| widget.id.as_str()).collect();
        for id in expected {
            assert!(ids.contains(id), "{screen}: {id} missing from {ids:?}");
        }
        list
    }
    fn json_of(list: &[widgets::Widget], id: &str) -> Value {
        list.iter()
            .find(|widget| widget.id == id)
            .unwrap_or_else(|| panic!("no {id}"))
            .to_json()
    }
    fn click(ui: &mut Harness, id: &str) {
        let widget = widgets::find(&ui.app, id).expect("widget");
        for (delay, event) in widgets::click(widget.point(0.5, 0.5), PointerEventButton::Left) {
            ui.wait(delay.as_millis() as u64);
            ui.dispatch(event);
        }
        ui.render();
    }

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-labels-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    let _export = install_library(&ui.app, &library, &ui.editor);
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();

    // The empty state: Import Photos….
    let list = check(&mut ui, "empty state", &["library.import"]);
    assert_eq!(json_of(&list, "library.import")["role"], "button");

    // The grid and the filter bar, with photo 0 picked, 3 stars and red.
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    ui.press_key(Key::Home);
    ui.key('p');
    ui.key('3');
    ui.key('6');
    let list = check(
        &mut ui,
        "library",
        &[
            "grid",
            "grid.0",
            "grid.2",
            "filter.pick",
            "filter.unflagged",
            "filter.reject",
            "filter.rating.1",
            "filter.rating.3",
            "filter.rating.5",
            "filter.label.red",
            "filter.label.yellow",
            "filter.label.green",
            "filter.label.blue",
            "filter.unreviewed",
        ],
    );
    let tile = json_of(&list, "grid.0");
    assert_eq!(tile["role"], "listitem", "{tile}");
    assert_eq!(tile["description"], "Picked, 3 stars, Red label", "{tile}");
    let pick = json_of(&list, "filter.pick");
    assert_eq!(
        (&pick["role"], &pick["label"]),
        (&"button".into(), &"Picked".into())
    );
    assert_eq!(pick["checked"], false, "{pick}");
    assert_eq!(json_of(&list, "filter.rating.3")["label"], "3 stars");
    assert_eq!(json_of(&list, "filter.label.red")["label"], "Red label");
    // The chips work where the tree says they are.
    click(&mut ui, "filter.label.red");
    assert!(state.get_filter().red);
    click(&mut ui, "filter.rating.3");
    assert_eq!(state.get_filter().min_rating, 3);
    let list = check(&mut ui, "filtered library", &["filter.clear"]);
    assert_eq!(json_of(&list, "filter.rating.3")["checked"], true);
    assert_eq!(json_of(&list, "filter.label.red")["checked"], true);
    click(&mut ui, "filter.clear");
    assert!(!state.get_filter().active);

    // Develop, with the filmstrip, the zoom bar and the diagnostics panel.
    ui.press_key(Key::Home);
    ui.key('d');
    ui.app.set_controls_enabled(true);
    ui.app.set_loading(false);
    ui.app.set_diagnostics_available(true);
    ui.app.set_diagnostics_visible(true);
    ui.app.global::<DevelopInput>().set_ready(true);
    ui.app.invoke_focus_current();
    let list = check(
        &mut ui,
        "develop",
        &[
            "develop.viewport",
            "button:Fit",
            "button:1:2",
            "button:100%",
            "slider.light.exposure",
            "reset.light.exposure",
            "develop.white_balance.mode",
            "develop.white_balance.pick",
            "develop.section.histogram",
            "develop.histogram.highlights",
            "develop.histogram.shadows",
            "diagnostics.toggle",
            "filmstrip",
            "filmstrip.0",
            "filmstrip.2",
        ],
    );
    // The histogram's clipping triangles (#144) toggle a side.
    let triangle = json_of(&list, "develop.histogram.highlights");
    assert_eq!(triangle["role"], "button", "{triangle}");
    assert_eq!(triangle["label"], "Highlight clipping", "{triangle}");
    assert_eq!(triangle["checked"], false, "{triangle}");
    let strip_tile = json_of(&list, "filmstrip.0");
    assert_eq!(strip_tile["role"], "listitem", "{strip_tile}");
    assert_eq!(strip_tile["label"], tile["label"], "{strip_tile}");
    assert_eq!(strip_tile["description"], "Picked, 3 stars, Red label");
    assert_eq!(
        json_of(&list, "develop.white_balance.mode")["label"],
        "White Balance"
    );
    assert_eq!(json_of(&list, "develop.viewport")["label"], "Photo");
    // Black & White (#130), below the fold: its mix sliders show while
    // the photo is black and white.
    scroll_panel_to(&mut ui, "develop.black_white.enabled");
    assert!(widgets::find(&ui.app, "slider.black_white.red").is_err());
    click(&mut ui, "develop.black_white.enabled");
    scroll_panel_to(&mut ui, "slider.black_white.magenta");
    let mix: Vec<_> = develop_settings::controls_in(develop_settings::Section::BlackWhite)
        .map(|spec| (spec.label, format!("slider.{}", spec.id.as_str())))
        .collect();
    assert_eq!(mix.len(), 8);
    let mut expected = vec![
        "develop.black_white.enabled",
        "develop.black_white.filter",
        "reset.black_white.red",
    ];
    expected.extend(mix.iter().map(|(_, id)| id.as_str()));
    let list = check(&mut ui, "develop, black & white", &expected);
    let toggle = json_of(&list, "develop.black_white.enabled");
    assert_eq!(
        (&toggle["role"], &toggle["label"], &toggle["checked"]),
        (&"switch".into(), &"Black & White".into(), &true.into()),
        "{toggle}"
    );
    assert_eq!(
        json_of(&list, "develop.black_white.filter")["label"],
        "Black & White Filter"
    );
    for (label, id) in &mix {
        let slider = json_of(&list, id);
        assert_eq!(
            (&slider["role"], &slider["label"]),
            (&"slider".into(), &(*label).into()),
            "{slider}"
        );
        assert_eq!(
            (&slider["minimum"], &slider["maximum"]),
            (&(-100.0).into(), &100.0.into()),
            "{slider}"
        );
    }
    scroll_panel_to(&mut ui, "develop.black_white.enabled");
    click(&mut ui, "develop.black_white.enabled");
    // The LUT section (#81), collapsed until expanded; with a LUT, its
    // input menu and strength slider.
    let cube = workspace.join("Look.cube");
    std::fs::write(
        &cube,
        image_domain::Lut3d::from_fn(2, |rgb| rgb)
            .expect("identity")
            .to_cube(),
    )
    .expect("cube");
    let lut_commands = Rc::clone(&ui.editor.commands);
    lut_commands
        .execute("develop.section", &serde_json::json!({ "section": "lut" }))
        .expect("expand");
    lut_commands
        .execute(
            "develop.lut.import",
            &serde_json::json!({ "path": cube.to_str().expect("utf-8") }),
        )
        .expect("import");
    scroll_panel_to(&mut ui, "slider.lut.strength");
    let list = check(
        &mut ui,
        "develop, LUT",
        &[
            "develop.section.lut",
            "develop.lut.choice",
            "develop.lut.import",
            "develop.lut.input",
            "slider.lut.strength",
            "reset.lut.strength",
        ],
    );
    for (id, role, label) in [
        ("develop.lut.choice", "combobox", "LUT"),
        ("develop.lut.import", "button", "Import LUT"),
        ("develop.lut.input", "combobox", "LUT Input"),
        ("slider.lut.strength", "slider", "Strength"),
    ] {
        let widget = json_of(&list, id);
        assert_eq!(
            (&widget["role"], &widget["label"]),
            (&role.into(), &label.into()),
            "{widget}"
        );
    }
    lut_commands
        .execute("develop.lut.set", &serde_json::json!({ "id": "none" }))
        .expect("none");
    lut_commands
        .execute(
            "develop.section",
            &serde_json::json!({ "section": "lut", "expanded": false }),
        )
        .expect("collapse");
    // Sharpening (#127), below the fold.
    scroll_panel_to(&mut ui, "slider.detail.sharpen_masking");
    let list = check(
        &mut ui,
        "develop, sharpening",
        &[
            "slider.detail.sharpen_amount",
            "reset.detail.sharpen_amount",
            "slider.detail.sharpen_radius",
            "reset.detail.sharpen_radius",
            "slider.detail.sharpen_detail",
            "reset.detail.sharpen_detail",
            "slider.detail.sharpen_masking",
            "reset.detail.sharpen_masking",
        ],
    );
    for (id, label, maximum, preview) in [
        ("slider.detail.sharpen_amount", "Amount", 150.0, "detail"),
        ("slider.detail.sharpen_radius", "Radius", 3.0, "detail"),
        ("slider.detail.sharpen_detail", "Detail", 100.0, "detail"),
        (
            "slider.detail.sharpen_masking",
            "Masking",
            100.0,
            "edge mask",
        ),
    ] {
        let slider = json_of(&list, id);
        assert_eq!(
            (&slider["role"], &slider["label"], &slider["maximum"]),
            (&"slider".into(), &label.into(), &maximum.into()),
            "{slider}"
        );
        let description = slider["description"].as_str().unwrap_or_default();
        assert!(
            description.starts_with("Option-drag (⌥, Alt) to preview")
                && description.ends_with(preview),
            "{slider}"
        );
    }
    // Texture and Clarity (#128): Detail ▸ Presence, below Sharpening.
    scroll_panel_to(&mut ui, "slider.detail.clarity");
    let list = check(
        &mut ui,
        "develop, presence",
        &[
            "develop.section.presence",
            "slider.detail.texture",
            "reset.detail.texture",
            "slider.detail.clarity",
            "reset.detail.clarity",
        ],
    );
    let heading = json_of(&list, "develop.section.presence");
    assert_eq!(
        (&heading["role"], &heading["label"]),
        (&"button".into(), &"PRESENCE".into()),
        "{heading}"
    );
    for (id, label) in [
        ("slider.detail.texture", "Texture"),
        ("slider.detail.clarity", "Clarity"),
    ] {
        let slider = json_of(&list, id);
        assert_eq!(
            (&slider["role"], &slider["label"]),
            (&"slider".into(), &label.into()),
            "{slider}"
        );
        assert_eq!(
            (&slider["minimum"], &slider["maximum"], &slider["value"]),
            (&(-100.0).into(), &100.0.into(), &0.0.into()),
            "{slider}"
        );
        assert_eq!(
            slider["description"], "Option-drag (⌥, Alt) to preview the detail",
            "{slider}"
        );
        let reset = json_of(&list, &id.replace("slider.", "reset."));
        assert_eq!(
            (&reset["role"], &reset["label"]),
            (&"button".into(), &format!("Reset {label}").into()),
            "{reset}"
        );
    }
    // Transform, Lens, Effects and Calibration start collapsed, so the
    // panel still fits a 13" screen with the Effects heading (#189) and
    // Lens's groups (#204), and so do the vignetting disclosures and the
    // Colour Mixer (#249) and Colour Grading (#267); `develop.section`
    // opens them.
    for id in [
        "transform",
        "lens",
        "effects",
        "color_grading",
        "calibration",
    ] {
        assert_eq!(
            json_of(&list, &format!("develop.section.{id}"))["expanded"],
            false,
            "{id}"
        );
    }
    for id in [
        "transform",
        "lens",
        "lens_vignetting",
        "effects",
        "effects_detail",
    ] {
        ui.app.global::<Commands>().invoke_run(
            "develop.section".into(),
            format!("{{\"section\":\"{id}\",\"expanded\":true}}").into(),
        );
    }
    // Perspective and distortion (#121), below the fold.
    scroll_panel_to(&mut ui, "slider.geometry.distortion");
    let list = check(
        &mut ui,
        "develop, scrolled",
        &[
            "slider.geometry.perspective_vertical",
            "reset.geometry.perspective_vertical",
            "slider.geometry.perspective_horizontal",
            "slider.geometry.distortion",
            "reset.geometry.distortion",
        ],
    );
    for (id, label) in [
        ("slider.geometry.perspective_vertical", "Vertical"),
        ("slider.geometry.perspective_horizontal", "Horizontal"),
        ("slider.geometry.distortion", "Distortion"),
    ] {
        let slider = json_of(&list, id);
        assert_eq!(
            (&slider["role"], &slider["label"]),
            (&"slider".into(), &label.into()),
            "{slider}"
        );
        assert_eq!(
            (&slider["minimum"], &slider["maximum"]),
            (&(-100.0).into(), &100.0.into()),
            "{slider}"
        );
    }
    // Lens ▸ Vignetting Correction and Effects ▸ Post-Crop Vignette (#189,
    // #204): each under its group's sub-heading, which says what it does;
    // compact rows named for themselves, with full accessible labels; each
    // previews its falloff or mask only on an Option-drag (#197), and both
    // amounts reach ±200.
    // Two screens: sections B's headings (#264) leave them taller than the
    // check's window.
    scroll_panel_to(&mut ui, "slider.lens.vignetting");
    let mut list = check(
        &mut ui,
        "develop, vignetting correction",
        &[
            "develop.section.lens_vignetting",
            "slider.lens.vignetting",
            "slider.lens.vignetting_y",
        ],
    );
    scroll_panel_to(&mut ui, "slider.effects.vignette_highlights");
    list.extend(check(
        &mut ui,
        "develop, post-crop vignette",
        &[
            "develop.section.effects",
            "develop.group.effects.vignette",
            "develop.section.effects_detail",
            "slider.effects.vignette",
            "slider.effects.vignette_highlights",
        ],
    ));
    for (id, label, expanded) in [
        (
            "develop.section.lens_vignetting",
            "Vignetting Correction",
            true,
        ),
        ("develop.section.effects", "EFFECTS", true),
        ("develop.section.effects_detail", "Detail", true),
    ] {
        let toggle = json_of(&list, id);
        assert_eq!(
            (&toggle["role"], &toggle["label"], &toggle["expanded"]),
            (&"button".into(), &label.into(), &expanded.into()),
            "{toggle}"
        );
    }
    let group = json_of(&list, "develop.group.effects.vignette");
    assert_eq!(
        (&group["role"], &group["label"]),
        (&"text".into(), &"Post-Crop Vignette".into()),
        "{group}"
    );
    assert!(
        group["description"]
            .as_str()
            .is_some_and(|text| text.contains("cropped")),
        "{group}"
    );
    assert!(
        json_of(&list, "develop.section.lens_vignetting")["description"]
            .as_str()
            .is_some_and(|text| text.contains("uncropped")),
        "the correction says it covers the whole frame"
    );
    for id in ["slider.lens.vignetting", "slider.effects.vignette"] {
        let slider = json_of(&list, id);
        assert_eq!(
            (&slider["minimum"], &slider["maximum"]),
            (&(-200.0).into(), &200.0.into()),
            "{slider}"
        );
    }
    for (id, label, description) in [
        (
            "slider.lens.vignetting",
            "Vignetting Correction",
            "Option-drag (⌥, Alt) to preview the falloff",
        ),
        (
            "slider.lens.vignetting_midpoint",
            "Vignetting Correction Midpoint",
            "Option-drag (⌥, Alt) to preview the falloff",
        ),
        (
            "slider.lens.vignetting_hardness",
            "Vignetting Correction Hardness",
            "Option-drag (⌥, Alt) to preview the falloff",
        ),
        (
            "slider.lens.vignetting_roundness",
            "Vignetting Correction Roundness",
            "Option-drag (⌥, Alt) to preview the falloff",
        ),
        (
            "slider.lens.vignetting_x",
            "Vignetting Correction Centre X",
            "Option-drag (⌥, Alt) to preview the falloff",
        ),
        (
            "slider.lens.vignetting_y",
            "Vignetting Correction Centre Y",
            "Option-drag (⌥, Alt) to preview the falloff",
        ),
        (
            "slider.effects.vignette",
            "Post-Crop Vignette",
            "Option-drag (⌥, Alt) to preview the vignette's mask",
        ),
        (
            "slider.effects.vignette_midpoint",
            "Post-Crop Vignette Midpoint",
            "Option-drag (⌥, Alt) to preview the vignette's mask",
        ),
        (
            "slider.effects.vignette_roundness",
            "Post-Crop Vignette Roundness",
            "Option-drag (⌥, Alt) to preview the vignette's mask",
        ),
        (
            "slider.effects.vignette_feather",
            "Post-Crop Vignette Feather",
            "Option-drag (⌥, Alt) to preview the vignette's mask",
        ),
        (
            "slider.effects.vignette_highlights",
            "Post-Crop Vignette Highlights",
            "",
        ),
    ] {
        let slider = json_of(&list, id);
        assert_eq!(
            (&slider["role"], &slider["label"]),
            (&"slider".into(), &label.into()),
            "{slider}"
        );
        assert_eq!(
            slider["description"].as_str().unwrap_or(""),
            description,
            "{slider}"
        );
        let reset = json_of(&list, &id.replace("slider.", "reset."));
        assert_eq!(reset["label"], format!("Reset {label}"), "{reset}");
    }
    ui.app.set_diagnostics_visible(false);
    ui.app.set_diagnostics_available(false);

    // The crop tool, with a saved ratio. Nothing is decoded headless, so
    // the photo's size is given.
    ui.editor.develop.set_test_photo(develop::TestPhoto {
        stored: IMAGE,
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: None,
        lens: None,
        dynamic_range: None,
        chromatic: false,
    });
    let crop = app.global::<CropState>();
    ui.key('r');
    assert!(crop.get_active());
    assert!(crop.invoke_save_custom("12:5".into()));
    // The side panel is Crop & Straighten (#177): Crop, Transform and
    // Lens, the footer pinned; the tone sections are gone.
    let list = check(
        &mut ui,
        "crop",
        &[
            "crop.reset",
            "crop.reset_geometry",
            "crop.aspect",
            "crop.orientation",
            "crop.lock",
            "slider.crop.straighten",
            "reset.crop.straighten",
            "crop.ruler",
            "crop.guided",
            "crop.rotate.left",
            "crop.rotate.right",
            "crop.flip",
            "crop.overlay",
            "crop.section.transform",
            "slider.geometry.perspective_vertical",
            "slider.geometry.perspective_horizontal",
            "crop.transform.guided",
            "crop.section.lens",
            "develop.lens.profile",
            "slider.geometry.distortion",
            "crop.cancel",
            "crop.done",
        ],
    );
    for gone in [
        "slider.light.exposure",
        "develop.section.histogram",
        "develop.section.light",
        "develop.undo",
        "develop.process",
        "crop.aspect.original",
        "crop.ratio",
        // Lens ▸ Vignetting Correction stays in Develop (#189, #204).
        "develop.section.lens_vignetting",
        "slider.lens.vignetting",
        "slider.lens.vignetting_midpoint",
        "slider.effects.vignette",
    ] {
        assert!(
            list.iter().all(|widget| widget.id != gone),
            "crop: {gone} shows"
        );
    }
    let straighten = json_of(&list, "slider.crop.straighten");
    assert_eq!(
        (&straighten["role"], &straighten["label"]),
        (&"slider".into(), &"Angle".into())
    );
    let aspect = json_of(&list, "crop.aspect");
    assert_eq!(
        (&aspect["role"], &aspect["label"], &aspect["value"]),
        (&"combobox".into(), &"Aspect".into(), &"12:5".into()),
        "{aspect}"
    );
    let lock = json_of(&list, "crop.lock");
    assert_eq!(
        (&lock["role"], &lock["checked"]),
        (&"button".into(), &true.into()),
        "{lock}"
    );
    assert_eq!(json_of(&list, "crop.overlay")["value"], "Thirds");
    assert_eq!(json_of(&list, "crop.done")["label"], "Done");
    // The aspect list opens over the panel, its choices labelled; a
    // click picks one and closes it.
    click(&mut ui, "crop.aspect");
    let list = check(
        &mut ui,
        "crop, aspect list",
        &[
            "crop.aspect.original",
            "crop.aspect.as_shot",
            "crop.aspect.1:1",
            "crop.aspect.free",
            "crop.aspect.12:5",
            "crop.aspect.12:5.remove",
            "crop.aspect.custom",
        ],
    );
    let saved = json_of(&list, "crop.aspect.12:5");
    assert_eq!(
        (&saved["role"], &saved["checked"]),
        (&"listitem".into(), &true.into()),
        "{saved}"
    );
    assert_eq!(json_of(&list, "crop.aspect.original")["checked"], false);
    assert_eq!(
        json_of(&list, "crop.aspect.12:5.remove")["label"],
        "Remove 12:5"
    );
    click(&mut ui, "crop.aspect.1:1");
    assert_eq!(crop.get_preset(), "1:1");
    assert!(widgets::find(&ui.app, "crop.aspect.1:1").is_err(), "closed");
    // Custom… opens the typed ratio field.
    click(&mut ui, "crop.aspect");
    click(&mut ui, "crop.aspect.custom");
    assert!(crop.get_custom_open());
    let list = check(&mut ui, "crop, custom", &["crop.ratio", "crop.save"]);
    assert_eq!(json_of(&list, "crop.ratio")["role"], "textinput");
    // The lock and the overlay, by their buttons and list.
    click(&mut ui, "crop.lock");
    assert!(!crop.get_locked());
    assert_eq!(crop.get_preset(), "Free");
    click(&mut ui, "crop.lock");
    assert!(crop.get_locked());
    assert_eq!(crop.get_preset(), "1:1", "the crop's own ratio locks");
    click(&mut ui, "crop.overlay");
    check(
        &mut ui,
        "crop, overlays",
        &["crop.overlay.grid", "crop.overlay.none"],
    );
    click(&mut ui, "crop.overlay.grid");
    assert_eq!(crop.get_overlay(), "grid");
    ui.press_key(Key::Escape);
    assert!(!crop.get_active());

    // The spot tool (#131): its modes are checkable, its sliders labelled.
    let spot = app.global::<SpotState>();
    ui.key('q');
    assert!(spot.get_active());
    let list = check(
        &mut ui,
        "spot",
        &[
            "spot.canvas",
            "spot.mode.heal",
            "spot.mode.clone",
            "slider.spot.size",
            "slider.spot.feather",
            "slider.spot.opacity",
            "spot.visualise",
            "slider.spot.threshold",
            "spot.delete",
            "spot.reset",
            "spot.cancel",
            "spot.done",
        ],
    );
    for (id, checked) in [
        ("spot.mode.heal", true),
        ("spot.mode.clone", false),
        ("spot.visualise", false),
    ] {
        let toggle = json_of(&list, id);
        assert_eq!(toggle["checked"], checked, "{toggle}");
    }
    assert_eq!(json_of(&list, "slider.spot.size")["label"], "Size");
    ui.press_key(Key::Escape);
    assert!(!spot.get_active());

    // Compare (a Library view, #106): both panes and the header's compare
    // buttons are labelled too.
    ui.key('c');
    assert!(app.global::<CompareState>().get_active());
    check(
        &mut ui,
        "compare",
        &[
            "mode.library",
            "mode.develop",
            "compare.select",
            "compare.candidate",
            "compare.swap",
            "compare.link",
            "compare.pick",
            "compare.develop",
            "compare.done",
        ],
    );
    // D opens the active side in Develop again.
    ui.key('d');
    assert!(!app.global::<CompareState>().get_active());
    assert!(!app.global::<LibraryState>().get_active());

    // The export dialog, and the strip of a running export.
    let export = app.global::<ExportState>();
    ui.shortcut(&[Key::Control, Key::Shift], 'E');
    assert!(export.get_dialog_open());
    check(
        &mut ui,
        "export dialog",
        &[
            "export.choose_folder",
            "export.size",
            "export.long_edge",
            "export.quality",
            "export.template",
            "export.policy",
            "export.close",
            "export.start",
        ],
    );
    ui.press_key(Key::Escape);
    assert!(!export.get_dialog_open());
    export.set_status_visible(true);
    export.set_running(true);
    check(
        &mut ui,
        "export status",
        &["export.cancel", "progressindicator:Export Progress"],
    );
    export.set_running(false);
    check(&mut ui, "export finished", &["export.dismiss"]);
    export.set_status_visible(false);

    // Copy Settings.
    let sync = app.global::<SettingsSync>();
    ui.shortcut(&[Key::Control, Key::Shift], 'c');
    assert!(sync.get_dialog_open());
    let group = format!(
        "settings.group.{}",
        sync.get_groups().row_data(0).expect("a group").id
    );
    let list = check(
        &mut ui,
        "copy settings",
        &[
            &group,
            "settings.all",
            "settings.none",
            "settings.cancel",
            "settings.confirm",
        ],
    );
    assert_eq!(json_of(&list, &group)["role"], "checkbox");
    ui.press_key(Key::Escape);
    assert!(!sync.get_dialog_open());

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn crop_tool_keys_drag_presets_commit_and_cancel() {
    let workspace = std::env::temp_dir().join(format!("desktop-crop-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.raf");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");

    let mut ui = Harness::new(&catalog, &source);
    let viewport = (
        ui.app.get_requested_texture_width() as u32,
        ui.app.get_requested_texture_height() as u32,
    );
    // The viewport's origin in the window, from where a zoom click lands.
    let host = Rc::new(ViewHost {
        app: ui.app.as_weak(),
        input: RefCell::new(ViewInput::new(1.0)),
        view: RefCell::new(Recorder {
            state: ViewState::new(IMAGE, viewport),
            anchor: None,
            motion: None,
        }),
    });
    install_input(&ui.app, Rc::clone(&host) as Rc<dyn InputHost>);
    ui.click(220.0, 300.0);
    let anchor = host.take_anchor();
    let origin = (220.0 - anchor.0 as f32, 300.0 - anchor.1 as f32);

    // A GFX 50R frame shot at the camera's 1:1 aspect.
    ui.editor.develop.set_test_photo(develop::TestPhoto {
        stored: IMAGE,
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: Some(develop_pyramid::LevelRect::new(1032, 0, 7224, 6192)),
        lens: None,
        dynamic_range: None,
        chromatic: false,
    });
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let rect = |crop: &CropState<'_>| (crop.get_x0(), crop.get_y0(), crop.get_x1(), crop.get_y1());
    let committed_geometry = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .geometry
    };
    let live_geometry = |ui: &Harness| ui.editor.edits.borrow().geometry();

    // R opens the tool on the in-camera crop; Esc without changes records
    // nothing.
    ui.key('r');
    assert!(crop.get_active());
    let (x0, y0, x1, y1) = rect(&crop);
    assert!(((x1 - x0) - (y1 - y0)).abs() < 1.0, "{:?}", rect(&crop));
    assert_eq!(crop.get_preset(), "1:1");
    assert!(!crop.get_changed());
    ui.snapshot("crop-1-open-in-camera");
    ui.press_key(Key::Escape);
    assert!(!crop.get_active());
    assert!(
        !ui.app.global::<LibraryState>().get_active(),
        "Esc stays in Develop"
    );
    assert_eq!(ui.steps(), (0, 0));

    // Dragging the top-left handle in, then Enter: one "Crop" step that
    // keeps the 1:1 ratio.
    ui.key('r');
    // The toolbar shrinks the viewport; the app republishes the overlay
    // after the resized frame, which a headless check never presents.
    ui.editor.publish_crop();
    let (x0, y0, _, _) = rect(&crop);
    let corner = (origin.0 + x0, origin.1 + y0);
    ui.press(corner.0, corner.1);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(corner.0 + 60.0, corner.1 + 60.0),
    });
    ui.release(corner.0 + 60.0, corner.1 + 60.0);
    ui.wait(1_000);
    assert!(crop.get_changed());
    let (x0, y0, x1, y1) = rect(&crop);
    assert!(((x1 - x0) - (y1 - y0)).abs() < 1.0);
    ui.snapshot("crop-2-dragged");
    ui.press_key(Key::Return);
    assert!(!crop.get_active());
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(ui.editor.edits.borrow().undo_label(), Some("Crop"));
    let cropped = committed_geometry(&ui).crop.expect("a user crop");
    assert!(cropped.width < 0.75 && cropped.height < 1.0, "{cropped:?}");

    // Presets and X; the straighten slider previews; Esc drops it all.
    ui.key('R');
    crop.invoke_set_preset("3:2".into());
    assert_eq!(crop.get_preset(), "3:2");
    assert!(!crop.get_portrait());
    ui.key('x');
    assert!(crop.get_portrait());
    let (x0, y0, x1, y1) = rect(&crop);
    assert!(y1 - y0 > x1 - x0);
    crop.invoke_straighten_changed(5.0);
    crop.invoke_straighten_released();
    assert_eq!(live_geometry(&ui).straighten_degrees, 5.0);
    assert_eq!(crop.get_straighten(), 5.0);
    ui.snapshot("crop-3-portrait-straightened");
    ui.press_key(Key::Escape);
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(live_geometry(&ui), committed_geometry(&ui));

    // Reset in the tool is an explicit full frame, level.
    ui.key('r');
    crop.invoke_reset();
    assert_eq!(crop.get_preset(), "Original");
    ui.key('r');
    assert_eq!(ui.steps(), (2, 2));
    assert_eq!(
        committed_geometry(&ui).crop,
        Some(image_domain::CropRect::FULL)
    );

    // Quarter turns and flip outside the tool are one step each.
    crop.invoke_rotate(true);
    assert_eq!(ui.steps(), (3, 3));
    assert_eq!(ui.editor.edits.borrow().undo_label(), Some("Rotate Right"));
    crop.invoke_flip();
    assert_eq!(
        ui.editor.edits.borrow().undo_label(),
        Some("Flip Horizontal")
    );
    assert_eq!(ui.steps(), (4, 4));

    // While the tool is open it takes every key (G does not leave
    // Develop); undo closes it first.
    ui.key('r');
    ui.key('g');
    assert!(crop.get_active());
    assert!(!ui.app.global::<LibraryState>().get_active());
    ui.app.invoke_undo();
    assert!(!crop.get_active());
    assert_eq!(ui.steps(), (3, 4));

    // Typed ratios (#93) apply like presets; saved ones are kept next to
    // the catalog and recognised when the tool opens on such a crop.
    let saved = |crop: &CropState<'_>| {
        crop.get_aspect_items()
            .iter()
            .filter(|item| item.removable)
            .map(|item| item.label.to_string())
            .collect::<Vec<_>>()
    };
    let presets_file = crate::crop::CropPresets::path_for(&catalog);
    ui.key('r');
    assert!(
        crop.get_aspect_items()
            .iter()
            .any(|item| item.label == "65:24" && !item.removable)
    );
    assert!(!crop.invoke_apply_custom("wide".into()));
    assert!(crop.invoke_apply_custom("2.39:1".into()));
    assert_eq!(crop.get_preset(), "2.39:1");
    let (x0, y0, x1, y1) = rect(&crop);
    let shown = (x1 - x0).max(y1 - y0) / (x1 - x0).min(y1 - y0);
    assert!((shown - 2.39).abs() < 0.02, "{shown}");
    assert!(crop.invoke_save_custom("2.39:1".into()));
    assert!(
        crop.invoke_save_custom("65:24".into()),
        "a built-in applies"
    );
    assert_eq!(crop.get_preset(), "65:24");
    assert_eq!(saved(&crop), ["2.39:1"], "but is not saved");
    assert_eq!(
        std::fs::read_to_string(&presets_file).expect("presets"),
        "2.39:1\n"
    );
    assert!(crop.invoke_apply_custom("239:100".into()));
    assert_eq!(crop.get_preset(), "2.39:1", "the saved label");
    ui.snapshot("crop-4-saved-ratio");
    ui.press_key(Key::Return);
    assert_eq!(ui.steps(), (4, 4));
    ui.key('r');
    assert_eq!(crop.get_preset(), "2.39:1", "recognised on opening");
    crop.invoke_remove_preset("2.39:1".into());
    assert!(saved(&crop).is_empty());
    assert_eq!(std::fs::read_to_string(&presets_file).expect("presets"), "");

    // The same through the command registry (#32).
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: serde_json::Value| commands.execute(id, &params);
    run(
        "crop.set_aspect",
        serde_json::json!({ "width": 65, "height": 24 }),
    )
    .expect("a built-in ratio");
    assert_eq!(crop.get_preset(), "65:24");
    assert!(saved(&crop).is_empty(), "a built-in is never saved");
    run(
        "crop.set_aspect",
        serde_json::json!({ "width": 1.85, "height": 1, "save": true }),
    )
    .expect("set and save");
    assert_eq!(
        (crop.get_preset().to_string(), saved(&crop)),
        ("1.85:1".to_owned(), vec!["1.85:1".to_owned()])
    );
    assert!(
        run(
            "crop.set_aspect",
            serde_json::json!({ "width": 20, "height": 1 })
        )
        .is_err(),
        "too long to crop"
    );
    // A saved ratio is one of crop.preset's choices (#109) while saved.
    let preset_choices = || {
        let listed = commands.describe();
        let preset = listed
            .as_array()
            .and_then(|list| list.iter().find(|command| command["id"] == "crop.preset"))
            .expect("crop.preset")
            .clone();
        preset["params"][0]["values"].clone()
    };
    assert!(
        preset_choices()
            .as_array()
            .is_some_and(|values| values.last() == Some(&"1.85:1".into()))
    );
    run("crop.preset", serde_json::json!({ "preset": "3:2" })).expect("built in");
    assert_eq!(crop.get_preset(), "3:2");
    run("crop.preset", serde_json::json!({ "preset": "1.85:1" })).expect("saved");
    assert_eq!(crop.get_preset(), "1.85:1");
    run(
        "crop.remove_aspect",
        serde_json::json!({ "ratio": "1.85:1" }),
    )
    .expect("remove");
    assert!(saved(&crop).is_empty());
    assert!(matches!(
        run("crop.preset", serde_json::json!({ "preset": "1.85:1" })),
        Err(commands::CommandError::InvalidParams { .. })
    ));
    assert!(
        !preset_choices()
            .as_array()
            .is_some_and(|values| values.contains(&"1.85:1".into()))
    );
    assert!(matches!(
        run(
            "crop.remove_aspect",
            serde_json::json!({ "ratio": "1.85:1" })
        ),
        Err(commands::CommandError::Failed { .. })
    ));
    ui.press_key(Key::Escape);
    assert_eq!(ui.steps(), (4, 4));
    assert_eq!(
        run(
            "crop.set_aspect",
            serde_json::json!({ "width": 3, "height": 2 })
        ),
        Err(commands::CommandError::Disabled("crop.set_aspect".into())),
        "only while cropping"
    );
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn spot_tool_adds_moves_resizes_removes_and_cancels() {
    use crate::control::widgets;

    let workspace = std::env::temp_dir().join(format!("desktop-spot-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.raf");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");

    let mut ui = Harness::new(&catalog, &source);
    ui.editor.develop.set_test_photo(develop::TestPhoto {
        stored: IMAGE,
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: None,
        lens: None,
        dynamic_range: None,
        chromatic: false,
    });
    let app = ui.app.clone_strong();
    let spot = app.global::<SpotState>();
    let spots = |ui: &Harness| ui.editor.edits.borrow().spots().to_vec();
    let label = |ui: &Harness| ui.editor.edits.borrow().undo_label().map(str::to_owned);

    // Q opens the tool; Esc without changes records nothing.
    ui.key('q');
    assert!(spot.get_active());
    assert_eq!(spot.get_mode(), "heal");
    ui.press_key(Key::Escape);
    assert!(!spot.get_active());
    assert!(
        !ui.app.global::<LibraryState>().get_active(),
        "Esc stays in Develop"
    );
    assert_eq!(ui.steps(), (0, 0));

    // A click on the photo adds a healed spot at the brush size, with a
    // source beside it: one step.
    ui.key('q');
    ui.render();
    let canvas = widgets::find(&ui.app, "spot.canvas").expect("canvas");
    let centre = canvas.point(0.5, 0.5);
    ui.click(centre.x, centre.y);
    assert_eq!(spots(&ui).len(), 1, "{:?}", spots(&ui));
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(label(&ui).as_deref(), Some("Add Spot"));
    let added = spots(&ui)[0];
    assert_eq!(added.mode, image_domain::SpotMode::Heal);
    assert!(
        (added.x - 0.5).abs() < 0.02 && (added.y - 0.5).abs() < 0.02,
        "{added:?}"
    );
    assert_ne!((added.x, added.y), (added.source_x, added.source_y));
    assert_eq!(spot.get_count(), 1);
    assert!(spot.get_selected());
    ui.snapshot("spot-1-added");

    // Dragging the spot moves it (its source stays): one step.
    ui.press(centre.x, centre.y);
    for step in 1..=4 {
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(centre.x + 15.0 * step as f32, centre.y),
        });
    }
    ui.release(centre.x + 60.0, centre.y);
    ui.wait(1_000);
    let moved = spots(&ui)[0];
    assert!(moved.x > added.x, "{moved:?}");
    assert_eq!(
        (moved.source_x, moved.source_y),
        (added.source_x, added.source_y)
    );
    assert_eq!(ui.steps(), (2, 2));
    assert_eq!(label(&ui).as_deref(), Some("Move Spot"));

    // C clones, + grows the selected spot; each is a step.
    ui.key('c');
    assert_eq!(spots(&ui)[0].mode, image_domain::SpotMode::Clone);
    assert_eq!(spot.get_mode(), "clone");
    assert_eq!(label(&ui).as_deref(), Some("Spot Mode"));
    ui.key('+');
    assert!(spots(&ui)[0].radius > moved.radius);
    assert_eq!(label(&ui).as_deref(), Some("Resize Spot"));
    assert_eq!(ui.steps(), (4, 4));

    // The feather slider previews and commits on release.
    spot.invoke_feather_changed(80.0);
    assert_eq!(ui.steps(), (4, 4), "a slider drag previews");
    spot.invoke_slider_released();
    assert_eq!(label(&ui).as_deref(), Some("Spot Feather"));
    assert!((spots(&ui)[0].feather - 0.8).abs() < 1e-6);
    assert_eq!(ui.steps(), (5, 5));

    // Delete removes it; undo brings it back and keeps the tool open.
    ui.press_key(Key::Delete);
    assert!(spots(&ui).is_empty());
    assert_eq!(label(&ui).as_deref(), Some("Remove Spot"));
    ui.app.invoke_undo();
    assert!(spot.get_active(), "undo keeps the tool open");
    assert_eq!(spots(&ui).len(), 1);

    // While the tool is open it takes every key (G does not leave
    // Develop); Esc undoes everything since it opened.
    ui.key('g');
    assert!(spot.get_active());
    assert!(!ui.app.global::<LibraryState>().get_active());
    ui.press_key(Key::Escape);
    assert!(!spot.get_active());
    assert!(spots(&ui).is_empty());
    assert_eq!(ui.steps().0, 0);

    // Return keeps them: open, add, Done.
    ui.key('q');
    ui.click(centre.x, centre.y);
    ui.press_key(Key::Return);
    assert!(!spot.get_active());
    assert_eq!(spots(&ui).len(), 1);
    assert_eq!(
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .spots
            .len(),
        1
    );

    // Opening the crop tool finishes the spot tool, and vice versa.
    ui.key('q');
    ui.key('r');
    assert!(!spot.get_active());
    assert!(app.global::<CropState>().get_active());
    ui.key('q');
    assert!(spot.get_active());
    assert!(!app.global::<CropState>().get_active());
    ui.press_key(Key::Escape);
    assert_eq!(spots(&ui).len(), 1, "both swaps kept the spot");

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The Masks tool (#198): M swaps the Develop panel for the masks' list,
/// a drag on the photo draws a linear mask (L) or a radial one (E), the
/// pin moves it, the sliders preview and commit with named steps, I and H
/// invert and hide, O keeps the tint and Option shows it while held, and
/// Esc undoes everything since the tool opened.
#[test]
fn mask_tool_draws_moves_edits_and_cancels() {
    use crate::control::widgets;
    use develop_settings::MaskShape;
    let (mut ui, workspace, origin) = crop_view_harness("mask-tool-check");
    let app = ui.app.clone_strong();
    let state = app.global::<MaskState>();
    let masks = |ui: &Harness| ui.editor.edits.borrow().masks().to_vec();
    let label = |ui: &Harness| ui.editor.edits.borrow().undo_label().map(str::to_owned);
    let tool = |ui: &Harness| ui.editor.inspect_mask_tool().expect("the mask tool");
    let drag = |ui: &mut Harness, from: (f32, f32), to: (f32, f32)| {
        ui.press(from.0, from.1);
        for step in 1..=4 {
            let t = step as f32 / 4.0;
            ui.dispatch(WindowEvent::PointerMoved {
                position: LogicalPosition::new(
                    from.0 + (to.0 - from.0) * t,
                    from.1 + (to.1 - from.1) * t,
                ),
            });
        }
        ui.release(to.0, to.1);
        ui.wait(1_000);
        ui.render();
    };

    // M opens the tool; Esc without changes records nothing.
    ui.render();
    ui.key('m');
    ui.render();
    assert!(state.get_active());
    assert!(widgets::find(&ui.app, "mask.done").is_ok());
    assert!(widgets::find(&ui.app, "slider.light.exposure").is_err());
    assert_eq!(tool(&ui)["selected"], serde_json::Value::Null);
    ui.press_key(Key::Escape);
    assert!(!state.get_active());
    assert!(
        !ui.app.global::<LibraryState>().get_active(),
        "Esc stays in Develop"
    );
    assert_eq!(ui.steps(), (0, 0));

    // L arms a linear mask; a drag down the photo draws it: one step,
    // selected, with its sliders.
    ui.key('m');
    ui.render();
    let canvas = widgets::find(&ui.app, "mask.canvas").expect("canvas");
    let (left, top, width, height) = canvas.rect();
    let at = |fx: f32, fy: f32| (left + width * fx, top + height * fy);
    ui.key('l');
    assert_eq!(state.get_armed(), "linear");
    assert_eq!(tool(&ui)["mode"], "linear");
    drag(&mut ui, at(0.5, 0.2), at(0.5, 0.5));
    assert_eq!(masks(&ui).len(), 1, "{:?}", masks(&ui));
    assert_eq!(label(&ui).as_deref(), Some("Add Linear Mask"));
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(state.get_armed(), "", "arming lasts for one mask");
    assert_eq!(state.get_selected(), 0);
    assert_eq!(masks(&ui)[0].name, "Linear 1");
    assert!(widgets::find(&ui.app, "slider.mask.exposure").is_ok());
    let inspected = tool(&ui);
    assert_eq!(inspected["selected"], 0);
    assert_eq!(inspected["on_screen"].as_array().map(Vec::len), Some(1));
    ui.snapshot("mask-1-linear");

    // E and a drag draw a radial mask beside it, which is selected.
    ui.key('e');
    assert_eq!(state.get_armed(), "radial");
    drag(&mut ui, at(0.25, 0.6), at(0.4, 0.8));
    assert_eq!(masks(&ui).len(), 2);
    assert_eq!(label(&ui).as_deref(), Some("Add Radial Mask"));
    assert_eq!(masks(&ui)[1].name, "Radial 1");
    assert_eq!(state.get_selected(), 1);
    assert!(widgets::find(&ui.app, "slider.mask.feather").is_ok());
    let before = masks(&ui)[1].shape;

    // Dragging its pin moves it: one step.
    let pin = tool(&ui)["on_screen"][1]["pin"].clone();
    let pin = (
        origin.0 + pin[0].as_f64().expect("pin x") as f32,
        origin.1 + pin[1].as_f64().expect("pin y") as f32,
    );
    drag(&mut ui, pin, (pin.0 + 40.0, pin.1));
    assert_eq!(label(&ui).as_deref(), Some("Move Mask"));
    let MaskShape::Radial { centre: was, .. } = before else {
        panic!("{before:?}")
    };
    let MaskShape::Radial { centre: now, .. } = masks(&ui)[1].shape else {
        panic!("{:?}", masks(&ui)[1].shape)
    };
    assert!(now.x > was.x, "{was:?} -> {now:?}");
    assert_eq!(ui.steps(), (3, 3));

    // The Exposure slider previews while dragged and commits on release.
    state.invoke_control_changed("mask.exposure".into(), 1.0);
    assert_eq!(ui.steps(), (3, 3), "a slider drag previews");
    assert!((masks(&ui)[1].edits.exposure - 1.0).abs() < 1e-6);
    state.invoke_control_released("mask.exposure".into());
    assert_eq!(label(&ui).as_deref(), Some("Mask Exposure"));
    assert_eq!(ui.steps(), (4, 4));
    // So does the radial mask's Feather.
    state.invoke_control_changed("mask.feather".into(), 20.0);
    state.invoke_control_released("mask.feather".into());
    assert_eq!(label(&ui).as_deref(), Some("Mask Feather"));
    ui.render();
    ui.snapshot("mask-2-radial-exposure");

    // I inverts, H hides; each is a step.
    ui.key('i');
    assert!(masks(&ui)[1].invert);
    assert_eq!(label(&ui).as_deref(), Some("Invert Mask"));
    ui.key('h');
    assert!(!masks(&ui)[1].visible);
    assert_eq!(label(&ui).as_deref(), Some("Hide Mask"));
    ui.key('h');
    assert!(masks(&ui)[1].visible);
    assert_eq!(ui.steps(), (8, 8));

    // Option held shows the tint; O keeps it on.
    assert_eq!(tool(&ui)["overlay"]["shown"], false);
    ui.dispatch(WindowEvent::KeyPressed {
        text: Key::Alt.into(),
    });
    assert_eq!(tool(&ui)["overlay"]["held"], true);
    assert_eq!(tool(&ui)["overlay"]["shown"], true);
    assert!(state.get_tinted());
    ui.dispatch(WindowEvent::KeyReleased {
        text: Key::Alt.into(),
    });
    assert_eq!(tool(&ui)["overlay"]["shown"], false);
    ui.key('o');
    assert_eq!(tool(&ui)["overlay"]["kept"], true);
    assert_eq!(tool(&ui)["overlay"]["shown"], true);
    ui.render();
    ui.snapshot("mask-3-overlay");
    ui.key('o');
    assert_eq!(tool(&ui)["overlay"]["shown"], false);

    // A click on a pin selects that mask; Delete removes it.
    let pin = tool(&ui)["on_screen"][0]["pin"].clone();
    ui.click(
        origin.0 + pin[0].as_f64().expect("pin x") as f32,
        origin.1 + pin[1].as_f64().expect("pin y") as f32,
    );
    assert_eq!(state.get_selected(), 0);
    ui.press_key(Key::Delete);
    assert_eq!(masks(&ui).len(), 1);
    assert_eq!(masks(&ui)[0].name, "Radial 1");

    // K arms the brush, which stays armed: the first drag adds a brush
    // mask with its stroke, the next paints on it, X erases, - shrinks.
    ui.key('k');
    assert_eq!(state.get_armed(), "brush");
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(at(0.3, 0.3).0, at(0.3, 0.3).1),
    });
    assert_ne!(state.get_brush_outline(), "", "the outline follows");
    let strokes = |ui: &Harness| match masks(ui)[1].shape {
        MaskShape::Brush { strokes } => strokes.strokes(),
        shape => panic!("{shape:?}"),
    };
    drag(&mut ui, at(0.2, 0.3), at(0.6, 0.35));
    assert_eq!(masks(&ui).len(), 2);
    assert_eq!(masks(&ui)[1].name, "Brush 1");
    assert_eq!(label(&ui).as_deref(), Some("Add Brush Mask"));
    assert_eq!(state.get_selected(), 1);
    assert_eq!(state.get_armed(), "brush", "the brush stays armed");
    assert_eq!(strokes(&ui).len(), 1);
    assert!(strokes(&ui)[0].points.len() >= 2);
    assert_eq!(tool(&ui)["painting"], false);
    drag(&mut ui, at(0.3, 0.5), at(0.5, 0.55));
    assert_eq!(masks(&ui).len(), 2);
    assert_eq!(label(&ui).as_deref(), Some("Brush Stroke"));
    ui.key('x');
    assert!(state.get_erase());
    assert_eq!(tool(&ui)["brush"]["erase"], true);
    let radius = tool(&ui)["brush"]["radius"].as_f64().expect("radius");
    ui.key('-');
    let smaller = tool(&ui)["brush"]["radius"].as_f64().expect("radius");
    assert!(
        (smaller / radius - 0.8).abs() < 1e-4,
        "{radius} -> {smaller}"
    );
    drag(&mut ui, at(0.4, 0.3), at(0.4, 0.4));
    assert_eq!(label(&ui).as_deref(), Some("Erase Stroke"));
    assert_eq!(strokes(&ui).len(), 3);
    assert!(strokes(&ui)[2].erase && !strokes(&ui)[1].erase);
    assert_eq!(ui.steps(), (12, 12));
    ui.render();
    ui.snapshot("mask-4-brush");
    ui.key('x');
    ui.key('k');
    assert_eq!(state.get_armed(), "");
    assert!(!state.get_erase());

    // While the tool is open it takes every key (G does not leave
    // Develop); Esc undoes everything since it opened.
    ui.key('g');
    assert!(state.get_active());
    assert!(!ui.app.global::<LibraryState>().get_active());
    ui.press_key(Key::Escape);
    assert!(!state.get_active());
    assert!(masks(&ui).is_empty());
    assert_eq!(ui.steps().0, 0);

    // Done keeps them: M, E, a click (a quarter-size circle), Return.
    ui.key('m');
    ui.key('e');
    ui.click(at(0.5, 0.5).0, at(0.5, 0.5).1);
    assert_eq!(label(&ui).as_deref(), Some("Add Radial Mask"));
    ui.press_key(Key::Return);
    assert!(!state.get_active());
    assert_eq!(
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .masks
            .len(),
        1
    );
    // The tool swaps with Crop and Spot Removal, keeping the mask.
    ui.key('m');
    ui.key('r');
    assert!(!state.get_active());
    assert!(app.global::<CropState>().get_active());
    ui.key('m');
    assert!(state.get_active());
    assert!(!app.global::<CropState>().get_active());
    ui.key('q');
    assert!(!state.get_active());
    assert!(app.global::<SpotState>().get_active());
    ui.press_key(Key::Escape);
    assert_eq!(masks(&ui).len(), 1, "each swap kept the mask");

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The Masks panel replaces the Develop panel and, with a radial mask
/// selected (its sliders and Shape rows), fits a 13" screen above its
/// pinned footer.
#[test]
fn mask_panel_replaces_the_develop_panel_and_fits_a_13_inch_screen() {
    use crate::control::widgets;
    let (mut ui, workspace, _library) = lens_crop_harness("mask-panel-check");
    layout::install(&ui.app, &ui.editor.commands, None, || {});
    let commands = Rc::clone(&ui.editor.commands);
    let shown = |ui: &Harness, id: &str| widgets::find(&ui.app, id).is_ok();
    let rect = |ui: &Harness, id: &str| widgets::find(&ui.app, id).expect(id).rect();
    ui.render();
    let viewport = rect(&ui, "develop.viewport");
    assert!(shown(&ui, "develop.masks"), "the title bar's Masks button");

    // Sixteen masks is the most: the list scrolls.
    for index in 0..16 {
        let shape = if index % 2 == 0 { "linear" } else { "radial" };
        commands
            .execute("develop.mask.add", &serde_json::json!({ "kind": shape }))
            .expect("add");
    }
    let click = |ui: &mut Harness, id: &str| {
        let at = widgets::find(&ui.app, id).expect(id).point(0.5, 0.5);
        ui.click(at.x, at.y);
        ui.render();
    };
    click(&mut ui, "develop.masks");
    assert!(ui.app.global::<MaskState>().get_active());
    commands
        .execute("develop.mask.select", &serde_json::json!({ "index": 15 }))
        .expect("select");
    ui.render();
    const PANEL: [&str; 25] = [
        "mask.list",
        "mask.add.linear",
        "mask.add.radial",
        "mask.add.brush",
        "mask.overlay",
        "mask.erase",
        "mask.heading",
        "mask.invert",
        "mask.reset_edits",
        "mask.delete",
        "slider.mask.amount",
        "slider.mask.exposure",
        "slider.mask.contrast",
        "slider.mask.highlights",
        "slider.mask.shadows",
        "slider.mask.temperature",
        "slider.mask.tint",
        "slider.mask.saturation",
        "slider.mask.texture",
        "slider.mask.clarity",
        "mask.section.components",
        "mask.component.add",
        "slider.mask.feather",
        "mask.cancel",
        "mask.done",
    ];
    for id in PANEL {
        assert!(shown(&ui, id), "{id} shows while masking");
    }
    for id in [
        "slider.light.exposure",
        "develop.section.light",
        "develop.section.histogram",
        "develop.white_balance.mode",
    ] {
        assert!(!shown(&ui, id), "{id} is hidden while masking");
    }
    assert!(shown(&ui, "develop.undo"), "each mask change is a step");
    assert_eq!(
        rect(&ui, "develop.viewport"),
        viewport,
        "nothing under the photo"
    );
    ui.snapshot("mask-panel-1-open");

    // On a 13" MacBook every control shows above the pinned footer, which
    // ends inside the window, with Larger Text (#264) too.
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    for larger in [true, false] {
        appearance::apply_text_size(&ui.app, larger);
        let (_, footer_top, ..) = rect(&ui, "mask.cancel");
        for id in PANEL[..PANEL.len() - 2]
            .iter()
            .chain(&["slider.mask.roundness"])
        {
            let (_, top, _, height) = rect(&ui, id);
            assert!(
                top + height <= footer_top,
                "{id} ends at {} below the footer at {footer_top} (larger: {larger})",
                top + height
            );
        }
        let (_, top, _, height) = rect(&ui, "mask.done");
        assert!(top + height <= 891.0, "Done ends at {}", top + height);
    }

    // The brush armed over the selected radial adds its own rows: the
    // tallest the panel gets, and it still fits.
    commands
        .execute("develop.mask.draw", &serde_json::json!({ "kind": "brush" }))
        .expect("the brush");
    assert_eq!(ui.app.global::<MaskState>().get_armed(), "brush");
    let brush = [
        "mask.section.brush",
        "slider.brush.size",
        "slider.brush.feather",
        "slider.brush.flow",
    ];
    let (_, footer_top, ..) = rect(&ui, "mask.cancel");
    for id in PANEL[..PANEL.len() - 2]
        .iter()
        .chain(&["slider.mask.roundness"])
        .chain(&brush)
    {
        let (_, top, _, height) = rect(&ui, id);
        assert!(
            top + height <= footer_top,
            "{id} ends at {} below the footer at {footer_top} with the brush",
            top + height
        );
    }
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
    ui.render();
    ui.snapshot("mask-panel-2-brush");
    ui.key('k');
    assert!(!shown(&ui, "mask.section.brush"), "only while armed");

    // A seventeenth is refused, by key and by command.
    ui.key('l');
    assert_eq!(ui.app.global::<MaskState>().get_armed(), "");
    assert!(
        commands
            .execute(
                "develop.mask.draw",
                &serde_json::json!({ "kind": "radial" })
            )
            .is_err()
    );

    // Done: the Develop panel is back.
    click(&mut ui, "mask.done");
    assert!(!ui.app.global::<MaskState>().get_active());
    assert!(shown(&ui, "slider.light.exposure"));
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Every Masks panel slider follows the pointer through a drag of many
/// small moves, as a Develop slider does (#226): the value moves by the
/// distance dragged over the track's travel times its span, and the drag
/// is one undo step. Rebuilding the rows on every change used to recreate
/// the slider under the pointer, so only the first move counted.
#[test]
fn mask_sliders_follow_the_pointer_through_a_drag_like_develop_sliders() {
    use crate::control::widgets;
    let (mut ui, workspace, _library) = lens_crop_harness("mask-slider-drag-check");
    layout::install(&ui.app, &ui.editor.commands, None, || {});
    let commands = Rc::clone(&ui.editor.commands);
    ui.render();
    let handle = ui.app.global::<Metrics>().get_slider_knob_hover();
    // Drags `id` by 30 % of its track in 5 px moves and returns the value
    // it should reach, the value it reached and its span.
    let drag = |ui: &mut Harness, id: &str| {
        let slider = widgets::find(&ui.app, id).expect(id);
        let json = slider.to_json();
        let number = |json: &serde_json::Value, key: &str| {
            json[key]
                .as_f64()
                .unwrap_or_else(|| panic!("{id}: {key} in {json}")) as f32
        };
        let (value, minimum, maximum) = (
            number(&json, "value"),
            number(&json, "minimum"),
            number(&json, "maximum"),
        );
        let (_, _, width, _) = slider.rect();
        let travel = width - handle;
        // Away from the nearer end, so the drag never clamps.
        let pixels = (0.3 * travel).round();
        let pixels = if value - minimum > maximum - value {
            -pixels
        } else {
            pixels
        };
        let expected = value + pixels / travel * (maximum - minimum);
        let from = slider.point(0.5, 0.5);
        let to = LogicalPosition::new(from.x + pixels, from.y);
        for (delay, event) in widgets::drag(from, to, PointerEventButton::Left) {
            ui.wait(delay.as_millis() as u64);
            ui.dispatch(event);
            ui.render();
        }
        let reached = number(&widgets::find(&ui.app, id).expect(id).to_json(), "value");
        (expected, reached, maximum - minimum)
    };
    let check = |id: &str, (expected, reached, span): (f32, f32, f32)| {
        assert!(
            (reached - expected).abs() <= 0.01 * span,
            "{id} reached {reached}, the pointer {expected}"
        );
    };

    // The Develop slider this is measured against.
    let (steps, _) = ui.steps();
    check(
        "slider.light.exposure",
        drag(&mut ui, "slider.light.exposure"),
    );
    assert_eq!(ui.steps().0, steps + 1);

    commands
        .execute("develop.mask.add", &serde_json::json!({ "kind": "radial" }))
        .expect("add");
    let at = widgets::find(&ui.app, "develop.masks")
        .expect("the Masks button")
        .point(0.5, 0.5);
    ui.click(at.x, at.y);
    ui.render();
    assert!(ui.app.global::<MaskState>().get_active());
    commands
        .execute("develop.mask.select", &serde_json::json!({ "index": 0 }))
        .expect("select");
    ui.render();
    for id in [
        "slider.mask.amount",
        "slider.mask.exposure",
        "slider.mask.contrast",
        "slider.mask.highlights",
        "slider.mask.shadows",
        "slider.mask.temperature",
        "slider.mask.tint",
        "slider.mask.saturation",
        "slider.mask.texture",
        "slider.mask.clarity",
        "slider.mask.feather",
        "slider.mask.roundness",
    ] {
        let (steps, _) = ui.steps();
        check(id, drag(&mut ui, id));
        assert_eq!(ui.steps().0, steps + 1, "{id}: one step per drag");
    }
    // The dragged slider keeps the keyboard focus: arrow keys nudge it a
    // step each, one undo step per press, as in the Develop panel.
    let value = |ui: &Harness| {
        widgets::find(&ui.app, "slider.mask.exposure")
            .expect("exposure")
            .to_json()["value"]
            .as_f64()
            .expect("value")
    };
    let (steps, _) = ui.steps();
    commands
        .execute("develop.mask.set", &serde_json::json!({ "exposure": 0.0 }))
        .expect("set");
    ui.render();
    let (expected, reached, span) = drag(&mut ui, "slider.mask.exposure");
    check("slider.mask.exposure", (expected, reached, span));
    let before = value(&ui);
    for _ in 0..3 {
        ui.dispatch(WindowEvent::KeyPressed {
            text: Key::RightArrow.into(),
        });
        ui.dispatch(WindowEvent::KeyReleased {
            text: Key::RightArrow.into(),
        });
        ui.render();
    }
    assert!(
        (value(&ui) - before - 0.3).abs() < 1e-3,
        "three nudges from {before} reached {}",
        value(&ui)
    );
    assert_eq!(ui.steps().0, steps + 5, "the set, the drag, three nudges");

    // A range component's sliders, with the Components list in the panel;
    // the list's rows stay the same model through the drags.
    for (component, kind, ids) in [
        (1, "luminance", &["slider.mask.low", "slider.mask.high"][..]),
        (
            2,
            "colour",
            &[
                "slider.mask.hue",
                "slider.mask.colour_saturation",
                "slider.mask.range",
            ][..],
        ),
    ] {
        commands
            .execute(
                "develop.mask.component.add",
                &serde_json::json!({ "kind": kind }),
            )
            .expect(kind);
        commands
            .execute(
                "develop.mask.select",
                &serde_json::json!({ "index": 0, "component": component }),
            )
            .expect("select the range");
        ui.render();
        let state = ui.app.global::<MaskState>();
        assert_eq!(state.get_component(), component);
        let components = state.get_components();
        let shape = state.get_shape();
        for id in ids {
            let (steps, _) = ui.steps();
            check(id, drag(&mut ui, id));
            assert_eq!(ui.steps().0, steps + 1, "{id}: one step per drag");
        }
        let state = ui.app.global::<MaskState>();
        assert!(
            components == state.get_components() && shape == state.get_shape(),
            "{kind}: the rows update in place"
        );
    }

    // The brush's own settings (not edits, so no undo step).
    commands
        .execute("develop.mask.draw", &serde_json::json!({ "kind": "brush" }))
        .expect("the brush");
    ui.render();
    for id in [
        "slider.brush.size",
        "slider.brush.feather",
        "slider.brush.flow",
    ] {
        check(id, drag(&mut ui, id));
    }
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn crop_ruler_levels_or_plumbs_a_drawn_line_and_esc_leaves_it() {
    let workspace =
        std::env::temp_dir().join(format!("desktop-ruler-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.raf");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");

    let mut ui = Harness::new(&catalog, &source);
    let viewport = (
        ui.app.get_requested_texture_width() as u32,
        ui.app.get_requested_texture_height() as u32,
    );
    // The viewport's origin in the window, from where a zoom click lands.
    let host = Rc::new(ViewHost {
        app: ui.app.as_weak(),
        input: RefCell::new(ViewInput::new(1.0)),
        view: RefCell::new(Recorder {
            state: ViewState::new(IMAGE, viewport),
            anchor: None,
            motion: None,
        }),
    });
    install_input(&ui.app, Rc::clone(&host) as Rc<dyn InputHost>);
    ui.click(220.0, 300.0);
    let anchor = host.take_anchor();
    let origin = (220.0 - anchor.0 as f32, 300.0 - anchor.1 as f32);
    ui.editor.develop.set_test_photo(develop::TestPhoto {
        stored: IMAGE,
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: None,
        lens: None,
        dynamic_range: None,
        chromatic: false,
    });
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let ruler = app.global::<RulerState>();
    let committed_straighten = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .geometry
            .straighten_degrees
    };
    // A drag over the middle of the viewport by (dx, dy).
    let draw = |ui: &mut Harness, dx: f32, dy: f32, snapshot: Option<&str>| {
        let from = (origin.0 + 150.0, origin.1 + 200.0);
        ui.press(from.0, from.1);
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(from.0 + dx / 2.0, from.1 + dy / 2.0),
        });
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(from.0 + dx, from.1 + dy),
        });
        if let Some(stage) = snapshot {
            ui.snapshot(stage);
        }
        ui.release(from.0 + dx, from.1 + dy);
        ui.wait(1_000);
    };
    let tilt = |degrees: f32| degrees.to_radians().tan();

    // L turns the ruler on in the crop tool only.
    ui.key('l');
    assert!(!ruler.get_active(), "only in the crop tool");
    ui.key('r');
    ui.editor.publish_crop();
    ui.key('l');
    assert!(ruler.get_active());
    ui.snapshot("ruler-1-on");

    // A line 4° down to the right: the photo turns 4° anticlockwise, and
    // the ruler goes off; the crop tool stays open.
    draw(&mut ui, 200.0, 200.0 * tilt(4.0), Some("ruler-2-drawing"));
    assert!(!ruler.get_active());
    assert!(!ruler.get_drawing());
    assert!(crop.get_active());
    assert!(
        (crop.get_straighten() + 4.0).abs() < 0.05,
        "{}",
        crop.get_straighten()
    );
    ui.snapshot("ruler-3-levelled");

    // A click draws no line and keeps the ruler; Esc leaves the ruler
    // only, then Enter commits one "Crop" step that undo takes back.
    ui.key('l');
    draw(&mut ui, 1.0, 1.0, None);
    assert!(ruler.get_active(), "a click is not a line");
    ui.press_key(Key::Escape);
    assert!(!ruler.get_active());
    assert!(crop.get_active(), "Esc leaves the ruler, not the tool");
    assert!((crop.get_straighten() + 4.0).abs() < 0.05);
    // Esc during a drag drops the line.
    ui.key('l');
    let from = (origin.0 + 150.0, origin.1 + 200.0);
    ui.press(from.0, from.1);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(from.0 + 120.0, from.1 + 30.0),
    });
    assert!(ruler.get_drawing());
    ui.press_key(Key::Escape);
    ui.release(from.0 + 120.0, from.1 + 30.0);
    assert!(!ruler.get_active() && crop.get_active());
    assert!((crop.get_straighten() + 4.0).abs() < 0.05);
    ui.press_key(Key::Return);
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(ui.editor.edits.borrow().undo_label(), Some("Crop"));
    assert!((committed_straighten(&ui) + 4.0).abs() < 0.05);
    ui.app.invoke_undo();
    assert_eq!(committed_straighten(&ui), 0.0);

    // After a quarter turn and a flip, a line leaning 3° right at the top
    // turns the photo plumb, through the command and its button.
    crop.invoke_rotate(true);
    crop.invoke_flip();
    ui.key('r');
    ui.editor.publish_crop();
    let commands = Rc::clone(&ui.editor.commands);
    commands
        .execute("crop.ruler", &serde_json::Value::Null)
        .expect("ruler on");
    assert!(ruler.get_active());
    draw(&mut ui, 150.0 * tilt(3.0), -150.0, None);
    assert!(
        (crop.get_straighten() + 3.0).abs() < 0.05,
        "{}",
        crop.get_straighten()
    );
    assert_eq!(
        commands.execute("crop.ruler_cancel", &serde_json::Value::Null),
        Err(commands::CommandError::Disabled("crop.ruler_cancel".into())),
        "only while the ruler is on"
    );
    ui.press_key(Key::Escape);
    assert!(!crop.get_active());
    assert_eq!(
        commands.execute("crop.ruler", &serde_json::Value::Null),
        Err(commands::CommandError::Disabled("crop.ruler".into())),
        "only while cropping"
    );
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn crop_guides_solve_perspective_live_and_commit_one_step() {
    let workspace =
        std::env::temp_dir().join(format!("desktop-guides-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.raf");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");

    let mut ui = Harness::new(&catalog, &source);
    let viewport = (
        ui.app.get_requested_texture_width() as u32,
        ui.app.get_requested_texture_height() as u32,
    );
    let host = Rc::new(ViewHost {
        app: ui.app.as_weak(),
        input: RefCell::new(ViewInput::new(1.0)),
        view: RefCell::new(Recorder {
            state: ViewState::new(IMAGE, viewport),
            anchor: None,
            motion: None,
        }),
    });
    install_input(&ui.app, Rc::clone(&host) as Rc<dyn InputHost>);
    ui.click(220.0, 300.0);
    let anchor = host.take_anchor();
    let origin = (220.0 - anchor.0 as f32, 300.0 - anchor.1 as f32);
    ui.editor.develop.set_test_photo(develop::TestPhoto {
        stored: IMAGE,
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: None,
        lens: None,
        dynamic_range: None,
        chromatic: false,
    });
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let guides = app.global::<GuidesState>();
    // Where the window shows the photo's point at fractions (u, v) of the
    // uncorrected frame, under the correction the tool has now.
    let at = |ui: &Harness, (u, v): (f64, f64)| {
        let editor = &ui.editor;
        let tool_point = editor.crop.borrow().as_ref().map(|session| {
            let tool = session.tool();
            let (w, h) = tool.oriented_size();
            tool.oriented_to_tool((u * f64::from(w), v * f64::from(h)))
                .expect("on the photo")
        });
        let view = editor.develop.view_state().expect("a view");
        let (x, y) = view.image_to_screen(tool_point.expect("cropping"));
        (origin.0 + x as f32, origin.1 + y as f32)
    };
    let drag = |ui: &mut Harness, from: (f32, f32), to: (f32, f32), snapshot: Option<&str>| {
        ui.press(from.0, from.1);
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0),
        });
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(to.0, to.1),
        });
        if let Some(stage) = snapshot {
            ui.snapshot(stage);
        }
        ui.release(to.0, to.1);
        ui.wait(1_000);
    };
    let live = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .live()
            .adjustments
            .geometry
    };
    let committed = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .geometry
    };

    // G turns guided mode on in the crop tool only (in Develop it is the
    // grid).
    ui.key('g');
    assert!(!guides.get_active(), "only in the crop tool");
    ui.key('r');
    ui.editor.publish_crop();
    ui.key('g');
    assert!(guides.get_active());
    assert!(guides.get_status().contains("Guided"));
    ui.snapshot("guides-1-on");

    // Two edges leaning in towards the top, like a tall building shot
    // from below: one guide straightens, two set Vertical.
    let (a0, a1) = ((0.25, 0.9), (0.31, 0.1));
    let (b0, b1) = ((0.75, 0.9), (0.69, 0.1));
    let (from, to) = (at(&ui, a0), at(&ui, a1));
    drag(&mut ui, from, to, Some("guides-2-drawing"));
    assert_eq!(guides.get_verticals(), 1);
    assert_eq!(live(&ui).perspective_vertical, 0.0);
    assert!(live(&ui).straighten_degrees.abs() > 1.0);
    let (from, to) = (at(&ui, b0), at(&ui, b1));
    drag(&mut ui, from, to, None);
    assert_eq!(guides.get_verticals(), 2);
    let solved = live(&ui);
    assert!(solved.perspective_vertical < -10.0, "{solved:?}");
    assert!(solved.straighten_degrees.abs() < 0.05, "{solved:?}");
    assert!(guides.get_status().starts_with("Vertical -"));
    assert!(!guides.get_warning());
    assert!(crop.get_changed());
    assert_eq!(ui.steps(), (0, 0), "a preview until Done");
    ui.snapshot("guides-3-solved");

    // Dragging the first guide's top end further in re-solves while it
    // moves.
    let top = at(&ui, a1);
    let further = at(&ui, (0.34, 0.1));
    ui.press(top.0, top.1);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(further.0, further.1),
    });
    let stronger = live(&ui).perspective_vertical;
    assert!(stronger < solved.perspective_vertical - 1.0, "{stronger}");
    ui.release(further.0, further.1);
    ui.wait(1_000);
    assert_eq!(guides.get_verticals(), 2);

    // Backspace deletes it (the one last moved): one guide straightens.
    assert!(guides.get_can_delete());
    ui.press_key(Key::Backspace);
    assert_eq!(guides.get_verticals(), 1);
    assert_eq!(live(&ui).perspective_vertical, 0.0);
    // Drawn again; Esc leaves guided mode and keeps the correction and,
    // for the session, the guides.
    let (from, to) = (at(&ui, a0), at(&ui, a1));
    drag(&mut ui, from, to, None);
    assert_eq!(guides.get_verticals(), 2);
    let solved = live(&ui);
    ui.press_key(Key::Escape);
    assert!(!guides.get_active());
    assert!(crop.get_active(), "Esc leaves guided mode, not the tool");
    assert_eq!(live(&ui), solved);
    ui.key('g');
    assert_eq!(guides.get_verticals(), 2, "still there");
    // The ruler and guided mode take turns.
    ui.key('l');
    assert!(!guides.get_active());
    assert!(app.global::<RulerState>().get_active());
    ui.press_key(Key::Escape);

    // Enter commits one "Crop" step that undo takes back.
    ui.press_key(Key::Return);
    assert!(!crop.get_active());
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(ui.editor.edits.borrow().undo_label(), Some("Crop"));
    assert!((committed(&ui).perspective_vertical - solved.perspective_vertical).abs() < 1e-3);
    ui.app.invoke_undo();
    assert_eq!(committed(&ui).perspective_vertical, 0.0);

    // Undone, the guides went with the values (they are kept with the
    // edit, #136); the commands are only for the tool.
    ui.key('r');
    ui.editor.publish_crop();
    let commands = Rc::clone(&ui.editor.commands);
    commands
        .execute("crop.guided", &serde_json::Value::Null)
        .expect("guided on");
    assert!(guides.get_active());
    assert_eq!(guides.get_verticals(), 0);
    assert_eq!(
        commands.execute("crop.guide_delete", &serde_json::Value::Null),
        Err(commands::CommandError::Disabled("crop.guide_delete".into())),
        "only with a guide selected"
    );
    commands
        .execute("crop.guided_cancel", &serde_json::Value::Null)
        .expect("guided off");
    assert_eq!(
        commands.execute("crop.guided_cancel", &serde_json::Value::Null),
        Err(commands::CommandError::Disabled(
            "crop.guided_cancel".into()
        )),
        "only while guided mode is on"
    );
    ui.press_key(Key::Escape);
    assert!(!crop.get_active());
    assert_eq!(
        commands.execute("crop.guided", &serde_json::Value::Null),
        Err(commands::CommandError::Disabled("crop.guided".into())),
        "only while cropping"
    );
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Guided perspective's guides are kept with the edit (#136): Done commits
/// them with the values as one "Crop" step; leaving and re-entering the
/// tool, switching photos or a fresh controller (a relaunch) shows them
/// again without solving; they turn and flip with the photo; undo and redo
/// cover adding and deleting one; a step that changes only guides leaves
/// the render alone; a slider keeps them; and a paste that changes their
/// values, Reset in the tool and Reset All drop them.
#[test]
fn crop_guides_are_kept_with_the_edit() {
    use develop_settings::{GuideAxis, PerspectiveGuides, Section, SettingsTransfer};
    let (mut ui, workspace, origin) = crop_view_harness("guides-kept-check");
    let catalog = workspace.join("catalog.sqlite3");
    let source = workspace.join("photo.raf");
    let other = workspace.join("other.raf");
    std::fs::write(&other, b"raw").expect("other photo");
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let guides = app.global::<GuidesState>();
    let commands = Rc::clone(&ui.editor.commands);
    // Where the window shows the as-shot point at fractions (u, v), under
    // the tool's turns and correction now.
    let at = |ui: &Harness, (u, v): (f64, f64)| {
        let editor = &ui.editor;
        let point = editor.crop.borrow().as_ref().map(|session| {
            let tool = session.tool();
            tool.oriented_to_tool(tool.as_shot_to_oriented((u, v)))
                .expect("on the photo")
        });
        let view = editor.develop.view_state().expect("a view");
        let (x, y) = view.image_to_screen(point.expect("cropping"));
        (origin.0 + x as f32, origin.1 + y as f32)
    };
    let drag = |ui: &mut Harness, from: (f32, f32), to: (f32, f32)| {
        ui.press(from.0, from.1);
        for step in 1..=4 {
            let t = step as f32 / 4.0;
            ui.dispatch(WindowEvent::PointerMoved {
                position: LogicalPosition::new(
                    from.0 + (to.0 - from.0) * t,
                    from.1 + (to.1 - from.1) * t,
                ),
            });
        }
        ui.release(to.0, to.1);
        ui.wait(1_000);
    };
    let open_guided = |ui: &mut Harness| {
        ui.key('r');
        ui.render();
        ui.editor.publish_crop();
        ui.key('g');
        assert!(guides.get_active());
    };
    let kept = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .guides
            .clone()
    };
    let committed = |ui: &Harness| ui.editor.edits.borrow().document().committed().clone();
    let live = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .live()
            .adjustments
            .geometry
    };
    let close = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01;
    let (a0, a1) = ((0.25, 0.9), (0.31, 0.1));
    let (b0, b1) = ((0.75, 0.9), (0.69, 0.1));

    // Two converging verticals; Done commits values and guides as one step.
    open_guided(&mut ui);
    for (from, to) in [(a0, a1), (b0, b1)] {
        let (from, to) = (at(&ui, from), at(&ui, to));
        drag(&mut ui, from, to);
    }
    let solved = live(&ui);
    assert!(solved.perspective_vertical < -10.0, "{solved:?}");
    ui.press_key(Key::Return);
    assert!(!crop.get_active());
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(ui.editor.edits.borrow().undo_label(), Some("Crop"));
    let stored = kept(&ui);
    assert_eq!(stored.guides().len(), 2);
    assert!(
        stored
            .guides()
            .iter()
            .all(|guide| guide.axis == GuideAxis::Vertical)
    );
    assert!(close(stored.guides()[0].start, a0) && close(stored.guides()[1].end, b1));
    assert!(stored.base().is_zero());
    let solved = committed(&ui).adjustments.geometry;

    // Leaving and re-entering the tool shows them as they were, unsolved.
    open_guided(&mut ui);
    assert_eq!(guides.get_verticals(), 2);
    assert!(
        guides.get_status().contains("kept"),
        "{}",
        guides.get_status()
    );
    assert_eq!(live(&ui), solved);
    assert!(!crop.get_changed());
    ui.snapshot("guides-kept-1-restored");
    ui.press_key(Key::Return);
    assert_eq!(ui.steps(), (1, 1), "nothing changed, nothing recorded");

    // Another photo has none; back, they come from the catalog, as they
    // do for a fresh controller (a relaunch).
    ui.open(&other);
    assert!(kept(&ui).is_empty());
    ui.open(&source);
    assert_eq!(kept(&ui), stored);
    let relaunched = crate::edits::EditController::open(&catalog, &source);
    assert_eq!(relaunched.guides(), &stored);
    open_guided(&mut ui);
    assert_eq!(guides.get_verticals(), 2);

    // A quarter turn in the tool keeps them on the photo, shown level now,
    // as shot unchanged; grabbing one solves the turned correction.
    commands
        .execute("crop.rotate", &serde_json::json!({ "clockwise": true }))
        .expect("turn");
    assert_eq!((guides.get_verticals(), guides.get_horizontals()), (0, 2));
    assert!(guides.get_status().contains("kept"));
    let end = at(&ui, a1);
    drag(&mut ui, end, end);
    let turned = live(&ui);
    assert!(
        (turned.perspective_horizontal.abs() - solved.perspective_vertical.abs()).abs() < 0.1
            && turned.perspective_vertical.abs() < 0.1,
        "{turned:?} vs {solved:?}"
    );
    ui.snapshot("guides-kept-2-turned");
    ui.press_key(Key::Return);
    assert_eq!(ui.steps(), (2, 2));
    assert_eq!(kept(&ui).guides().len(), 2);
    assert!(
        kept(&ui)
            .guides()
            .iter()
            .all(|guide| guide.axis == GuideAxis::Vertical)
    );
    // Outside the tool a flip and a turn keep them exactly.
    let turned_kept = kept(&ui);
    ui.editor.flip();
    ui.editor.rotate(false);
    assert_eq!(kept(&ui), turned_kept);
    assert_eq!(ui.steps(), (4, 4));
    for _ in 0..3 {
        ui.app.invoke_undo();
    }
    assert_eq!(kept(&ui), stored);
    assert_eq!(committed(&ui).adjustments.geometry, solved);

    // Deleting a guide is part of the Crop step; undo and redo move it.
    open_guided(&mut ui);
    let start = at(&ui, b0);
    drag(&mut ui, start, start);
    ui.press_key(Key::Backspace);
    assert_eq!(guides.get_verticals(), 1);
    ui.press_key(Key::Return);
    assert_eq!(ui.steps(), (2, 2), "the redo of the turn is gone");
    assert_eq!(kept(&ui).guides().len(), 1);
    assert_eq!(live(&ui).perspective_vertical, 0.0, "one guide straightens");
    ui.app.invoke_undo();
    assert_eq!(kept(&ui), stored);
    assert_eq!(committed(&ui).adjustments.geometry, solved);
    ui.app.invoke_redo();
    assert_eq!(kept(&ui).guides().len(), 1);
    ui.app.invoke_undo();

    // A slider keeps them; the tool shows them again, off their axes.
    {
        let mut edits = ui.editor.edits.borrow_mut();
        edits
            .preview(ControlId::PERSPECTIVE_VERTICAL.as_str(), -3.0)
            .expect("slider");
        edits
            .release(ControlId::PERSPECTIVE_VERTICAL.as_str())
            .expect("release");
    }
    assert_eq!(
        committed(&ui).adjustments.geometry.perspective_vertical,
        -3.0
    );
    assert_eq!(kept(&ui), stored);
    open_guided(&mut ui);
    assert_eq!(guides.get_verticals(), 2);
    ui.press_key(Key::Escape);
    ui.press_key(Key::Escape);
    assert!(!crop.get_active());

    // A paste of the same framing keeps them; of other values drops them
    // in the same step, which undo takes back.
    let paste = |ui: &Harness, adjustments| {
        let transfer = SettingsTransfer::new(adjustments, Section::ALL);
        let change = ui
            .editor
            .edits
            .borrow_mut()
            .paste(&transfer, "Paste Settings");
        ui.editor.apply(Ok(change));
    };
    let mut same = committed(&ui).adjustments;
    same.light.exposure_ev = 1.0;
    paste(&ui, same);
    assert_eq!(kept(&ui), stored);
    let steps = ui.steps();
    let mut other_values = committed(&ui).adjustments;
    other_values.geometry.perspective_vertical = -20.0;
    paste(&ui, other_values);
    assert_eq!(ui.steps().0, steps.0 + 1);
    assert!(kept(&ui).is_empty(), "pasted values drop the guides");
    ui.app.invoke_undo();
    assert_eq!(kept(&ui), stored);

    // The tool's Reset drops them, as does Reset All.
    open_guided(&mut ui);
    crop.invoke_reset();
    assert_eq!(guides.get_verticals(), 0);
    ui.press_key(Key::Return);
    assert!(kept(&ui).is_empty());
    ui.app.invoke_undo();
    assert_eq!(kept(&ui), stored);
    let change = ui.editor.edits.borrow_mut().reset_all();
    ui.editor.apply(Ok(change));
    assert_eq!(committed(&ui), DevelopSettings::default());

    // A guide that solves nothing (plumb already) is a step of guides
    // alone: recorded and undone, but nothing to render.
    let before = committed(&ui);
    let (parameters, key) = (before.to_edit_parameters().unwrap(), before.render_key());
    open_guided(&mut ui);
    let (from, to) = (at(&ui, (0.5, 0.8)), at(&ui, (0.5, 0.2)));
    drag(&mut ui, from, to);
    assert_eq!(
        live(&ui),
        before.adjustments.geometry,
        "{}",
        guides.get_status()
    );
    ui.press_key(Key::Return);
    let after = committed(&ui);
    assert_eq!(after.guides.guides().len(), 1);
    assert_eq!(after.adjustments, before.adjustments);
    assert_eq!(after.to_edit_parameters().unwrap(), parameters);
    assert_eq!(after.render_key(), key);
    assert_eq!(ui.editor.edits.borrow().undo_label(), Some("Crop"));
    ui.app.invoke_undo();
    assert_eq!(kept(&ui), PerspectiveGuides::default());
    let _ = std::fs::remove_dir_all(&workspace);
}

/// A crop view harness on a GFX 50R stand-in whose file carries a barrel
/// lens profile (#92), its checkbox live, with the Photo menu's resets.
fn lens_crop_harness(name: &str) -> (Harness, PathBuf, Rc<RefCell<LibraryController>>) {
    let (ui, workspace, _) = crop_view_harness(name);
    let lens = image_domain::LensDistortion::new(IMAGE, [-0.04, 0.0, 0.006]).expect("barrel");
    ui.editor.develop.set_test_photo(develop::TestPhoto {
        stored: IMAGE,
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: None,
        lens: Some(lens),
        dynamic_range: None,
        chromatic: false,
    });
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        None,
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    settings_sync::install(&ui.app, &library, &ui.editor);
    ui.editor.sync_ui(&ui.app);
    assert!(ui.app.global::<LensState>().get_available());
    (ui, workspace, library)
}

/// The live framing as Develop shows it, checked to show only image: the
/// constrained crop (#121) holds on the combined warp.
fn assert_framing_valid(ui: &Harness, how: &str) -> serde_json::Value {
    let framing = ui.editor.develop.framing().expect("framing");
    let report = crate::control::inspect::framing(&framing);
    assert_eq!(report["outline_outside"], 0, "{how}: {report}");
    report
}

/// The crop tool's side panel (#177): Crop & Straighten replaces the
/// Develop panel while the tool is open (Crop, then Transform and Lens,
/// the footer pinned), nothing is added under the photo, every control
/// fits on a 13" screen, the aspect list, the typed ratio, the lock and
/// the overlay work, and Esc or Done brings the Develop panel back as it
/// was.
#[test]
fn crop_panel_replaces_the_develop_panel_and_fits_a_13_inch_screen() {
    use crate::control::widgets;
    let (mut ui, workspace, _library) = lens_crop_harness("crop-panel-check");
    layout::install(&ui.app, &ui.editor.commands, None, || {});
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let commands = Rc::clone(&ui.editor.commands);
    let shown = |ui: &Harness, id: &str| widgets::find(&ui.app, id).is_ok();
    let rect = |ui: &Harness, id: &str| widgets::find(&ui.app, id).expect(id).rect();
    let click = |ui: &mut Harness, id: &str| {
        let at = widgets::find(&ui.app, id).expect(id).point(0.5, 0.5);
        ui.click(at.x, at.y);
        ui.render();
    };
    const PANEL: [&str; 21] = [
        "crop.reset",
        "crop.reset_geometry",
        "crop.aspect",
        "crop.orientation",
        "crop.lock",
        "slider.crop.straighten",
        "crop.ruler",
        "crop.guided",
        "crop.rotate.left",
        "crop.rotate.right",
        "crop.flip",
        "crop.overlay",
        "crop.section.transform",
        "slider.geometry.perspective_vertical",
        "slider.geometry.perspective_horizontal",
        "crop.transform.guided",
        "crop.section.lens",
        "develop.lens.profile",
        "slider.geometry.distortion",
        "crop.cancel",
        "crop.done",
    ];

    // Develop, scrolled down to Lens, opened (it starts collapsed; #204).
    ui.render();
    // Presence's Detail rows (#172) open, to see them hidden too.
    for section in ["presence_detail", "lens"] {
        commands
            .execute(
                "develop.section",
                &serde_json::json!({ "section": section, "expanded": true }),
            )
            .expect("develop.section");
    }
    ui.render();
    scroll_panel_to(&mut ui, "slider.detail.texture_threshold");
    let viewport = rect(&ui, "develop.viewport");
    scroll_panel_to(&mut ui, "slider.geometry.distortion");
    let scrolled = rect(&ui, "slider.geometry.distortion");
    assert!(!shown(&ui, "crop.done"));

    // R: the panel is Crop & Straighten, the photo's area unchanged.
    ui.key('r');
    ui.render();
    assert!(crop.get_active());
    for id in PANEL {
        assert!(shown(&ui, id), "{id} shows while cropping");
    }
    for id in [
        "slider.light.exposure",
        "develop.section.light",
        "develop.section.histogram",
        "develop.section.presets",
        "develop.white_balance.mode",
        "develop.undo",
        "develop.section.presence_detail",
        "slider.detail.texture_threshold",
        "slider.detail.clarity_size",
    ] {
        assert!(!shown(&ui, id), "{id} is hidden while cropping");
    }
    assert_eq!(
        rect(&ui, "develop.viewport"),
        viewport,
        "nothing sits under the photo"
    );
    ui.snapshot("crop-panel-1-open");

    // On a 13" MacBook (1440x900 less the title bar) every control shows
    // above the pinned footer, which ends inside the window, with Larger
    // Text (#264) too.
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    // (The software renderer's buffer stays the harness's size, so this
    // reads the layout without drawing it.)
    for larger in [false, true] {
        appearance::apply_text_size(&ui.app, larger);
        let (_, footer_top, ..) = rect(&ui, "crop.cancel");
        for id in &PANEL[..PANEL.len() - 2] {
            let (_, top, _, height) = rect(&ui, id);
            assert!(
                top + height <= footer_top,
                "{id} ends at {} below the footer at {footer_top} (larger: {larger})",
                top + height
            );
        }
        let (_, top, _, height) = rect(&ui, "crop.done");
        assert!(top + height <= 891.0, "Done ends at {}", top + height);
    }
    appearance::apply_text_size(&ui.app, false);
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
    ui.render();

    // Tab hides the panel and shows it again; the tool stays open.
    ui.press_key(Key::Tab);
    ui.render();
    assert!(crop.get_active());
    assert!(!shown(&ui, "crop.done"));
    ui.press_key(Key::Tab);
    ui.render();
    assert!(shown(&ui, "crop.done"));

    // The aspect list: a choice applies; Custom… opens the ratio field,
    // which takes the typing.
    click(&mut ui, "crop.aspect");
    assert!(shown(&ui, "crop.aspect.as_shot"));
    click(&mut ui, "crop.aspect.4:5");
    assert_eq!(crop.get_preset(), "4:5");
    assert!(!shown(&ui, "crop.aspect.as_shot"), "the list closes");
    click(&mut ui, "crop.aspect");
    click(&mut ui, "crop.aspect.custom");
    assert!(crop.get_custom_open());
    ui.render();
    for letter in "3:1".chars() {
        ui.key(letter);
    }
    ui.press_key(Key::Return);
    ui.render();
    assert_eq!(crop.get_preset(), "3:1");
    assert!(crop.get_active(), "Enter in the field applies, not Done");

    // The lock: unlocked is Free; locked again holds the crop's ratio.
    commands
        .execute("crop.lock", &serde_json::json!({ "locked": false }))
        .expect("unlock");
    assert!(!crop.get_locked());
    assert_eq!(crop.get_preset(), "Free");
    commands
        .execute("crop.lock", &serde_json::json!({}))
        .expect("toggle");
    assert!(crop.get_locked());
    assert_eq!(crop.get_preset(), "3:1");

    // O cycles the overlay; `crop.overlay` chooses one.
    assert_eq!(crop.get_overlay(), "thirds");
    ui.key('o');
    assert_eq!(crop.get_overlay(), "grid");
    commands
        .execute(
            "crop.overlay",
            &serde_json::json!({ "overlay": "diagonals" }),
        )
        .expect("overlay");
    assert_eq!(crop.get_overlay(), "diagonals");
    ui.snapshot("crop-panel-2-custom-diagonals");

    // Esc: the Develop panel is back as it was, scrolled to Lens; the
    // ratio field is closed for next time. The overlay is kept.
    ui.press_key(Key::Escape);
    ui.render();
    assert!(!crop.get_active());
    assert!(!crop.get_custom_open());
    assert_eq!(rect(&ui, "slider.geometry.distortion"), scrolled);
    assert!(!shown(&ui, "crop.done"));
    assert_eq!(ui.steps(), (0, 0));

    // Done commits the session as one step and brings it back too.
    ui.key('r');
    commands
        .execute("crop.preset", &serde_json::json!({ "preset": "1:1" }))
        .expect("square");
    click(&mut ui, "crop.done");
    assert!(!crop.get_active());
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(crop.get_overlay(), "diagonals");
    assert_eq!(rect(&ui, "slider.geometry.distortion"), scrolled);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The crop panel's icon buttons (#186) explain themselves: after a
/// moment's hover each shows a themed hint above it, naming what it does
/// and the key that does the same, inside the panel; a press hides it and
/// it goes when the pointer leaves. Flip's icon fills one of its mirrored
/// triangles.
#[test]
fn crop_icon_buttons_hint_their_action_and_key_after_a_moment() {
    use crate::control::widgets;
    let (mut ui, workspace, _library) = lens_crop_harness("crop-hint-check");
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let hint = |ui: &mut Harness| {
        ui.render();
        widgets::find(&ui.app, "ui.hint").ok().map(|hint| {
            let json = hint.to_json();
            let key = json["description"].as_str().unwrap_or_default().to_owned();
            let rect = hint.rect();
            (hint.label.unwrap_or_default(), key, rect)
        })
    };
    let hover = |ui: &mut Harness, x: f32, y: f32| {
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x, y),
        });
        ui.render();
    };

    ui.render();
    ui.key('r');
    ui.render();
    assert!(crop.get_active());
    let (viewport_x, _, viewport_width, _) = widgets::find(&ui.app, "develop.viewport")
        .expect("viewport")
        .rect();
    let panel_left = viewport_x + viewport_width;
    for (id, label, key) in [
        ("crop.rotate.left", "Rotate Left", ","),
        ("crop.rotate.right", "Rotate Right", "."),
        ("crop.flip", "Flip Horizontal: mirror left to right", ""),
        ("crop.orientation", "Landscape: swap to portrait", "X"),
        ("crop.lock", "Aspect locked: handles keep the ratio", ""),
    ] {
        let button = widgets::find(&ui.app, id).expect(id);
        let (x, y, width, height) = button.rect();
        hover(&mut ui, x + width / 2.0, y + height / 2.0);
        assert_eq!(hint(&mut ui), None, "{id}: not at once");
        ui.wait(500);
        let (shown, shown_key, (hint_x, hint_y, hint_width, hint_height)) =
            hint(&mut ui).unwrap_or_else(|| panic!("{id} hints"));
        assert_eq!((shown.as_str(), shown_key.as_str()), (label, key), "{id}");
        assert!(hint_y + hint_height <= y, "{id}: the hint sits above it");
        assert!(
            hint_x >= panel_left && hint_x + hint_width <= WIDTH as f32,
            "{id}: the hint is inside the panel, {hint_x}..{}",
            hint_x + hint_width
        );
        if id == "crop.flip" {
            ui.snapshot("crop-hint-flip-graphite");
            crate::appearance::apply(&ui.app, crate::appearance::Theme::Warm);
            ui.snapshot("crop-hint-flip-warm");
            crate::appearance::apply(&ui.app, crate::appearance::Theme::Graphite);
        }
        // Off the button it goes.
        hover(&mut ui, viewport_x + viewport_width / 2.0, y + 200.0);
        assert_eq!(hint(&mut ui), None, "{id}: gone when the pointer leaves");
    }

    // A press hides it (and flips the photo); it waits for the pointer to
    // come back.
    let flip = widgets::find(&ui.app, "crop.flip").expect("flip");
    let at = flip.point(0.5, 0.5);
    hover(&mut ui, at.x, at.y);
    ui.wait(500);
    assert!(hint(&mut ui).is_some());
    ui.click(at.x, at.y);
    ui.wait(1_000);
    assert_eq!(hint(&mut ui), None, "a press puts it off");
    assert!(crop.get_changed(), "the click flipped the photo");
    ui.press_key(Key::Escape);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Rotate near the corners (#186): the crop tool's Fit leaves a band
/// outside a whole-frame crop's handles on every side, so the zone just
/// outside each corner is on screen; there the system pointer is hidden
/// and the drawn rotate pointer follows it, and a drag turns the photo
/// about the crop's centre. The handles, edges and inside keep their
/// shapes.
#[test]
fn crop_corners_rotate_zone_is_on_screen_at_fit_and_turns_about_the_centre() {
    use crate::control::widgets;
    let (mut ui, workspace, origin) = crop_view_harness("crop-rotate-zone-check");
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let scale = ui.app.window().scale_factor();
    let glyph = |ui: &mut Harness| {
        ui.render();
        widgets::find(&ui.app, "crop.rotate_cursor")
            .ok()
            .map(|glyph| glyph.rect())
    };
    let hover = |ui: &mut Harness, at: (f32, f32)| {
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(at.0, at.1),
        });
        ui.render();
    };
    // The crop on screen, logical window pixels.
    let rect = |crop: &CropState| {
        (
            origin.0 + crop.get_x0() / scale,
            origin.1 + crop.get_y0() / scale,
            origin.0 + crop.get_x1() / scale,
            origin.1 + crop.get_y1() / scale,
        )
    };

    ui.key('r');
    ui.render();
    ui.editor.publish_crop();
    let view = crop_view(&ui);
    assert_eq!(view["fit"], true);
    let (_, _, viewport_width, viewport_height) = widgets::find(&ui.app, "develop.viewport")
        .expect("viewport")
        .rect();
    let (x0, y0, x1, y1) = rect(&crop);
    let margin = crate::crop::FIT_MARGIN as f32;
    // A whole-frame crop: the photo's edge, at least the margin in from
    // the viewport's on every side, and exactly it on the tighter axis.
    let gaps = [
        x0 - origin.0,
        y0 - origin.1,
        origin.0 + viewport_width - x1,
        origin.1 + viewport_height - y1,
    ];
    assert!(gaps.iter().all(|gap| *gap >= margin - 0.5), "{gaps:?}");
    assert!(
        gaps.iter().any(|gap| (gap - margin).abs() < 0.5),
        "{gaps:?}"
    );

    // Just outside each corner handle, the rotate zone: on screen, the
    // system pointer hidden and the rotate pointer drawn centred on it.
    let reach = margin - crate::crop::ROTATE_BAND as f32 / 2.0;
    for (corner, (cx, cy), (sx, sy)) in [
        (0, (x0, y0), (-1.0, -1.0)),
        (1, (x1, y0), (1.0, -1.0)),
        (2, (x1, y1), (1.0, 1.0)),
        (3, (x0, y1), (-1.0, 1.0)),
    ] {
        let at = (cx + sx * reach, cy + sy * reach);
        assert!(
            at.0 > origin.0
                && at.0 < origin.0 + viewport_width
                && at.1 > origin.1
                && at.1 < origin.1 + viewport_height,
            "corner {corner}'s rotate zone is on screen: {at:?}"
        );
        hover(&mut ui, at);
        assert_eq!(crop.get_cursor(), "rotate", "corner {corner}");
        let (gx, gy, gw, gh) = glyph(&mut ui).expect("the rotate pointer");
        assert!(
            (gx + gw / 2.0 - at.0).abs() < 1.0 && (gy + gh / 2.0 - at.1).abs() < 1.0,
            "centred on the pointer"
        );
        // The handle itself still resizes.
        hover(&mut ui, (cx, cy));
        assert_eq!(
            crop.get_cursor(),
            if corner % 2 == 0 { "nwse" } else { "nesw" }
        );
        assert_eq!(
            glyph(&mut ui),
            None,
            "corner {corner}: the handle's pointer"
        );
    }
    hover(&mut ui, ((x0 + x1) / 2.0, y0));
    assert_eq!(crop.get_cursor(), "ns", "an edge");
    hover(&mut ui, ((x0 + x1) / 2.0, (y0 + y1) / 2.0));
    assert_eq!(crop.get_cursor(), "move");
    assert_eq!(glyph(&mut ui), None);

    // Hovering the top-right corner's zone, in either theme.
    let start = (x1 + reach, y0 - reach);
    hover(&mut ui, start);
    ui.snapshot("crop-rotate-zone-graphite");
    crate::appearance::apply(&ui.app, crate::appearance::Theme::Warm);
    ui.snapshot("crop-rotate-zone-warm");
    crate::appearance::apply(&ui.app, crate::appearance::Theme::Graphite);

    // A drag from there 10° round the crop's centre straightens it by 10°,
    // about that centre. The rotate pointer stays with it while it is over
    // the photo's viewport; past its edge the system pointer is back and
    // the drag still turns the photo.
    let centre = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let (dx, dy) = (start.0 - centre.0, start.1 - centre.1);
    let radius = dx.hypot(dy);
    let from = dy.atan2(dx);
    let inside = |at: (f32, f32)| {
        at.0 >= origin.0
            && at.0 < origin.0 + viewport_width
            && at.1 >= origin.1
            && at.1 < origin.1 + viewport_height
    };
    ui.press(start.0, start.1);
    let mut left_the_viewport = false;
    for step in 1..=10 {
        let angle = from + (step as f32).to_radians();
        let at = (
            centre.0 + radius * angle.cos(),
            centre.1 + radius * angle.sin(),
        );
        hover(&mut ui, at);
        assert_eq!(crop.get_cursor(), "rotate");
        assert_eq!(
            glyph(&mut ui).is_some(),
            inside(at),
            "step {step} at {at:?}"
        );
        left_the_viewport |= !inside(at);
        if step == 2 {
            assert!(inside(at));
            ui.snapshot("crop-rotate-zone-dragging");
        }
    }
    assert!(left_the_viewport, "the band is narrow: the drag leaves it");
    assert!(
        (crop.get_straighten().abs() - 10.0).abs() < 0.2,
        "{}",
        crop.get_straighten()
    );
    let (nx0, ny0, nx1, ny1) = rect(&crop);
    assert!(
        ((nx0 + nx1) / 2.0 - centre.0).abs() < 1.0 && ((ny0 + ny1) / 2.0 - centre.1).abs() < 1.0,
        "about the crop's centre"
    );
    assert!(nx1 - nx0 < x1 - x0, "the crop shrinks to stay on the photo");
    let end = from + 10_f32.to_radians();
    ui.release(centre.0 + radius * end.cos(), centre.1 + radius * end.sin());
    ui.wait(1_000);
    ui.press_key(Key::Escape);
    assert!(!crop.get_active());
    let _ = std::fs::remove_dir_all(&workspace);
}

/// In the crop tool (#170), Lens ▸ Profile corrections, Transform's
/// Vertical and Horizontal and Lens's Distortion apply live: the tool stays
/// open, its crop refits to the new warp and stays inside it, Esc takes
/// them back and Done commits them with the crop as one step. Every other
/// control still commits the crop and closes the tool.
#[test]
fn crop_tool_applies_lens_and_transform_live_and_esc_reverts() {
    const PROFILE: &str = "develop.lens.profile";
    let (mut ui, workspace, _library) = lens_crop_harness("crop-lens-check");
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let lens = app.global::<LensState>();
    let commands = Rc::clone(&ui.editor.commands);
    let vertical = ControlId::PERSPECTIVE_VERTICAL.as_str();
    let horizontal = ControlId::PERSPECTIVE_HORIZONTAL.as_str();
    let distortion = ControlId::DISTORTION.as_str();
    let live = |ui: &Harness| ui.editor.edits.borrow().geometry();
    let committed = |ui: &Harness| ui.editor.edits.borrow().document().committed().clone();
    let tool = |ui: &Harness| {
        ui.editor
            .crop
            .borrow()
            .as_ref()
            .map(|session| session.tool().geometry())
    };
    // The tool is open, previews what it shows, and the crop fits.
    let cropping = |ui: &mut Harness, how: &str| {
        ui.render();
        assert!(crop.get_active(), "{how}: the tool stays open");
        assert_eq!(tool(ui), Some(live(ui)), "{how}: the preview is the tool's");
        assert_framing_valid(ui, how);
        assert_eq!(crop.get_preset(), "1:1", "{how}: the aspect stays");
        let shown = live(ui);
        assert_eq!(
            lens.get_checked(),
            shown.profile_corrections,
            "{how}: the checkbox"
        );
    };

    // A square crop, committed.
    ui.key('r');
    crop.invoke_set_preset("1:1".into());
    ui.press_key(Key::Return);
    assert_eq!(ui.steps(), (1, 1));
    let base = committed(&ui);
    let base_output = assert_framing_valid(&ui, "the square crop");
    assert!(base.adjustments.geometry.crop.is_some());
    assert!(base.adjustments.geometry.profile_corrections);

    // In the tool: Vertical by its slider, the profile by its checkbox
    // and Distortion by `develop.set`.
    ui.key('r');
    ui.render();
    ui.editor.publish_crop();
    app.invoke_control_changed(vertical.into(), -20.0);
    app.invoke_control_changed(vertical.into(), -40.0);
    app.invoke_control_released(vertical.into());
    cropping(&mut ui, "Vertical");
    assert_eq!(live(&ui).perspective_vertical, -40.0);
    let keystoned = assert_framing_valid(&ui, "Vertical");
    assert_eq!(keystoned["warped"], true);
    let width = |report: &serde_json::Value| report["output"][0].as_u64().expect("a width");
    assert!(
        width(&keystoned) < width(&base_output),
        "the crop shrinks into the corrected frame: {keystoned} vs {base_output}"
    );
    scroll_panel_to(&mut ui, PROFILE);
    click_widget(&mut ui, PROFILE);
    cropping(&mut ui, "the profile checkbox");
    assert!(!live(&ui).profile_corrections);
    assert!(!widget_checked(&ui, PROFILE));
    assert_eq!(
        assert_framing_valid(&ui, "profile off")["lens_profile"],
        false
    );
    ui.snapshot("crop-lens-1-profile-off");
    commands
        .execute("develop.set", &serde_json::json!({ distortion: 30 }))
        .expect("distortion");
    cropping(&mut ui, "Distortion");
    assert_eq!(live(&ui).distortion, 30.0);
    // Resetting a slider resets it in the tool.
    app.invoke_control_reset(distortion.into());
    cropping(&mut ui, "a slider reset");
    assert_eq!(live(&ui).distortion, 0.0);
    assert_eq!(ui.steps(), (1, 1), "nothing is recorded while cropping");
    assert!(crop.get_changed());

    // Esc takes it all back.
    ui.press_key(Key::Escape);
    assert!(!crop.get_active());
    assert_eq!(committed(&ui), base);
    assert_eq!(live(&ui), base.adjustments.geometry);
    assert_eq!(ui.steps(), (1, 1));
    // Develop's own panel is back, scrolled as it was.
    scroll_panel_to(&mut ui, PROFILE);
    assert!(widget_checked(&ui, PROFILE), "the checkbox is back on");

    // Done commits them, with the crop, as one step.
    ui.key('r');
    ui.render();
    app.invoke_control_changed(vertical.into(), -40.0);
    app.invoke_control_released(vertical.into());
    commands
        .execute(PROFILE, &serde_json::json!({ "enabled": false }))
        .expect("profile off");
    cropping(&mut ui, "the profile command");
    commands
        .execute(
            "develop.set",
            &serde_json::json!({ horizontal: 15, distortion: -10 }),
        )
        .expect("two at once");
    cropping(&mut ui, "Horizontal and Distortion");
    ui.snapshot("crop-lens-2-transformed");
    ui.press_key(Key::Return);
    assert!(!crop.get_active());
    assert_eq!(ui.steps(), (2, 2));
    assert_eq!(ui.editor.edits.borrow().undo_label(), Some("Crop"));
    let done = committed(&ui).adjustments.geometry;
    assert_eq!(
        (
            done.perspective_vertical,
            done.perspective_horizontal,
            done.distortion,
            done.profile_corrections
        ),
        (-40.0, 15.0, -10.0, false)
    );
    assert_framing_valid(&ui, "committed");
    assert!(!lens.get_checked());
    ui.app.invoke_undo();
    assert_eq!(committed(&ui), base, "one step");
    ui.app.invoke_redo();
    assert_eq!(committed(&ui).adjustments.geometry, done);

    // Anything else commits the crop and closes the tool: a tone slider,
    // the white balance menu and Black & White.
    let exposure = ControlId::EXPOSURE.as_str();
    type Close<'a> = (&'a str, &'a dyn Fn(&Harness));
    let closes: [Close; 3] = [
        ("Exposure", &|ui| {
            ui.app.invoke_control_changed(exposure.into(), 0.5);
            ui.app.invoke_control_released(exposure.into());
        }),
        ("the white balance menu", &|ui| {
            ui.app.global::<WhiteBalanceState>().invoke_mode_selected(2);
        }),
        ("Black & White", &|ui| {
            ui.editor
                .commands
                .execute(
                    "develop.black_white",
                    &serde_json::json!({ "enabled": true }),
                )
                .expect("black & white");
        }),
    ];
    for (value, (how, close)) in [-30.0, -31.0, -32.0].into_iter().zip(closes) {
        ui.key('r');
        ui.render();
        app.invoke_control_changed(vertical.into(), value);
        app.invoke_control_released(vertical.into());
        let steps = ui.steps().0;
        close(&ui);
        assert!(!crop.get_active(), "{how} closes the tool");
        assert_eq!(ui.steps().0, steps + 2, "{how}: the crop, then itself");
        assert_eq!(
            committed(&ui).adjustments.geometry.perspective_vertical,
            value,
            "{how}: the crop was committed"
        );
    }
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Reset Geometry (#169) returns the crop, aspect, angle, ruler line,
/// guides, Transform and Lens to as shot as one step, keeping the quarter
/// turn, flip, tone, black & white and spots; from the Photo menu, and
/// in the crop tool, where it stays open, Esc takes it back and Done
/// commits it.
#[test]
fn reset_geometry_resets_the_framing_only_as_one_step() {
    use develop_settings::{GuideAxis, GuideBase, PerspectiveGuide, PerspectiveGuides};
    use image_domain::{CropRect, Geometry, Spot, SpotMode};
    const BUTTON: &str = "crop.reset_geometry";
    let (mut ui, workspace, _library) = lens_crop_harness("reset-geometry-check");
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let commands = Rc::clone(&ui.editor.commands);
    let committed = |ui: &Harness| ui.editor.edits.borrow().document().committed().clone();
    let live = |ui: &Harness| ui.editor.edits.borrow().geometry();
    let reset = Geometry {
        quarter_turns: 1,
        flip_horizontal: true,
        ..Geometry::default()
    };

    // Tone, black & white and a spot; then every geometry field off as
    // shot, with guides.
    commands
        .execute(
            "develop.set",
            &serde_json::json!({ ControlId::EXPOSURE.as_str(): 1.0 }),
        )
        .expect("exposure");
    commands
        .execute(
            "develop.black_white",
            &serde_json::json!({ "enabled": true }),
        )
        .expect("black & white");
    let spot = Spot {
        mode: SpotMode::Heal,
        x: 0.3,
        y: 0.4,
        source_x: 0.35,
        source_y: 0.45,
        radius: 0.02,
        feather: 0.5,
        opacity: 1.0,
    };
    let guides = PerspectiveGuides::new(
        [
            PerspectiveGuide {
                axis: GuideAxis::Vertical,
                start: (0.25, 0.9),
                end: (0.31, 0.1),
            },
            PerspectiveGuide {
                axis: GuideAxis::Vertical,
                start: (0.75, 0.9),
                end: (0.69, 0.1),
            },
        ],
        GuideBase::default(),
    );
    {
        let mut edits = ui.editor.edits.borrow_mut();
        edits.preview_spots(&[spot]).expect("spot");
        edits.commit("Spot Removal");
        edits
            .preview_geometry(Geometry {
                crop: Some(CropRect::new(0.2, 0.2, 0.5, 0.5)),
                straighten_degrees: 3.0,
                quarter_turns: 1,
                flip_horizontal: true,
                perspective_vertical: -20.0,
                perspective_horizontal: 10.0,
                distortion: 15.0,
                profile_corrections: false,
            })
            .expect("geometry");
        edits.preview_guides(guides.clone());
        edits.commit("Crop");
    }
    ui.editor.apply(Ok(crate::edits::Change::Committed));
    let edited = committed(&ui);
    let steps = ui.steps();
    assert_eq!(steps, (4, 4));
    assert!(commands.is_enabled("develop.reset_geometry"));

    // Photo ▸ Reset Geometry: one step, the rest kept.
    let (at, _) = menu_item(&mut ui, "Photo", "Reset Geometry");
    ui.click(at.x, at.y);
    ui.render();
    let after = committed(&ui);
    assert_eq!(after.adjustments.geometry, reset);
    assert!(after.guides.is_empty());
    assert_eq!(
        develop_settings::Adjustments {
            geometry: edited.adjustments.geometry,
            ..after.adjustments.clone()
        },
        edited.adjustments,
        "tone, black & white and spots are kept"
    );
    assert_eq!(after.process_version, edited.process_version);
    assert_eq!(ui.steps(), (5, 5));
    assert_eq!(app.get_undo_label(), "Undo Reset Geometry");
    assert!(app.global::<LensState>().get_checked(), "the profile is on");
    assert_framing_valid(&ui, "reset");
    ui.app.invoke_undo();
    assert_eq!(committed(&ui), edited, "undo restores it all");
    ui.app.invoke_redo();
    assert_eq!(committed(&ui), after);
    commands
        .execute("develop.reset_geometry", &serde_json::Value::Null)
        .expect("again");
    assert_eq!(ui.steps(), (5, 5), "nothing left to reset");
    assert!(
        app.get_status_label().contains("already as shot"),
        "{}",
        app.get_status_label()
    );
    ui.app.invoke_undo();

    // In the crop tool, with the ruler out: the tool stays open, the
    // ruler and guides go, and Esc takes it back.
    ui.key('r');
    ui.render();
    ui.editor.publish_crop();
    ui.key('l');
    assert!(app.global::<RulerState>().get_active());
    let shown_guides = |ui: &Harness| ui.editor.guides.borrow().guides().len();
    assert_eq!(shown_guides(&ui), 2);
    let button = crate::control::widgets::find(&ui.app, BUTTON)
        .expect("the toolbar's Reset Geometry")
        .to_json();
    assert_eq!(
        (&button["role"], &button["label"]),
        (&"button".into(), &"Reset Geometry".into())
    );
    ui.snapshot("reset-geometry-1-crop-tool");
    click_widget(&mut ui, BUTTON);
    assert!(crop.get_active());
    assert!(!app.global::<RulerState>().get_active());
    assert_eq!(shown_guides(&ui), 0);
    assert_eq!(live(&ui), reset);
    assert_eq!(crop.get_preset(), "Original");
    assert_eq!(crop.get_straighten(), 0.0);
    assert!(crop.get_changed());
    assert_eq!(ui.steps(), (4, 5), "a preview");
    assert_framing_valid(&ui, "in the tool");
    ui.snapshot("reset-geometry-2-reset");
    ui.press_key(Key::Escape);
    assert!(!crop.get_active());
    assert_eq!(committed(&ui), edited);
    assert_eq!(ui.editor.edits.borrow().guides(), &guides);

    // Done commits it as the tool's one Crop step; Reset Crop alone keeps
    // Transform and Lens.
    ui.key('r');
    ui.render();
    crop.invoke_reset();
    assert_eq!(
        live(&ui).warp_sliders(),
        edited.adjustments.geometry.warp_sliders()
    );
    assert!(!live(&ui).profile_corrections);
    commands
        .execute("develop.reset_geometry", &serde_json::Value::Null)
        .expect("in the tool");
    assert!(crop.get_active());
    assert_eq!(live(&ui), reset);
    ui.press_key(Key::Return);
    assert_eq!(ui.steps(), (5, 5));
    assert_eq!(ui.editor.edits.borrow().undo_label(), Some("Crop"));
    assert_eq!(committed(&ui).adjustments.geometry, reset);
    assert!(committed(&ui).guides.is_empty());
    ui.app.invoke_undo();
    assert_eq!(committed(&ui), edited);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// A Develop window with the crop tool's input on the real controller: a
/// stand-in GFX 50R photo (no GPU) whose view zooms and pans (#142).
fn crop_view_harness(name: &str) -> (Harness, PathBuf, (f32, f32)) {
    use crate::control::widgets;
    let workspace = std::env::temp_dir().join(format!("desktop-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.raf");
    std::fs::write(&source, b"raw").expect("source");
    let ui = Harness::new(&workspace.join("catalog.sqlite3"), &source);
    install_input(&ui.app, Rc::clone(&ui.editor.develop) as Rc<dyn InputHost>);
    ui.editor.develop.set_test_photo(develop::TestPhoto {
        stored: IMAGE,
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: None,
        lens: None,
        dynamic_range: None,
        chromatic: false,
    });
    let (x, y, _, _) = widgets::find(&ui.app, "develop.viewport")
        .expect("viewport")
        .rect();
    (ui, workspace, (x, y))
}

/// `ui.inspect`'s crop view: zoom, fit, the fitted rect and the photo on
/// screen.
fn crop_view(ui: &Harness) -> serde_json::Value {
    ui.editor.inspect_crop_view().expect("the crop tool's view")
}

fn rect_of(value: &serde_json::Value) -> develop_pyramid::RectF {
    let at = |index: usize| value[index].as_f64().expect("a number");
    develop_pyramid::RectF::new(at(0), at(1), at(2), at(3))
}

#[test]
fn crop_view_fits_the_turned_photo_and_holds_still_while_straightening() {
    let (mut ui, workspace, origin) = crop_view_harness("crop-fit-check");
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let develop_fit = ui.editor.develop.view_state().expect("Develop's view");
    let develop_width = f64::from(IMAGE.0) * develop_fit.zoom();

    // R: the photo, not the whole tool square, fills the viewport inside a
    // margin for the handles, about as large as Develop's Fit (the
    // toolbar takes some height).
    ui.key('r');
    ui.render();
    ui.editor.publish_crop();
    let level = crop_view(&ui);
    let viewport = (
        level["viewport"][0].as_f64().unwrap(),
        level["viewport"][1].as_f64().unwrap(),
    );
    let photo = rect_of(&level["photo_on_screen"]);
    assert_eq!(level["fit"], true);
    assert_eq!(level["photo_on_screen"], level["fit_rect_on_screen"]);
    let margin = crate::crop::FIT_MARGIN;
    assert!(
        (photo.width() - (viewport.0 - 2.0 * margin)).abs() < 0.5
            || (photo.height() - (viewport.1 - 2.0 * margin)).abs() < 0.5,
        "{level}"
    );
    assert!((photo.center().0 - viewport.0 * 0.5).abs() < 0.5);
    assert!((photo.center().1 - viewport.1 * 0.5).abs() < 0.5);
    // Develop's Fit in the same viewport, less the margin: the crop
    // toolbar is all that makes the photo smaller than in Develop.
    let same_fit = (viewport.0 / f64::from(IMAGE.0)).min(viewport.1 / f64::from(IMAGE.1));
    assert!(
        photo.width() > 0.9 * f64::from(IMAGE.0) * same_fit,
        "{level}"
    );
    assert!(
        photo.width() > 0.7 * develop_width,
        "{level} vs {develop_width}"
    );
    // The whole square would show the photo at about 55-60 % of that.
    let side = f64::from(IMAGE.0).hypot(f64::from(IMAGE.1)).ceil();
    assert!(photo.width() > 1.3 * f64::from(IMAGE.0) * viewport.0.min(viewport.1) / side);
    // The crop's corners are on the photo, so its handles are on screen.
    assert!((f64::from(crop.get_x0()) - photo.x0).abs() < 0.5);
    assert!((f64::from(crop.get_y1()) - photo.y1).abs() < 0.5);
    ui.snapshot("crop-view-1-level");

    // While the straighten slider moves the view holds still, however far
    // it turns; on release it fits the turned photo.
    let held = ui.editor.develop.view_state().unwrap();
    crop.invoke_straighten_changed(8.0);
    crop.invoke_straighten_changed(20.0);
    let during = ui.editor.develop.view_state().unwrap();
    assert_eq!(
        (during.zoom(), during.center()),
        (held.zoom(), held.center())
    );
    ui.snapshot("crop-view-2-turning");
    crop.invoke_straighten_released();
    let turned = crop_view(&ui);
    let fitted = rect_of(&turned["fit_rect"]);
    let (sin, cos) = 20_f64.to_radians().sin_cos();
    let (w, h) = (f64::from(IMAGE.0), f64::from(IMAGE.1));
    assert!(
        (fitted.width() - (w * cos + h * sin)).abs() < 1.0,
        "{turned}"
    );
    assert!((fitted.height() - (w * sin + h * cos)).abs() < 1.0);
    let zoom_20 = turned["zoom"].as_f64().unwrap();
    assert!(zoom_20 < held.zoom());
    let shown = rect_of(&turned["photo_on_screen"]);
    assert!(
        shown.x0 >= margin - 0.5 && shown.y0 >= margin - 0.5,
        "{turned}"
    );
    assert!(shown.x1 <= viewport.0 - margin + 0.5 && shown.y1 <= viewport.1 - margin + 0.5);
    ui.snapshot("crop-view-3-turned");

    // Back to level, the view keeps the largest turn's fit: it does not
    // breathe.
    crop.invoke_straighten_changed(0.0);
    crop.invoke_straighten_released();
    assert_eq!(crop_view(&ui)["zoom"].as_f64(), Some(zoom_20));

    // A drag outside the crop straightens and holds the view too; so does
    // a handle drag.
    let middle = (crop.get_y0() + crop.get_y1()) / 2.0;
    let outside = (origin.0 + crop.get_x0() - 30.0, origin.1 + middle);
    ui.press(outside.0, outside.1);
    for step in 1..=4 {
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(outside.0, outside.1 + 10.0 * step as f32),
        });
        let view = ui.editor.develop.view_state().unwrap();
        assert_eq!(view.zoom(), zoom_20, "held during the drag");
    }
    assert!(crop.get_straighten().abs() > 1.0, "the drag straightened");
    ui.release(outside.0, outside.1 + 40.0);
    ui.wait(1_000);
    assert_eq!(crop_view(&ui)["zoom"].as_f64(), Some(zoom_20));

    // A quarter turn fits the turned photo afresh.
    crop.invoke_straighten_reset();
    crop.invoke_rotate(true);
    let portrait = crop_view(&ui);
    let fitted = rect_of(&portrait["fit_rect"]);
    assert!(fitted.height() > fitted.width(), "{portrait}");
    assert!((fitted.width() - h).abs() < 1.0);
    ui.snapshot("crop-view-4-portrait");
    ui.press_key(Key::Escape);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn crop_view_zooms_and_pans_and_its_handles_ruler_and_guides_still_hit() {
    let (mut ui, workspace, origin) = crop_view_harness("crop-zoom-check");
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let ruler = app.global::<RulerState>();
    let guides = app.global::<GuidesState>();
    let zoom = |ui: &Harness| ui.editor.develop.view_state().unwrap().zoom();
    let center = |ui: &Harness| ui.editor.develop.view_state().unwrap().center();
    let scroll = |ui: &Harness, at: (f32, f32), dx: f32, dy: f32| {
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(at.0, at.1),
        });
        ui.dispatch(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(at.0, at.1),
            delta_x: dx,
            delta_y: dy,
        });
    };
    let drag = |ui: &mut Harness, from: (f32, f32), by: (f32, f32), snapshot: Option<&str>| {
        ui.press(from.0, from.1);
        for step in 1..=4 {
            let t = step as f32 / 4.0;
            ui.dispatch(WindowEvent::PointerMoved {
                position: LogicalPosition::new(from.0 + by.0 * t, from.1 + by.1 * t),
            });
        }
        if let Some(stage) = snapshot {
            ui.snapshot(stage);
        }
        ui.release(from.0 + by.0, from.1 + by.1);
        ui.wait(1_000);
    };

    ui.key('r');
    ui.render();
    ui.editor.publish_crop();
    let fit = zoom(&ui);
    assert!(fit < 0.5);

    // Z: 100 % where the pointer is, and back; F and Cmd-0 fit; Cmd-1 and
    // Cmd-2 are 100 % and 1:2. A click on the photo never zooms.
    let middle = (
        origin.0 + crop.get_x0() + 60.0,
        origin.1 + crop.get_y0() + 80.0,
    );
    ui.click(middle.0, middle.1);
    assert_eq!(zoom(&ui), fit, "clicks belong to the crop tool");
    ui.key('z');
    assert_eq!(zoom(&ui), 1.0);
    assert_eq!(crop_view(&ui)["fit"], false);
    ui.key('z');
    assert_eq!(zoom(&ui), fit);
    ui.shortcut(&[Key::Control], '2');
    assert_eq!(zoom(&ui), 0.5);
    ui.key('f');
    assert_eq!(zoom(&ui), fit);
    ui.shortcut(&[Key::Control], '1');
    assert_eq!(zoom(&ui), 1.0);

    // A two-finger drag pans at 100 %, as far as the photo and a margin.
    let before = center(&ui);
    scroll(&ui, middle, 40.0, 30.0);
    let after = center(&ui);
    assert!(
        after.0 < before.0 && after.1 < before.1,
        "{before:?} -> {after:?}"
    );
    for _ in 0..40 {
        scroll(&ui, middle, 400.0, 400.0);
    }
    let corner = crop_view(&ui);
    let photo = rect_of(&corner["photo_on_screen"]);
    assert!(
        (photo.x0 - crate::crop::FIT_MARGIN).abs() < 0.5
            && (photo.y0 - crate::crop::FIT_MARGIN).abs() < 0.5,
        "{corner}"
    );
    ui.snapshot("crop-zoom-1-corner");

    // The top-left handle is where it is drawn, the size it always is: a
    // drag takes its corner to the pointer, pixel for pixel.
    let handle = (origin.0 + crop.get_x0(), origin.1 + crop.get_y0());
    let rect_before = (crop.get_x0(), crop.get_y0(), crop.get_x1(), crop.get_y1());
    drag(
        &mut ui,
        (handle.0 + 3.0, handle.1 + 3.0),
        (50.0, 50.0),
        None,
    );
    assert!(crop.get_changed());
    assert!(
        (crop.get_x0() - (rect_before.0 + 53.0)).abs() < 1.0,
        "{rect_before:?} -> {}",
        crop.get_x0()
    );
    // The original ratio holds.
    let tall = IMAGE.1 as f32 / IMAGE.0 as f32;
    assert!(
        (crop.get_y0() - (rect_before.1 + 53.0 * tall)).abs() < 1.0,
        "{}",
        crop.get_y0()
    );
    assert_eq!(zoom(&ui), 1.0, "a handle drag keeps the zoom");

    // The ruler at 100 %: scrolling over it pans, and a line 4° off levels
    // the photo as at Fit.
    ui.key('l');
    assert!(ruler.get_active());
    let before = center(&ui);
    scroll(&ui, middle, -60.0, -60.0);
    assert_ne!(center(&ui), before, "scrolling over the ruler pans");
    let tilt = 4_f32.to_radians().tan();
    let from = (origin.0 + 120.0, origin.1 + 160.0);
    drag(
        &mut ui,
        from,
        (300.0, 300.0 * tilt),
        Some("crop-zoom-2-ruler"),
    );
    assert!(!ruler.get_active());
    assert!(
        (crop.get_straighten() + 4.0).abs() < 0.05,
        "{}",
        crop.get_straighten()
    );
    assert_eq!(zoom(&ui), 1.0);

    // A guide at 100 %: its end is hit within a few pixels on screen, and
    // a press there moves it.
    ui.key('g');
    assert!(guides.get_active());
    drag(
        &mut ui,
        (origin.0 + 200.0, origin.1 + 360.0),
        (6.0, -220.0),
        None,
    );
    assert_eq!(guides.get_verticals(), 1);
    let line = guides.get_guides().row_data(0).expect("a guide");
    let end = (origin.0 + line.x0, origin.1 + line.y0);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(end.0 - 6.0, end.1 - 6.0),
    });
    assert!(guides.get_over_end(), "the end is under the pointer");
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(end.0 - 20.0, end.1 - 20.0),
    });
    assert!(!guides.get_over_end(), "only within reach on screen");
    let start = ui.editor.inspect_guides()["guides"][0]["start"].clone();
    drag(
        &mut ui,
        (end.0 + 2.0, end.1),
        (-40.0, 0.0),
        Some("crop-zoom-3-guide"),
    );
    // The press grabbed the end rather than drawing a second guide (the
    // photo turns under it as the guide levels it).
    let after = ui.editor.inspect_guides();
    assert_eq!(after["guides"].as_array().map(Vec::len), Some(1), "{after}");
    assert_ne!(after["guides"][0]["start"], start);
    assert_eq!(zoom(&ui), 1.0);
    ui.press_key(Key::Escape);
    ui.press_key(Key::Escape);
    assert!(!crop.get_active());
    let _ = std::fs::remove_dir_all(&workspace);
}

fn ready_tiles(app: &AppWindow) -> Vec<LibraryTile> {
    app.global::<LibraryState>()
        .get_tiles()
        .iter()
        .filter(|tile| tile.shown && tile.has_image && tile.state == TileState::Ready)
        .collect()
}

fn selected_tile(app: &AppWindow) -> Option<i32> {
    app.global::<LibraryState>()
        .get_tiles()
        .iter()
        .find(|tile| tile.shown && tile.current)
        .map(|tile| tile.index)
}

#[test]
fn library_indexes_navigates_opens_develop_and_returns_by_id() {
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-library-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);

    // Headless there is no event loop to wake, so pump like the timer would.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        library.borrow_mut().drain();
        ui.render();
        if library.borrow().is_idle() && ready_tiles(&ui.app).len() == 3 {
            break;
        }
        assert!(Instant::now() < deadline, "indexing the fixtures timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
    ui.snapshot("library-1-grid");
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    assert!(state.get_active());
    assert!(state.get_has_source());
    assert_eq!(state.get_empty_label(), "");
    assert!(state.get_cell_width() > 0.0, "the grid saw its viewport");
    let ids: Vec<PhotoId> = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.id.clone())
        .collect();
    assert_eq!(ids.len(), 3);
    assert!(library.borrow().first_thumbnail_latency().is_some());

    // The first photo starts selected; the arrows, End and Home move it.
    assert_eq!(library.borrow().selected_id(), Some(&ids[0]));
    assert_eq!(selected_tile(&ui.app), Some(0));
    ui.press_key(Key::RightArrow);
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]));
    ui.press_key(Key::End);
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));
    ui.press_key(Key::Home);
    assert_eq!(library.borrow().selected_id(), Some(&ids[0]));
    ui.press_key(Key::RightArrow);
    ui.render();
    assert_eq!(selected_tile(&ui.app), Some(1));
    let chosen = ids[1].clone();
    let chosen_path = library.borrow().photos()[1].path.clone();

    // D develops the selected photo with its catalog edits (Enter opens
    // the Loupe, #190).
    ui.key('d');
    ui.render();
    assert!(!state.get_active(), "Develop is showing");
    assert_eq!(ui.editor.photo().as_deref(), Some(chosen_path.as_path()));
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&chosen));
    assert_eq!(ui.app.get_file_label(), chosen_path.display().to_string());
    ui.snapshot("library-2-develop");

    // Right and Left step through the grid's order (#52), keeping the
    // grid selection on the open photo. The stand-in shows at once: the
    // grid thumbnail until the embedded preview is decoded.
    ui.app
        .invoke_control_changed(ControlId::EXPOSURE.as_str().into(), 1.0);
    ui.app
        .invoke_control_released(ControlId::EXPOSURE.as_str().into());
    assert_eq!(ui.exposure(), 1.0);
    ui.press_key(Key::RightArrow);
    ui.render();
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[2]));
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));
    assert!(ui.app.get_standin_visible(), "a stand-in shows at once");
    assert_eq!(ui.exposure(), 0.0, "edits are per photo");
    assert_eq!(ui.steps(), (0, 0), "so is undo history");
    ui.snapshot("library-3-stepped");
    // Past the end nothing happens.
    ui.press_key(Key::RightArrow);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[2]));
    ui.press_key(Key::LeftArrow);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&chosen));
    assert_eq!(ui.exposure(), 1.0, "the edit came back with its photo");
    assert_eq!(ui.steps(), (1, 1));
    ui.press_key(Key::LeftArrow);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[0]));
    ui.press_key(Key::LeftArrow);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[0]));
    ui.press_key(Key::RightArrow);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&chosen));
    assert_eq!(library.borrow().selected_id(), Some(&chosen));

    // Esc returns to the grid with the selection kept by id.
    ui.press_key(Key::Escape);
    ui.render();
    assert!(state.get_active(), "the grid is back");
    assert_eq!(library.borrow().selected_id(), Some(&chosen));
    assert_eq!(selected_tile(&ui.app), Some(1));

    // So does G, and the grid keeps keyboard focus after the round trip.
    ui.press_key(Key::RightArrow);
    let last = ids[2].clone();
    assert_eq!(library.borrow().selected_id(), Some(&last));
    ui.key('d');
    assert!(!state.get_active());
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&last));
    ui.dispatch(WindowEvent::KeyPressed { text: "g".into() });
    ui.dispatch(WindowEvent::KeyReleased { text: "g".into() });
    assert!(state.get_active());
    assert_eq!(library.borrow().selected_id(), Some(&last));

    // A rescan replaces every row but keeps the selection by id.
    library.borrow_mut().open_folder(&fixtures).expect("rescan");
    let deadline = Instant::now() + Duration::from_secs(60);
    while !library.borrow().is_idle() || ready_tiles(&ui.app).len() != 3 {
        library.borrow_mut().drain();
        ui.render();
        assert!(Instant::now() < deadline, "rescan timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(library.borrow().selected_id(), Some(&last));
    assert_eq!(selected_tile(&ui.app), Some(2));
    ui.key('d');
    assert_eq!(
        ui.editor.photo().as_deref(),
        Some(library.borrow().photos()[2].path.as_path())
    );

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The fixtures folder of every format (#274, #275, #279): the Library
/// indexes all nine photos, the Z 50's two NEFs among them, each with its
/// camera and lens and a thumbnail (bar the iPhone ProRAW DNG, which embeds
/// no preview); the Canon EOS 10D CRW and the ProRAW DNG, Opens-tier files,
/// say "Camera not validated" in Info and the validated bodies (the Canon
/// CR2s among them) say nothing; D opens the 14-bit NEF in Develop.
#[test]
fn the_library_indexes_every_fixture_format_nefs_included() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace =
        std::env::temp_dir().join(format!("desktop-library-formats-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    // Every tile shows a picture: the ProRAW DNG, which has no embedded
    // preview, its developed look (#291).
    wait_for_grid(&mut ui, &library, 9);
    let photos: Vec<catalog_sqlite::LibraryPhoto> =
        library.borrow().photos().into_iter().cloned().collect();
    let formats: Vec<&str> = photos.iter().map(|photo| photo.format.as_str()).collect();
    let expected = [
        // The fixtures the grid shows, in order (format-list: ok).
        "dng", "crw", "cr2", "cr2", "raf", "raf", "nef", "nef", "pef",
    ];
    assert_eq!(formats, expected);
    let support = |index: usize| {
        library
            .borrow_mut()
            .select_ids(std::slice::from_ref(&photos[index].id), &photos[index].id);
        library.borrow_mut().drain();
        let info = library.borrow().info_report().expect("info");
        info["sections"][0]["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .find(|row| row["label"] == "Support")
            .map(|row| row["value"].clone())
    };
    for (index, photo) in photos.iter().enumerate() {
        // The Opens-tier fixtures (format-list: ok).
        let opens = matches!(photo.format.as_str(), "crw" | "dng");
        let expected = opens.then(|| serde_json::json!("Camera not validated"));
        assert_eq!(support(index), expected, "{}", photo.file_name);
        assert_eq!(
            photo.index_state,
            catalog_sqlite::IndexState::Indexed,
            "{}",
            photo.file_name
        );
        let embeds_preview = photo.format != "dng";
        assert_eq!(
            photo.thumbnail.is_some(),
            embeds_preview,
            "{}",
            photo.file_name
        );
        let (look, shown) = library.borrow().tile_look(photo);
        let expected = if embeds_preview {
            "embedded"
        } else {
            "developed"
        };
        assert_eq!((look, shown), (Some(expected), true), "{}", photo.file_name);
    }
    for photo in photos.iter().filter(|photo| photo.format == "nef") {
        assert_eq!(
            photo.index_state,
            catalog_sqlite::IndexState::Indexed,
            "{}",
            photo.file_name
        );
        let metadata = photo.metadata.as_ref().expect("metadata");
        assert_eq!(
            metadata.model.as_deref(),
            Some("Z 50"),
            "{}",
            photo.file_name
        );
        assert_eq!(
            metadata.lens.as_deref(),
            Some("Nikon Nikkor Z DX 16-50mm f/3.5-6.3 VR"),
            "{}",
            photo.file_name
        );
        assert!(photo.thumbnail.is_some(), "{}", photo.file_name);
    }
    let nef = photos
        .iter()
        .position(|photo| photo.file_name.contains("14bit"))
        .expect("the 14-bit NEF");
    ui.press_key(Key::Home);
    for _ in 0..nef {
        ui.press_key(Key::RightArrow);
    }
    ui.key('d');
    ui.render();
    assert_eq!(
        ui.editor.photo().as_deref(),
        Some(photos[nef].path.as_path())
    );

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

fn tile_at(app: &AppWindow, index: i32) -> LibraryTile {
    app.global::<LibraryState>()
        .get_tiles()
        .iter()
        .find(|tile| tile.shown && tile.index == index)
        .expect("tile on screen")
}

/// The three photos these checks were written around (two RAFs and the
/// PEF), hard-linked (or copied) into a folder of their own: the fixtures
/// folder also holds the Z 50's NEFs (#274), which the Library checks of
/// every format cover, and the checks' indices and counts stay as they
/// were. The folder is this process's own, like the other workspaces here,
/// so test binaries running at once never set up the same folder.
fn three_fixtures() -> PathBuf {
    static FOLDER: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    FOLDER
        .get_or_init(|| {
            const PREFIX: &str = "photo-workflow-three-fixtures-";
            let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
            let temp = std::env::temp_dir();
            // Earlier runs' folders: hard links, unless the copy fallback ran.
            let day = Duration::from_secs(24 * 60 * 60);
            for entry in std::fs::read_dir(&temp).into_iter().flatten().flatten() {
                let stale = entry.file_name().to_string_lossy().starts_with(PREFIX)
                    && entry
                        .metadata()
                        .and_then(|metadata| metadata.modified())
                        .is_ok_and(|modified| modified.elapsed().is_ok_and(|age| age > day));
                if stale {
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
            // Named like the fixtures folder, which some checks show.
            let folder = temp
                .join(format!("{PREFIX}{}", std::process::id()))
                .join("fixtures")
                .join("raw");
            std::fs::create_dir_all(&folder).expect("folder");
            for name in [
                "fujifilm-gfx-50r-iso100-compressed.raf",
                "fujifilm-x-pro2-iso500-compressed.raf",
                "pentax-k10d-iso100.pef",
            ] {
                place_fixture(&fixtures.join(name), &folder.join(name)).expect("fixture");
            }
            folder.canonicalize().expect("folder")
        })
        .clone()
}

/// Puts `source` at `dest` without ever writing through `dest`, which may
/// already be a hard link to `source`: copying onto it would truncate the
/// committed fixture. A hard link that is already there is kept; anything
/// else is replaced by a copy staged under a name of its own and renamed
/// into place.
fn place_fixture(source: &Path, dest: &Path) -> std::io::Result<()> {
    match std::fs::hard_link(source, dest) {
        Ok(()) => return Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            if same_file(source, dest)? {
                return Ok(());
            }
        }
        Err(_) => {}
    }
    let name = dest
        .file_name()
        .ok_or_else(|| std::io::Error::other("no file name"))?
        .to_string_lossy();
    let staging = dest.with_file_name(format!(".{name}.{}.partial", std::process::id()));
    let _ = std::fs::remove_file(&staging);
    std::fs::copy(source, &staging)?;
    std::fs::rename(&staging, dest)
}

#[cfg(unix)]
fn same_file(a: &Path, b: &Path) -> std::io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let (a, b) = (std::fs::metadata(a)?, std::fs::metadata(b)?);
    Ok(a.dev() == b.dev() && a.ino() == b.ino())
}

#[cfg(not(unix))]
fn same_file(_: &Path, _: &Path) -> std::io::Result<bool> {
    Ok(false)
}

#[test]
fn placing_a_fixture_never_writes_through_an_existing_link() {
    let workspace =
        std::env::temp_dir().join(format!("desktop-place-fixture-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(workspace.join("folder")).expect("workspace");
    let source = workspace.join("photo.raf");
    let dest = workspace.join("folder").join("photo.raf");
    std::fs::write(&source, b"committed fixture").expect("source");

    // The race of #276's review: another process linked it first.
    std::fs::hard_link(&source, &dest).expect("link");
    place_fixture(&source, &dest).expect("place over a link");
    assert_eq!(
        std::fs::read(&source).expect("source"),
        b"committed fixture"
    );
    assert_eq!(std::fs::read(&dest).expect("dest"), b"committed fixture");

    // A stale file of other contents is replaced, the source untouched.
    std::fs::remove_file(&dest).expect("unlink");
    std::fs::write(&dest, b"stale").expect("stale");
    place_fixture(&source, &dest).expect("place over a stale file");
    assert_eq!(
        std::fs::read(&source).expect("source"),
        b"committed fixture"
    );
    assert_eq!(std::fs::read(&dest).expect("dest"), b"committed fixture");

    // Placing again leaves no staging file behind.
    place_fixture(&source, &dest).expect("place again");
    assert_eq!(
        std::fs::read(&source).expect("source"),
        b"committed fixture"
    );
    let names: Vec<_> = std::fs::read_dir(workspace.join("folder"))
        .expect("folder")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(names, ["photo.raf"]);
    let _ = std::fs::remove_dir_all(&workspace);
}

fn wait_for_grid(ui: &mut Harness, library: &RefCell<LibraryController>, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        library.borrow_mut().drain();
        ui.render();
        if library.borrow().is_idle() && ready_tiles(&ui.app).len() == count {
            return;
        }
        assert!(Instant::now() < deadline, "indexing the fixtures timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn culling(flag: Flag, rating: u8, color_label: ColorLabel) -> Culling {
    Culling {
        flag,
        rating,
        color_label,
        reviewed: true,
    }
}

#[test]
fn culling_keys_badges_undo_auto_advance_and_relaunch() {
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-culling-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths.clone()),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let cull = app.global::<CullState>();
    let ids: Vec<PhotoId> = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.id.clone())
        .collect();
    let state_of = |index: usize| library.borrow().culling_of(&ids[index]).expect("culling");
    let unreviewed = Culling::default();
    assert_eq!(state_of(0), unreviewed);
    assert!(!cull.get_can_undo());

    // P, 3 and 6 pick, rate and label the selected photo, with badges.
    ui.key('p');
    ui.key('3');
    ui.key('6');
    ui.render();
    assert_eq!(state_of(0), culling(Flag::Picked, 3, ColorLabel::Red));
    let tile = tile_at(&ui.app, 0);
    assert_eq!((tile.flag, tile.rating, tile.label), (1, 3, 1));
    assert!(cull.get_can_undo());
    assert_eq!(cull.get_undo_label(), "Undo Red Label");
    // The same label key again clears it; 0 clears the stars.
    ui.key('6');
    assert_eq!(state_of(0).color_label, ColorLabel::None);
    ui.key('0');
    assert_eq!(state_of(0).rating, 0);
    ui.key('3');
    ui.key('6');
    ui.snapshot("culling-1-badges");

    // Shift-Right extends the selection; X rejects both as one step that
    // Cmd-Z undoes and Cmd-Shift-Z redoes.
    ui.shortcut(&[Key::Shift], Key::RightArrow.into());
    assert_eq!(library.borrow().selection_ids(), ids[..2].to_vec());
    let status = || app.global::<LibraryState>().get_status_label();
    assert!(status().contains("2 photos selected"), "{}", status());
    ui.key('x');
    assert_eq!(state_of(0).flag, Flag::Rejected);
    assert_eq!(state_of(1).flag, Flag::Rejected);
    assert_eq!(state_of(0).rating, 3, "only the flag changes");
    assert_eq!(cull.get_undo_label(), "Undo Reject (2 Photos)");
    ui.render();
    ui.snapshot("culling-2-rejected-pair");
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(state_of(0), culling(Flag::Picked, 3, ColorLabel::Red));
    assert_eq!(state_of(1), unreviewed, "undo restores never-reviewed");
    ui.shortcut(&[Key::Control, Key::Shift], 'z');
    assert_eq!(state_of(1).flag, Flag::Rejected);
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(state_of(1), unreviewed);
    assert_eq!(
        library.borrow().selection_ids().len(),
        2,
        "undo keeps the selection"
    );

    // Esc collapses the selection to the current photo.
    ui.press_key(Key::Escape);
    assert!(
        app.global::<LibraryState>().get_active(),
        "Esc stays in the grid"
    );
    assert_eq!(library.borrow().selection_ids(), vec![ids[1].clone()]);

    // Auto-advance (the Photo menu toggle) moves on after each rating, as
    // Shift with a flag letter does once.
    cull.set_auto_advance(true);
    ui.key('5');
    assert_eq!(state_of(1).rating, 5);
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));
    cull.set_auto_advance(false);
    ui.press_key(Key::Home);
    ui.shortcut(&[Key::Shift], 'U');
    assert_eq!(state_of(0).flag, Flag::Unflagged);
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]));
    ui.key('u');
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]), "no advance");

    // In Develop the keys cull the open photo, and the filmstrip badge
    // follows it. Develop has no culling chip (#190): a toast says what the
    // key did.
    ui.key('d');
    ui.render();
    assert!(!app.global::<LibraryState>().get_active());
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[1]));
    ui.key('2');
    ui.key('8');
    ui.key('p');
    assert_eq!(state_of(1), culling(Flag::Picked, 2, ColorLabel::Green));
    let info = cull.get_develop();
    assert!(info.available);
    assert_eq!((info.flag, info.rating, info.label), (1, 2, 3));
    assert!(cull.get_toast_visible());
    assert_eq!(cull.get_toast(), "Pick");
    ui.render();
    let toast =
        crate::control::widgets::find(&ui.app, "develop.cull_toast").expect("the toast shows");
    assert_eq!(toast.label.as_deref(), Some("Pick"));
    ui.snapshot("culling-3-develop");
    // Photo ▸ Undo (Alt-Cmd-Z) undoes culling in Develop too.
    ui.shortcut(&[Key::Control, Key::Alt], 'z');
    assert_eq!(state_of(1).flag, Flag::Unflagged);
    assert_eq!(cull.get_develop().flag, 0);
    // Shift-X rejects and opens the next photo of the sequence.
    ui.shortcut(&[Key::Shift], 'X');
    assert_eq!(state_of(1).flag, Flag::Rejected);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[2]));
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));
    let info = cull.get_develop();
    assert!(info.available, "the badge shows the new photo");
    assert_eq!((info.flag, info.rating, info.label), (0, 0, 0));
    ui.press_key(Key::Escape);
    assert!(app.global::<LibraryState>().get_active());
    ui.render();
    assert_eq!(tile_at(&ui.app, 1).flag, -1);
    assert_eq!(selected_tile(&ui.app), Some(2));

    let expected: Vec<Culling> = (0..3).map(state_of).collect();
    assert_eq!(
        expected,
        vec![
            culling(Flag::Unflagged, 3, ColorLabel::Red),
            culling(Flag::Rejected, 2, ColorLabel::Green),
            unreviewed,
        ]
    );

    // A relaunch reads the same culling back from the catalog.
    library.borrow_mut().shutdown();
    drop(library);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("reopen");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let reopened: Vec<Culling> = ids
        .iter()
        .map(|id| library.borrow().culling_of(id).expect("culling"))
        .collect();
    assert_eq!(reopened, expected);
    assert!(
        !app.global::<CullState>().get_can_undo(),
        "history is per session"
    );
    let tile = tile_at(&ui.app, 1);
    assert_eq!((tile.flag, tile.rating, tile.label), (-1, 2, 3));

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn copy_paste_sync_before_after_and_grouped_undo() {
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-settings-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    settings_sync::install(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let sync = app.global::<SettingsSync>();
    let cull = app.global::<CullState>();
    let ids = grid_ids(&library);
    let stored = |index: usize| {
        catalog_sqlite::EditCatalog::open(&catalog)
            .expect("catalog")
            .load(&ids[index])
            .expect("load")
            .committed()
            .clone()
    };
    let exposure_of = |index: usize| stored(index).adjustments.light.exposure_ev;
    let turns_of = |index: usize| stored(index).adjustments.geometry.quarter_turns;
    let develop = |ui: &Harness| {
        // Never rendered on a GPU, so nothing opens: enable the controls.
        ui.app.set_controls_enabled(true);
        ui.app.set_loading(false);
        ui.app.invoke_focus_current();
    };
    // Thumbnails are framed like the photo (#87): photo 0 is landscape
    // until it is turned.
    let whole = wait_for_thumbnail(&mut ui, &library, 0, None);
    assert!(whole.0 > whole.1, "{whole:?}");
    let turned = (whole.1, whole.0);

    // Develop photo 0: +1.5 EV and a quarter turn.
    ui.press_key(Key::Home);
    ui.key('d');
    develop(&ui);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[0]));
    let exposure = ControlId::EXPOSURE.as_str();
    app.invoke_control_changed(exposure.into(), 1.5);
    app.invoke_control_released(exposure.into());
    app.global::<CropState>().invoke_rotate(true);
    assert_eq!((exposure_of(0), turns_of(0)), (1.5, 1));

    // \ shows the as-shot look and records nothing; an edit ends it.
    ui.key('\\');
    assert!(sync.get_showing_before());
    assert_eq!(ui.steps(), (2, 2));
    ui.render();
    ui.snapshot("settings-1-before");
    ui.key('\\');
    assert!(!sync.get_showing_before());
    ui.key('\\');
    app.invoke_control_changed(exposure.into(), 1.0);
    assert!(!sync.get_showing_before(), "editing shows the edit");
    app.invoke_control_changed(exposure.into(), 1.5);
    app.invoke_control_released(exposure.into());
    assert_eq!(ui.steps(), (2, 2), "the drag ended where it began");

    // Cmd-Shift-C: the checklist has every section, crop off; Return
    // copies.
    ui.shortcut(&[Key::Control, Key::Shift], 'c');
    assert!(sync.get_dialog_open());
    assert!(!sync.get_can_paste());
    let groups: Vec<_> = sync
        .get_groups()
        .iter()
        .map(|group| (group.id.to_string(), group.checked))
        .collect();
    assert_eq!(
        groups,
        develop_settings::Section::ALL
            .iter()
            .map(|section| (section.id().to_owned(), section.copied_by_default()))
            .collect::<Vec<_>>()
    );
    ui.render();
    ui.snapshot("settings-2-copy-dialog");
    ui.press_key(Key::Return);
    assert!(!sync.get_dialog_open());
    assert!(sync.get_can_paste());

    // In Develop, Cmd-Shift-V pastes onto the open photo only: one step of
    // its history, undone with Cmd-Z.
    ui.press_key(Key::RightArrow);
    develop(&ui);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[1]));
    ui.shortcut(&[Key::Control, Key::Shift], 'v');
    assert_eq!(ui.exposure(), 1.5);
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(exposure_of(1), 1.5);
    assert_eq!(turns_of(1), 0, "crop & rotate was not copied");
    assert!(!cull.get_can_undo(), "not a Library step");
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(exposure_of(1), 0.0);

    // In the Library, a paste onto the selection is one undo step; the
    // photo open in Develop reloads.
    let decoded = crate::edits::PhotoWhiteBalance {
        as_shot: image_domain::TemperatureTint {
            temperature_k: 4321.0,
            tint: 7.0,
        },
        auto: None,
    };
    ui.editor
        .edits
        .borrow_mut()
        .set_photo_white_balance(Some(decoded));
    ui.press_key(Key::Escape);
    assert!(app.global::<LibraryState>().get_active());
    wait_for_thumbnail(&mut ui, &library, 0, Some(turned));
    let (standin, developed) = library.borrow_mut().thumbnail(&ids[0]).expect("stand-in");
    assert_eq!(
        (standin.size().width, standin.size().height),
        turned,
        "Develop's stand-in is the framed thumbnail"
    );
    assert!(developed, "and shows the edit (#108)");
    ui.shortcut(&[Key::Control], 'a');
    assert_eq!(library.borrow().selection_ids().len(), 3);
    ui.shortcut(&[Key::Control, Key::Shift], 'v');
    assert_eq!((exposure_of(1), exposure_of(2)), (1.5, 1.5));
    assert_eq!(
        ui.editor.edits.borrow().photo_white_balance(),
        Some(decoded),
        "the reloaded photo keeps its decoded white balance"
    );
    assert_eq!(turns_of(0), 1, "photo 0 already matched and kept its turn");
    assert_eq!(cull.get_undo_label(), "Undo Paste Settings (2 Photos)");
    assert_eq!(ui.exposure(), 1.5, "the open photo reloaded");
    assert_eq!(ui.steps(), (1, 1));
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!((exposure_of(1), exposure_of(2)), (0.0, 0.0));
    assert_eq!(ui.exposure(), 0.0);
    assert_eq!(cull.get_redo_label(), "Redo Paste Settings (2 Photos)");
    ui.shortcut(&[Key::Control, Key::Shift], 'z');
    assert_eq!((exposure_of(1), exposure_of(2)), (1.5, 1.5));
    assert_eq!(ui.exposure(), 1.5);

    // Sync: the current photo (1) to the rest of the selection, with
    // Crop & Rotate opted in. Only photo 0 differs.
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]));
    ui.shortcut(&[Key::Control, Key::Shift], 's');
    assert!(sync.get_dialog_open());
    assert_eq!(sync.get_confirm_label(), "Synchronize");
    let geometry = develop_settings::Section::ALL
        .iter()
        .position(|section| *section == develop_settings::Section::Geometry)
        .expect("geometry");
    sync.invoke_toggle_group(geometry as i32);
    ui.render();
    ui.snapshot("settings-3-sync-dialog");
    sync.invoke_confirm();
    assert!(!sync.get_dialog_open());
    assert_eq!((exposure_of(0), turns_of(0)), (1.5, 0));
    wait_for_thumbnail(&mut ui, &library, 0, Some(whole));
    assert_eq!(cull.get_undo_label(), "Undo Sync Settings");
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(turns_of(0), 1);
    wait_for_thumbnail(&mut ui, &library, 0, Some(turned));
    // Photo 0's own history has the synced step to redo.
    let document = catalog_sqlite::EditCatalog::open(&catalog)
        .expect("catalog")
        .load(&ids[0])
        .expect("load");
    assert_eq!(document.history().redo_label(), Some("Sync Settings"));

    // Shift-Cmd-R resets every selected photo to a never-edited photo's
    // settings as one Library step (#118); undo restores them.
    let never_edited = develop_settings::DevelopSettings::default();
    let edited: Vec<_> = (0..3).map(stored).collect();
    assert!(edited.iter().all(|settings| *settings != never_edited));
    assert_eq!(library.borrow().selection_ids().len(), 3);
    ui.shortcut(&[Key::Control, Key::Shift], 'r');
    for index in 0..3 {
        assert_eq!(stored(index), never_edited, "photo {index}");
    }
    assert_eq!(cull.get_undo_label(), "Undo Reset All (3 Photos)");
    wait_for_thumbnail(&mut ui, &library, 0, Some(whole));
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!((0..3).map(stored).collect::<Vec<_>>(), edited);

    // In Develop it resets the open photo as one step of its history.
    ui.key('d');
    develop(&ui);
    let open = ui.editor.edits.borrow().photo_id().cloned().expect("open");
    let index = ids.iter().position(|id| *id == open).expect("in the grid");
    let (cursor, _) = ui.steps();
    let library_step = cull.get_undo_label();
    ui.shortcut(&[Key::Control, Key::Shift], 'r');
    assert_eq!(stored(index), never_edited);
    assert_eq!(ui.steps(), (cursor + 1, cursor + 1));
    assert_eq!(ui.editor.edits.borrow().undo_label(), Some("Reset All"));
    assert_eq!(cull.get_undo_label(), library_step, "not a Library step");
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(stored(index), edited[index]);
    ui.shortcut(&[Key::Control, Key::Shift], 'z');
    assert_eq!(stored(index), never_edited, "redo resets again");

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Photo ▸ Reset Geometry of Selection (#169) resets the framing of
/// every selected photo whose framing is not as shot as one Library step,
/// keeping their turns and every other setting; undo restores them.
#[test]
fn reset_geometry_of_the_library_selection_is_one_library_step() {
    use image_domain::{CropRect, Geometry};
    let fixtures = three_fixtures();
    let workspace = std::env::temp_dir().join(format!(
        "desktop-reset-geometry-library-check-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    settings_sync::install(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let cull = app.global::<CullState>();
    let ids = grid_ids(&library);
    let stored = |index: usize| {
        catalog_sqlite::EditCatalog::open(&catalog)
            .expect("catalog")
            .load(&ids[index])
            .expect("load")
            .committed()
            .clone()
    };

    // Photos 0 and 1 are framed and turned; photo 2 only has exposure.
    {
        let mut edits = catalog_sqlite::EditCatalog::open(&catalog).expect("catalog");
        let exposure = develop_settings::control(ControlId::EXPOSURE.as_str()).expect("exposure");
        for (index, id) in ids.iter().enumerate() {
            let mut document = edits.load(id).expect("load");
            document.preview(exposure, 0.5).expect("exposure");
            document.commit_control(exposure);
            if index < 2 {
                document
                    .preview_geometry(Geometry {
                        crop: Some(CropRect::new(0.1, 0.1, 0.6, 0.6)),
                        straighten_degrees: -2.0,
                        quarter_turns: 1,
                        perspective_vertical: -15.0,
                        distortion: 10.0,
                        profile_corrections: false,
                        ..Geometry::default()
                    })
                    .expect("geometry");
                document.commit("Crop");
            }
            edits.save(id, &document).expect("save");
        }
    }
    let edited: Vec<_> = (0..3).map(stored).collect();
    ui.shortcut(&[Key::Control], 'a');
    assert_eq!(library.borrow().selection_ids().len(), 3);
    assert!(ui.editor.commands.is_enabled("develop.reset_geometry"));
    let (at, _) = menu_item(&mut ui, "Photo", "Reset Geometry of Selection");
    ui.click(at.x, at.y);
    ui.render();
    for (index, before) in edited.iter().enumerate() {
        let settings = stored(index);
        assert_eq!(
            settings.adjustments.geometry,
            Geometry {
                quarter_turns: before.adjustments.geometry.quarter_turns,
                ..Geometry::default()
            },
            "photo {index}"
        );
        assert_eq!(settings.adjustments.light, before.adjustments.light);
    }
    assert_eq!(stored(2), edited[2], "photo 2 was left alone");
    assert_eq!(
        cull.get_undo_label(),
        "Undo Reset Geometry (2 Photos)",
        "one Library step"
    );
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!((0..3).map(stored).collect::<Vec<_>>(), edited);
    ui.shortcut(&[Key::Control, Key::Shift], 'z');
    assert!(
        (0..2).all(|index| stored(index).adjustments.geometry.crop.is_none()),
        "redo resets again"
    );

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Developed thumbnails (#108): an edit in Develop, a paste onto the
/// selection, its undo and redo, and Reset All each change the grid's
/// thumbnails; an edited one matches render-core's exact render at the same
/// size, and an unedited one is the embedded thumbnail, byte for byte.
#[test]
fn developed_thumbnails_follow_edits_paste_undo_and_reset() {
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-developed-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let developed_dir = workspace.join("cache/thumbnails/developed");

    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    settings_sync::install(&ui.app, &library, &ui.editor);
    let opened = Instant::now();
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let unedited_after = opened.elapsed();
    let app = ui.app.clone_strong();
    let ids = grid_ids(&library);
    let stored = |index: usize| {
        catalog_sqlite::EditCatalog::open(&catalog)
            .expect("catalog")
            .load(&ids[index])
            .expect("load")
            .committed()
            .clone()
    };
    let unedited: Vec<_> = (0..3).map(|index| tile_pixels(&app, index)).collect();
    assert_eq!(library.borrow().developed_count(), 0, "nothing developed");
    assert!(!developed_dir.exists());
    eprintln!(
        "developed thumbnails: 3 unedited thumbnails in {} ms",
        unedited_after.as_millis()
    );

    // A strong edit in Develop: warm white balance, +1 EV, saturation
    // -100 (black and white).
    ui.press_key(Key::Home);
    ui.key('d');
    ui.app.set_controls_enabled(true);
    ui.app.set_loading(false);
    ui.app.invoke_focus_current();
    for (control, value) in [
        (ControlId::TEMPERATURE, 8000.0),
        (ControlId::EXPOSURE, 1.0),
        (ControlId::SATURATION, -100.0),
    ] {
        app.invoke_control_changed(control.as_str().into(), value);
        app.invoke_control_released(control.as_str().into());
    }
    let edit = stored(0);
    assert_eq!(edit.adjustments.color.saturation, -100.0);
    assert!(library_index::shows_develop_edits(&edit));
    ui.press_key(Key::Escape);
    assert!(app.global::<LibraryState>().get_active());
    wait_for(&mut ui, &library, "photo 0 developed", |ui, library| {
        library.developed_count() >= 1 && tile_pixels(&ui.app, 0) != unedited[0]
    });
    let (size, developed) = tile_pixels(&app, 0);
    let grey = developed
        .chunks_exact(4)
        .map(|pixel| u32::from(pixel[0].abs_diff(pixel[1]).max(pixel[1].abs_diff(pixel[2]))))
        .sum::<u32>() as f64
        / f64::from(size.0 * size.1);
    assert!(grey < 2.0, "saturation -100 is grey: {grey}");
    let (standin, standin_developed) = library.borrow_mut().thumbnail(&ids[0]).expect("stand-in");
    assert!(standin_developed);
    assert_eq!((standin.size().width, standin.size().height), size);

    // It is the exact render (a downscaled export), within the JPEG and
    // binned source's tolerance.
    let photo_path = library.borrow().photos()[0].path.clone();
    let exact = render_core::render(
        &photo_path,
        &render_core::RenderRequest {
            long_edge: Some(library_index::THUMBNAIL_LONG_EDGE),
            ..render_core::RenderRequest::for_settings(&edit).expect("valid")
        },
    )
    .expect("exact render");
    let exact_size = (exact.dimensions.width(), exact.dimensions.height());
    assert!(
        exact_size.0.abs_diff(size.0) <= 1 && exact_size.1.abs_diff(size.1) <= 1,
        "{exact_size:?} vs {size:?}"
    );
    let (mean, max) = coarse_difference(&developed, size, &exact.rgb, exact_size);
    eprintln!("developed thumbnails: vs the exact render: mean {mean:.2}, max {max:.2}");
    assert!(mean < 2.0 && max < 12.0, "mean {mean}, max {max}");
    let (_, embedded) = &unedited[0];
    let (mean, _) = coarse_difference(developed.as_slice(), size, embedded, unedited[0].0);
    assert!(mean > 10.0, "the edit shows: {mean}");

    // Paste it onto every photo: each is developed, in the background.
    ui.shortcut(&[Key::Control, Key::Shift], 'c');
    ui.press_key(Key::Return);
    ui.shortcut(&[Key::Control], 'a');
    let pasted = Instant::now();
    ui.shortcut(&[Key::Control, Key::Shift], 'v');
    let paste_returned = pasted.elapsed();
    wait_for(&mut ui, &library, "the paste developed", |ui, library| {
        library.is_idle()
            && (1..3).all(|index| tile_pixels(&ui.app, index) != unedited[index as usize])
    });
    eprintln!(
        "developed thumbnails: paste onto 2 photos returned in {} ms; thumbnails updated after {} ms",
        paste_returned.as_millis(),
        pasted.elapsed().as_millis()
    );
    assert_eq!(library.borrow().developed_count(), 3);
    let after_paste: Vec<_> = (0..3).map(|index| tile_pixels(&app, index)).collect();

    // Undo brings back the embedded thumbnails, byte for byte; redo the
    // developed ones, rendered once.
    ui.shortcut(&[Key::Control], 'z');
    wait_for(&mut ui, &library, "the undo", |ui, _| {
        (1..3).all(|index| tile_pixels(&ui.app, index) == unedited[index as usize])
    });
    assert_eq!(
        tile_pixels(&app, 0),
        after_paste[0],
        "photo 0 kept its edit"
    );
    ui.shortcut(&[Key::Control, Key::Shift], 'z');
    wait_for(&mut ui, &library, "the redo", |ui, _| {
        (0..3).all(|index| tile_pixels(&ui.app, index) == after_paste[index as usize])
    });
    assert_eq!(
        library.borrow().developed_count(),
        3,
        "nothing rendered again"
    );

    // A new controller (a relaunch) reads them from the cache.
    library.borrow_mut().shutdown();
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    settings_sync::install(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for(&mut ui, &library, "the cached thumbnails", |ui, library| {
        library.is_idle()
            && (0..3).all(|index| tile_pixels(&ui.app, index) == after_paste[index as usize])
    });
    assert_eq!(library.borrow().developed_count(), 0, "read from the cache");
    let cached = std::fs::read_dir(&developed_dir)
        .map(|shards| shards.count())
        .unwrap_or_default();
    assert!(cached > 0);

    // Reset All: every photo is unedited again, byte for byte.
    ui.shortcut(&[Key::Control], 'a');
    ui.shortcut(&[Key::Control, Key::Shift], 'r');
    wait_for(&mut ui, &library, "Reset All", |ui, _| {
        (0..3).all(|index| tile_pixels(&ui.app, index) == unedited[index as usize])
    });

    // A keystone alone is the framed embedded thumbnail (#87), not
    // developed.
    let mut keystone = develop_settings::Adjustments::default();
    keystone.geometry.perspective_vertical = -40.0;
    let transfer =
        develop_settings::SettingsTransfer::new(keystone, [develop_settings::Section::Geometry]);
    library
        .borrow_mut()
        .paste_settings(&ids[..1], &transfer, "Paste Settings")
        .expect("paste");
    wait_for(&mut ui, &library, "the keystone", |ui, library| {
        library.is_idle() && tile_pixels(&ui.app, 0) != unedited[0]
    });
    assert_eq!(
        library.borrow().developed_count(),
        0,
        "framed, not developed"
    );

    // Sharpening alone (#127) is a develop edit: the thumbnail is developed.
    let before_sharpen = tile_pixels(&app, 1);
    let mut sharpen = develop_settings::Adjustments::default();
    sharpen.detail.sharpen_amount = 100.0;
    let transfer =
        develop_settings::SettingsTransfer::new(sharpen, [develop_settings::Section::Detail]);
    library
        .borrow_mut()
        .paste_settings(&ids[1..2], &transfer, "Paste Settings")
        .expect("paste");
    wait_for(&mut ui, &library, "the sharpening", |_, library| {
        library.is_idle() && library.developed_count() == 1
    });
    assert_ne!(tile_pixels(&app, 1), before_sharpen, "sharpened");
    assert!(
        library
            .borrow_mut()
            .thumbnail(&ids[1])
            .expect("thumbnail")
            .1
    );

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Grid tile `index`'s size and RGBA pixels (empty without an image).
fn tile_pixels(app: &AppWindow, index: i32) -> ((u32, u32), Vec<u8>) {
    let tile = tile_at(app, index);
    let Some(buffer) = tile.image.to_rgba8().filter(|_| tile.has_image) else {
        return ((0, 0), Vec::new());
    };
    (
        (buffer.width(), buffer.height()),
        buffer.as_bytes().to_vec(),
    )
}

/// Drains and renders until `done`, failing after a minute.
fn wait_for(
    ui: &mut Harness,
    library: &RefCell<LibraryController>,
    what: &str,
    done: impl Fn(&Harness, &LibraryController) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        library.borrow_mut().drain();
        ui.render();
        if done(ui, &library.borrow()) {
            return;
        }
        assert!(Instant::now() < deadline, "{what} timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The mean and largest difference of 16 × 16 cell averages of two images
/// (RGBA or RGB, of about the same size), per channel in 8-bit steps.
fn coarse_difference(a: &[u8], a_size: (u32, u32), b: &[u8], b_size: (u32, u32)) -> (f64, f64) {
    const CELLS: u32 = 16;
    let cells = |pixels: &[u8], (width, height): (u32, u32)| {
        let channels = pixels.len() / (width * height) as usize;
        let mut sums = vec![[0.0_f64; 4]; (CELLS * CELLS) as usize];
        for y in 0..height {
            for x in 0..width {
                let cell = ((y * CELLS / height) * CELLS + x * CELLS / width) as usize;
                let at = (y * width + x) as usize * channels;
                for channel in 0..3 {
                    sums[cell][channel] += f64::from(pixels[at + channel]);
                }
                sums[cell][3] += 1.0;
            }
        }
        sums.into_iter()
            .map(|sum| [sum[0] / sum[3], sum[1] / sum[3], sum[2] / sum[3]])
            .collect::<Vec<_>>()
    };
    let (a, b) = (cells(a, a_size), cells(b, b_size));
    let differences: Vec<f64> = a
        .iter()
        .zip(&b)
        .flat_map(|(a, b)| (0..3).map(move |channel| (a[channel] - b[channel]).abs()))
        .collect();
    let mean = differences.iter().sum::<f64>() / differences.len() as f64;
    (mean, differences.into_iter().fold(0.0, f64::max))
}

/// Waits until grid tile `index` shows a thumbnail (of `size`, when given)
/// and returns its size.
fn wait_for_thumbnail(
    ui: &mut Harness,
    library: &RefCell<LibraryController>,
    index: i32,
    size: Option<(u32, u32)>,
) -> (u32, u32) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        library.borrow_mut().drain();
        ui.render();
        let tile = tile_at(&ui.app, index);
        let shown = (tile.image.size().width, tile.image.size().height);
        if tile.has_image && size.is_none_or(|size| size == shown) {
            return shown;
        }
        assert!(
            Instant::now() < deadline,
            "thumbnail {index} is {shown:?}, not {size:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn grid_ids(library: &RefCell<LibraryController>) -> Vec<PhotoId> {
    library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.id.clone())
        .collect()
}

fn strip_tiles(app: &AppWindow) -> Vec<FilmstripTile> {
    let mut tiles: Vec<FilmstripTile> = app
        .global::<FilmstripState>()
        .get_tiles()
        .iter()
        .filter(|tile| tile.shown)
        .collect();
    tiles.sort_by_key(|tile| tile.index);
    tiles
}

/// `count` indexed photos with a spread of culling, without files.
fn synthetic_photos(folder: &Path, count: usize) -> Vec<catalog_sqlite::LibraryPhoto> {
    let flags = [Flag::Unflagged, Flag::Picked, Flag::Rejected];
    (0..count)
        .map(|index| {
            let file_name = format!("IMG_{index:05}.RAF");
            catalog_sqlite::LibraryPhoto {
                id: PhotoId::from_catalog(format!("synthetic-{index}")),
                path: folder.join(&file_name),
                file_name,
                format: "raf".to_owned(),
                volume: catalog_sqlite::VolumeId::from_catalog(1),
                availability: catalog_sqlite::Availability::Online,
                missing_when_scanned: false,
                index_state: catalog_sqlite::IndexState::Indexed,
                index_message: None,
                identity: None,
                fingerprint: None,
                metadata: None,
                thumbnail: None,
                preview: None,
                culling: Culling {
                    flag: flags[index % 3],
                    rating: (index % 6) as u8,
                    color_label: ColorLabel::ALL[index % 5],
                    reviewed: index % 7 != 0,
                },
                has_develop_state: false,
                descriptive: None,
                keywords: Default::default(),
            }
        })
        .collect()
}

#[test]
fn filter_bar_filmstrip_and_filtered_sequence() {
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-filter-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(workspace.join("empty")).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    let strip = app.global::<FilmstripState>();
    let ids = grid_ids(&library);
    // As the chips and View > Filter do.
    let commands = app.global::<Commands>();
    let filter = |params: &str| commands.invoke_run("library.filter".into(), params.into());
    let status = || state.get_status_label().to_string();
    assert!(!state.get_filter().active);

    // Photo 0 picked, 3 stars, red; photo 1 rejected; photo 2 untouched.
    ui.key('p');
    ui.key('3');
    ui.key('6');
    ui.press_key(Key::RightArrow);
    ui.key('x');
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]));

    // Picked only: the current photo (rejected) gives way to the shown one.
    filter(r#"{"flag":"pick"}"#);
    ui.render();
    let bar = state.get_filter();
    assert!(bar.active && bar.picked && !bar.rejected);
    assert_eq!(grid_ids(&library), vec![ids[0].clone()]);
    assert!(status().contains("1 of 3 photos"), "{}", status());
    assert_eq!(library.borrow().selected_id(), Some(&ids[0]));
    assert_eq!(selected_tile(&ui.app), Some(0));
    assert_eq!(ready_tiles(&ui.app).len(), 1);
    ui.snapshot("filter-1-picked");
    // Flags combine with OR: picked or unflagged; the arrows stay inside.
    filter(r#"{"flag":"unflagged"}"#);
    assert_eq!(grid_ids(&library), vec![ids[0].clone(), ids[2].clone()]);
    ui.press_key(Key::RightArrow);
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));
    ui.press_key(Key::RightArrow);
    assert_eq!(
        library.borrow().selected_id(),
        Some(&ids[2]),
        "end of the set"
    );
    let sequence = library.borrow().sequence();
    assert_eq!(sequence.len(), 2);
    assert_eq!(sequence.get(1).map(|entry| &entry.id), Some(&ids[2]));
    // Groups combine with AND: also 3 stars or more, then red.
    filter(r#"{"rating":3}"#);
    assert_eq!(state.get_filter().min_rating, 3);
    assert_eq!(grid_ids(&library), vec![ids[0].clone()]);
    filter(r#"{"label":"red"}"#);
    assert!(state.get_filter().red);
    assert_eq!(grid_ids(&library), vec![ids[0].clone()]);
    // The same star again clears the minimum; Clear clears everything.
    filter(r#"{"rating":3}"#);
    assert_eq!(state.get_filter().min_rating, 0);
    filter(r#"{"clear":true}"#);
    assert!(!state.get_filter().active);
    assert_eq!(grid_ids(&library), ids);
    assert!(status().contains("3 photos"), "{}", status());
    filter(r#"{"unreviewed":true}"#);
    assert_eq!(grid_ids(&library), vec![ids[2].clone()]);

    // Culling the last shown photo out of the filter empties the grid,
    // with a way back.
    ui.key('u');
    ui.render();
    assert!(grid_ids(&library).is_empty());
    assert_eq!(state.get_empty_label(), "No photos match the filter");
    assert!(status().contains("0 of 3 photos"), "{}", status());
    ui.snapshot("filter-2-empty");
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(grid_ids(&library), vec![ids[2].clone()]);
    assert_eq!(state.get_empty_label(), "");

    // Rejected or unflagged: picking the current photo removes it and the
    // next shown photo becomes current.
    filter(r#"{"clear":true}"#);
    filter(r#"{"flag":"reject"}"#);
    filter(r#"{"flag":"unflagged"}"#);
    assert_eq!(grid_ids(&library), vec![ids[1].clone(), ids[2].clone()]);
    ui.press_key(Key::Home);
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]));
    ui.key('p');
    assert_eq!(grid_ids(&library), vec![ids[2].clone()]);
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(grid_ids(&library), vec![ids[1].clone(), ids[2].clone()]);

    // The filter is kept per folder for the session.
    let rejected_or_unflagged = library.borrow().filter().clone();
    library
        .borrow_mut()
        .open_folder(&workspace.join("empty"))
        .expect("open empty");
    assert!(library.borrow().filter().is_empty());
    assert!(!state.get_filter().active);
    library.borrow_mut().open_folder(&fixtures).expect("reopen");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 2);
    assert_eq!(library.borrow().filter(), &rejected_or_unflagged);
    assert!(state.get_filter().rejected && state.get_filter().unflagged);
    assert_eq!(grid_ids(&library), vec![ids[1].clone(), ids[2].clone()]);

    // Develop's filmstrip shows the same sequence and highlights the open
    // photo.
    ui.press_key(Key::Home);
    ui.key('d');
    ui.render();
    assert!(!state.get_active());
    assert!(strip.get_shown());
    let tiles = strip_tiles(&ui.app);
    assert_eq!(tiles.len(), 2, "one tile per photo of the sequence");
    assert!(tiles[0].current && !tiles[1].current);
    assert_eq!((tiles[0].flag, tiles[0].rating), (-1, 0));
    assert!(tiles[0].dimmed, "rejected photos are dimmed");
    assert_eq!(strip.get_label(), "1 of 2 · filtered");
    assert!(strip.get_content_width() > 2.0 * 56.0);
    ui.snapshot("filter-3-filmstrip");
    // A click on a strip tile opens that photo, as Enter would.
    let (x, y) = (
        tiles[1].x + 28.0,
        HEIGHT as f32 - FILMSTRIP_TILE_FROM_BOTTOM,
    );
    ui.click(x, y);
    ui.render();
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[2]));
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));
    assert_eq!(strip.get_label(), "2 of 2 · filtered");
    assert!(strip_tiles(&ui.app)[1].current);
    // Picking the open photo takes it out of the sequence but keeps it
    // open; Right steps on from where it would sit.
    strip.invoke_clicked(0);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[1]));
    ui.key('p');
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[1]));
    let tiles = strip_tiles(&ui.app);
    assert_eq!(tiles.len(), 1);
    assert!(!tiles[0].current);
    assert_eq!(strip.get_label(), "1 photo · filtered");
    ui.press_key(Key::RightArrow);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[2]));
    ui.shortcut(&[Key::Control, Key::Alt], 'z');
    assert_eq!(strip_tiles(&ui.app).len(), 2);
    // Auto-advance under a filter: picking the open photo moves on even
    // though it leaves the sequence.
    strip.invoke_clicked(0);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[1]));
    ui.shortcut(&[Key::Shift], 'P');
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[2]));
    assert_eq!(strip_tiles(&ui.app).len(), 1);
    // View > Show Filmstrip hides it.
    strip.set_shown(false);
    ui.render();
    ui.snapshot("filter-4-no-filmstrip");
    strip.set_shown(true);
    ui.press_key(Key::Escape);
    assert!(state.get_active());
    assert_eq!(selected_tile(&ui.app), Some(0));

    // 1,000 photos filter well within the 100 ms budget.
    let many = workspace.join("many");
    library
        .borrow_mut()
        .load_rows(&many, synthetic_photos(&many, 1_000));
    let filters = [
        r#"{"flag":"pick"}"#,
        r#"{"rating":2}"#,
        r#"{"label":"green"}"#,
        r#"{"unreviewed":true}"#,
        r#"{"clear":true}"#,
        r#"{"flag":"reject"}"#,
    ];
    for params in filters {
        let started = Instant::now();
        filter(params);
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(100),
            "{params} took {elapsed:?}"
        );
        let shown = grid_ids(&library).len();
        let expected = synthetic_photos(&many, 1_000)
            .iter()
            .filter(|photo| library.borrow().filter().matches(photo))
            .count();
        assert_eq!(shown, expected);
    }

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn compare_keys_swap_pick_cull_and_filmstrip() {
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-compare-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    let compare = app.global::<CompareState>();
    let strip = app.global::<FilmstripState>();
    let ids = grid_ids(&library);
    let name = |index: usize| {
        let sequence = library.borrow().sequence();
        let entry = sequence.get(sequence.position(&ids[index]).expect("shown"));
        let path = entry.expect("entry").path.clone();
        path.file_name()
            .expect("name")
            .to_string_lossy()
            .into_owned()
    };
    let open = |ui: &Harness| ui.editor.edits.borrow().photo_id().cloned();
    let flag_of = |index: usize| {
        library
            .borrow()
            .culling_of(&ids[index])
            .expect("culling")
            .flag
    };
    let pair = |ui: &Harness| (open(ui), ui.editor.candidate());
    let both =
        |select: usize, candidate: usize| (Some(ids[select].clone()), Some(ids[candidate].clone()));

    // C on two selected photos compares them in the Library's Compare view
    // (#106): the first on the left (the select), the second on the right.
    ui.press_key(Key::Home);
    ui.shortcut(&[Key::Shift], Key::RightArrow.into());
    ui.key('c');
    ui.render();
    assert!(!state.get_active(), "no grid");
    assert!(compare.get_active());
    assert_eq!(layout::View::of(&app), layout::View::Compare);
    assert_eq!(pair(&ui), both(0, 1));
    assert_eq!(compare.get_candidate_name(), name(1).as_str());
    assert_eq!(compare.get_active_pane(), 0);
    assert!(compare.get_linked());
    ui.snapshot("compare-1-pair");

    // Left/Right bring in another candidate, skipping the select.
    ui.press_key(Key::RightArrow);
    assert_eq!(pair(&ui), both(0, 2));
    assert_eq!(compare.get_candidate_name(), name(2).as_str());
    ui.press_key(Key::RightArrow);
    assert_eq!(pair(&ui), both(0, 2), "the end");
    ui.press_key(Key::LeftArrow);
    assert_eq!(pair(&ui), both(0, 1));
    ui.press_key(Key::LeftArrow);
    assert_eq!(pair(&ui), both(0, 1), "only the select is before");

    // Shift+Left and Shift+Right choose a side; Tab switches.
    ui.shortcut(&[Key::Shift], Key::RightArrow.into());
    assert_eq!(compare.get_active_pane(), 1);
    assert_eq!(pair(&ui), both(0, 1), "Shift+Right does not advance");
    ui.shortcut(&[Key::Shift], Key::LeftArrow.into());
    assert_eq!(compare.get_active_pane(), 0);

    // Tab makes the candidate active; culling keys cull it, without
    // advancing; its badge follows.
    ui.press_key(Key::Tab);
    assert_eq!(compare.get_active_pane(), 1);
    ui.key('p');
    assert_eq!(flag_of(1), Flag::Picked);
    assert_eq!(flag_of(0), Flag::Unflagged);
    assert_eq!(pair(&ui), both(0, 1));
    assert_eq!(compare.get_candidate_cull().flag, 1);
    ui.key('u');
    assert_eq!(flag_of(1), Flag::Unflagged);
    assert_eq!(compare.get_candidate_cull().flag, 0);

    // S swaps: the candidate opens for editing, the active side follows.
    ui.key('s');
    assert_eq!(pair(&ui), both(1, 0));
    assert_eq!(compare.get_active_pane(), 0);
    assert_eq!(compare.get_candidate_name(), name(0).as_str());
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]));

    // Return picks the active side: here the candidate wins, moves left,
    // and the next photo comes in.
    ui.press_key(Key::Tab);
    ui.press_key(Key::Return);
    assert_eq!(flag_of(0), Flag::Picked);
    assert_eq!(flag_of(1), Flag::Unflagged);
    assert_eq!(pair(&ui), both(0, 2));
    assert_eq!(compare.get_active_pane(), 0);
    // L unlinks and relinks zoom and pan.
    ui.key('l');
    assert!(!compare.get_linked());
    ui.key('l');
    assert!(compare.get_linked());

    // The filmstrip opens another photo beside the same candidate, or
    // swaps when it is the candidate.
    strip.invoke_clicked(1);
    assert_eq!(pair(&ui), both(1, 2));
    strip.invoke_clicked(2);
    assert_eq!(pair(&ui), both(2, 1));

    // Esc ends the comparison in the grid, with the pair selected.
    ui.press_key(Key::Escape);
    assert!(!compare.get_active());
    assert!(state.get_active());
    assert_eq!(ui.editor.candidate(), None);
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));
    assert_eq!(library.borrow().selection_ids().len(), 2);
    ui.render();
    ui.snapshot("compare-2-ended");

    // D opens the selected photo in Develop.
    ui.key('d');
    assert!(!state.get_active());
    assert_eq!(layout::View::of(&app), layout::View::Develop);
    assert_eq!(open(&ui), Some(ids[2].clone()));
    ui.press_key(Key::RightArrow);
    assert_eq!(
        open(&ui),
        Some(ids[2].clone()),
        "Right steps again, at the end"
    );
    ui.press_key(Key::LeftArrow);
    assert_eq!(open(&ui), Some(ids[1].clone()));

    // C in Develop compares the open photo with the next; D opens the
    // active side in Develop again, the candidate here.
    ui.key('c');
    assert_eq!(pair(&ui), both(1, 2));
    ui.press_key(Key::Tab);
    ui.key('d');
    assert!(!compare.get_active());
    assert!(!state.get_active());
    assert_eq!(pair(&ui), (Some(ids[2].clone()), None));
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));

    // G ends a comparison too and shows the grid.
    ui.press_key(Key::LeftArrow);
    ui.key('c');
    assert_eq!(pair(&ui), both(1, 2));
    ui.key('g');
    assert!(state.get_active());
    assert!(!compare.get_active());
    assert_eq!(ui.editor.candidate(), None);
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]));

    // A filter that hides the picked photo still compares the shown ones.
    app.global::<Commands>()
        .invoke_run("library.filter".into(), r#"{"flag":"unflagged"}"#.into());
    assert_eq!(grid_ids(&library), vec![ids[1].clone(), ids[2].clone()]);
    ui.press_key(Key::Home);
    ui.key('c');
    assert_eq!(pair(&ui), both(1, 2));
    ui.press_key(Key::RightArrow);
    ui.press_key(Key::LeftArrow);
    assert_eq!(pair(&ui), both(1, 2), "photo 0 is filtered out");
    ui.press_key(Key::Escape);
    assert!(state.get_active());

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The survey's tile `index` as `ui.inspect` reports it.
fn survey_tile(library: &RefCell<LibraryController>, index: usize) -> serde_json::Value {
    library.borrow().survey_report().expect("surveying")["tiles"][index].clone()
}

/// Clicks the widget `id` as `ui.click` does.
fn click_id(ui: &mut Harness, id: &str) {
    use crate::control::widgets;
    let widget = widgets::find(&ui.app, id).expect("widget");
    for (delay, event) in widgets::click(widget.point(0.5, 0.5), PointerEventButton::Left) {
        ui.wait(delay.as_millis() as u64);
        ui.dispatch(event);
    }
    ui.render();
}

#[test]
fn survey_keys_clicks_culling_removal_develop_and_back() {
    use crate::control::widgets;
    use slint::Model;

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-survey-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    let survey = app.global::<SurveyState>();
    let commands = Rc::clone(&ui.editor.commands);
    let ids = grid_ids(&library);
    let surveyed = |library: &RefCell<LibraryController>| library.borrow().survey_photos().to_vec();
    let active = |library: &RefCell<LibraryController>| library.borrow().survey_active();
    let culling_of = |index: usize| library.borrow().culling_of(&ids[index]).expect("culling");
    let sharp = |_: &Harness, library: &LibraryController| {
        library
            .survey_report()
            .is_some_and(|report| report["sharp"] == true)
    };

    // N surveys the selection (all three photos), N-up in the grid's
    // place; the photo that was current is active.
    ui.press_key(Key::Home);
    ui.shortcut(&[Key::Shift], Key::End.into());
    assert_eq!(library.borrow().selection_ids().len(), 3);
    assert!(commands.is_enabled("library.survey"));
    ui.key('n');
    ui.render();
    assert!(survey.get_active());
    assert!(library.borrow().surveying());
    assert!(state.get_active(), "a Library view");
    assert_eq!(layout::View::of(&app), layout::View::Library);
    assert_eq!(surveyed(&library), ids);
    assert_eq!(active(&library), Some(ids[2].clone()));
    assert_eq!(survey.get_count(), 3);
    assert_eq!(survey.get_label(), "Survey  ·  3 photos");
    assert!(!commands.is_enabled("library.survey"));
    assert!(!commands.is_enabled("library.move"));
    assert!(!commands.is_enabled("library.compare"));
    assert!(commands.is_enabled("view.grid"));
    wait_for(&mut ui, &library, "sharp survey previews", sharp);

    // The tiles fit the stage side by side, apart, each photo fitted in
    // its cell; the previews are sized to them, not the grid's thumbnails.
    let report = library.borrow().survey_report().expect("report");
    let stage = (
        report["stage"]["width"].as_f64().unwrap(),
        report["stage"]["height"].as_f64().unwrap(),
    );
    assert!(stage.0 > 800.0 && stage.1 > 500.0, "{stage:?}");
    assert_eq!(report["count"], 3);
    let rect = |value: &serde_json::Value| {
        [
            value["x"].as_f64().unwrap(),
            value["y"].as_f64().unwrap(),
            value["width"].as_f64().unwrap(),
            value["height"].as_f64().unwrap(),
        ]
    };
    let cells: Vec<[f64; 4]> = (0..3)
        .map(|index| rect(&survey_tile(&library, index)["cell"]))
        .collect();
    for (index, cell) in cells.iter().enumerate() {
        assert!(cell[0] >= 0.0 && cell[1] >= 0.0, "{cell:?}");
        assert!(cell[0] + cell[2] <= stage.0 + 1.0 && cell[1] + cell[3] <= stage.1 + 1.0);
        let image = rect(&survey_tile(&library, index)["image"]);
        assert!(image[0] >= cell[0] - 1.0 && image[0] + image[2] <= cell[0] + cell[2] + 1.0);
        let tile = survey_tile(&library, index);
        assert_eq!(tile["sharp"], true, "{tile}");
        let long_edge = tile["long_edge_px"].as_f64().unwrap();
        let pixels = tile["pixels"].as_array().expect("pixels");
        let longest = pixels[0].as_f64().unwrap().max(pixels[1].as_f64().unwrap());
        assert!(longest + 1.0 >= long_edge.min(1024.0), "{tile}");
        for other in &cells[index + 1..] {
            let apart = cell[0] + cell[2] <= other[0] + 1.0
                || other[0] + other[2] <= cell[0] + 1.0
                || cell[1] + cell[3] <= other[1] + 1.0
                || other[1] + other[3] <= cell[1] + 1.0;
            assert!(apart, "{cell:?} {other:?}");
        }
    }
    let tiles = survey.get_tiles();
    assert_eq!(tiles.row_count(), 3);
    assert!(tiles.iter().all(|tile| tile.has_image));
    assert!(tiles.iter().filter(|tile| tile.active).count() == 1);

    // Every tile, its × and the header buttons are named and have ids.
    let problems = widgets::unlabelled(&app);
    assert!(problems.is_empty(), "{problems:#?}");
    for id in [
        "survey",
        "survey.0",
        "survey.1",
        "survey.2",
        "survey.remove.0",
        "survey.remove.2",
        "survey.remove",
        "survey.develop",
        "survey.done",
    ] {
        widgets::find(&app, id).unwrap_or_else(|error| panic!("{error}"));
    }
    let tile = widgets::find(&app, "survey.2").expect("tile");
    assert_eq!(tile.role.as_deref(), Some("listitem"));
    assert!(tile.to_json().to_string().contains(".RAF") || tile.label.is_some());
    assert!(widgets::find(&app, "grid").is_err(), "the grid is hidden");
    ui.snapshot("survey-1-three");

    // The active photo has the accent outline, in both themes.
    for theme in ["warm", "graphite"] {
        commands
            .execute("appearance.theme", &serde_json::json!({ "name": theme }))
            .expect("theme");
        ui.render();
        let accent = app.global::<Palette>().get_accent();
        let origin = widgets::find(&app, "survey").expect("survey").rect();
        let image = rect(&survey_tile(&library, 2)["image"]);
        let (x, y) = (
            (origin.0 as f64 + image[0] + image[2] / 2.0) as u32,
            (origin.1 as f64 + image[1] - 1.0) as u32,
        );
        assert_eq!(
            ui.pixel(x, y),
            (accent.red(), accent.green(), accent.blue()),
            "{theme} outline"
        );
    }

    // The arrows move the active photo; Home and End go to the ends.
    ui.press_key(Key::Home);
    assert_eq!(active(&library), Some(ids[0].clone()));
    ui.press_key(Key::RightArrow);
    assert_eq!(active(&library), Some(ids[1].clone()));
    assert_eq!(survey.get_active_index(), 1);
    ui.press_key(Key::End);
    assert_eq!(active(&library), Some(ids[2].clone()));
    ui.press_key(Key::RightArrow);
    assert_eq!(active(&library), Some(ids[2].clone()), "the end");
    ui.press_key(Key::LeftArrow);
    assert_eq!(active(&library), Some(ids[1].clone()));
    commands
        .execute("survey.move", &serde_json::json!({ "to": "home" }))
        .expect("move");
    assert_eq!(active(&library), Some(ids[0].clone()));
    commands
        .execute("survey.move", &serde_json::json!({ "to": "right" }))
        .expect("move");

    // The culling keys cull only the active photo, as in the grid; Shift
    // moves on to the next.
    ui.key('p');
    assert_eq!(culling_of(1).flag, Flag::Picked);
    assert_eq!(culling_of(0).flag, Flag::Unflagged);
    assert_eq!(culling_of(2).flag, Flag::Unflagged);
    ui.key('3');
    assert_eq!(culling_of(1).rating, 3);
    ui.key('6');
    assert_eq!(culling_of(1).color_label, ColorLabel::Red);
    assert_eq!(survey.get_tiles().row_data(1).expect("tile").flag, 1);
    assert_eq!(survey.get_tiles().row_data(1).expect("tile").rating, 3);
    assert_eq!(survey_tile(&library, 1)["culling"]["flag"], "pick");
    assert_eq!(active(&library), Some(ids[1].clone()), "no advance");
    ui.shortcut(&[Key::Shift], 'x');
    assert_eq!(culling_of(1).flag, Flag::Rejected);
    assert_eq!(active(&library), Some(ids[2].clone()), "Shift advances");
    commands
        .execute(
            "cull.flag",
            &serde_json::json!({ "flag": "pick", "advance": false }),
        )
        .expect("cull");
    assert_eq!(culling_of(2).flag, Flag::Picked);
    ui.key('u');
    assert_eq!(culling_of(2).flag, Flag::Unflagged);
    // A rejected photo stays in the survey, dimmed.
    assert_eq!(surveyed(&library).len(), 3);
    assert_eq!(survey.get_tiles().row_data(1).expect("tile").flag, -1);

    // A click on a tile makes it active.
    let tile = widgets::find(&app, "survey.0").expect("tile");
    let at = tile.point(0.5, 0.5);
    ui.click(at.x, at.y);
    ui.render();
    assert_eq!(active(&library), Some(ids[0].clone()));
    commands
        .execute("survey.activate", &serde_json::json!({ "index": 2 }))
        .expect("activate");
    assert_eq!(active(&library), Some(ids[2].clone()));
    assert!(
        commands
            .execute("survey.activate", &serde_json::json!({ "index": 7 }))
            .is_err()
    );
    ui.press_key(Key::Home);

    // `/` takes the active photo out of the survey; it stays selected.
    ui.key('/');
    assert_eq!(surveyed(&library), vec![ids[1].clone(), ids[2].clone()]);
    assert_eq!(active(&library), Some(ids[1].clone()));
    assert_eq!(survey.get_count(), 2);
    assert_eq!(library.borrow().selection_ids().len(), 3);
    // So does a tile's × (here the second's), by click as by ui.click.
    ui.render();
    click_id(&mut ui, "survey.remove.1");
    assert_eq!(surveyed(&library), vec![ids[1].clone()]);
    assert!(
        commands
            .execute("survey.remove", &serde_json::json!({ "index": 3 }))
            .is_err()
    );
    // One photo left: it fills the stage, fitted.
    ui.render();
    let cell = rect(&survey_tile(&library, 0)["cell"]);
    assert!(
        cell[2] > stage.0 * 0.9 && cell[3] > stage.1 * 0.9,
        "{cell:?}"
    );
    assert_eq!(survey.get_label(), "Survey  ·  1 photo");

    // Esc returns to the grid with the selection it had, the active photo
    // current.
    ui.press_key(Key::Escape);
    ui.render();
    assert!(!survey.get_active());
    assert!(!library.borrow().surveying());
    assert!(state.get_active());
    assert_eq!(library.borrow().selection_ids(), ids);
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]));
    assert!(widgets::find(&app, "grid").is_ok());
    assert!(widgets::find(&app, "survey.0").is_err());
    assert_eq!(survey.get_tiles().row_count(), 0);

    // G and N end it too; the View menu's Survey runs the same command.
    ui.key('n');
    assert_eq!(surveyed(&library), ids);
    assert_eq!(active(&library), Some(ids[1].clone()));
    ui.key('g');
    assert!(!survey.get_active());
    app.global::<Commands>()
        .invoke_run("library.survey".into(), "".into());
    assert!(survey.get_active());
    ui.key('n');
    assert!(!survey.get_active());
    ui.key('n');
    commands
        .execute("view.grid", &serde_json::Value::Null)
        .expect("grid");
    assert!(!survey.get_active());

    // Backspace and Delete remove as `/` does; removing the last photo
    // returns to the grid.
    ui.key('n');
    ui.press_key(Key::Backspace);
    ui.press_key(Key::Delete);
    assert_eq!(surveyed(&library).len(), 1);
    ui.key('/');
    assert!(!survey.get_active());
    assert!(state.get_active());
    assert_eq!(library.borrow().selection_ids(), ids);

    // D opens the active photo in Develop; the survey's photos stay
    // selected, and G comes back to them.
    ui.key('n');
    ui.press_key(Key::Home);
    ui.key('d');
    assert!(!survey.get_active());
    assert!(!state.get_active());
    assert_eq!(layout::View::of(&app), layout::View::Develop);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[0]));
    assert_eq!(library.borrow().selection_ids(), ids);
    ui.key('g');
    ui.render();
    assert!(state.get_active());
    assert_eq!(library.borrow().selected_id(), Some(&ids[0]));
    ui.key('n');
    assert_eq!(surveyed(&library), ids);
    // The header's Develop button does the same.
    click_id(&mut ui, "survey.develop");
    assert!(!state.get_active());
    assert!(!survey.get_active());
    ui.key('g');
    ui.render();

    // One selected photo surveys alone, fitted (no Develop-style zoom).
    ui.press_key(Key::Home);
    assert_eq!(library.borrow().selection_ids().len(), 1);
    ui.key('n');
    assert_eq!(surveyed(&library), vec![ids[0].clone()]);
    ui.key('g');

    // With nothing in the grid, N does nothing.
    commands
        .execute("library.filter", &serde_json::json!({ "flag": "pick" }))
        .expect("filter");
    ui.render();
    assert_eq!(library.borrow().shown_count(), 0);
    assert!(!commands.is_enabled("library.survey"));
    ui.key('n');
    assert!(!survey.get_active());
    commands
        .execute("library.filter", &serde_json::json!({ "clear": true }))
        .expect("filter");

    // Shift+Tab hides the header in the survey too, and brings it back.
    ui.press_key(Key::Home);
    ui.key('n');
    ui.render();
    ui.press_key(Key::Backtab);
    ui.render();
    assert!(!app.global::<LayoutState>().get_header());
    ui.press_key(Key::Backtab);
    ui.render();
    assert!(app.global::<LayoutState>().get_header());
    ui.press_key(Key::Escape);

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// A compositor on a headless GPU adapter, if there is one.
fn headless_compositor() -> Option<Arc<viewport_renderer::TiledCompositor>> {
    let (device, queue) = pollster::block_on(async {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::PRIMARY | wgpu::Backends::GL;
        let instance = wgpu::Instance::new(descriptor);
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: None,
            })
            .await
            .ok()?;
        adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("desktop compare check"),
                required_features: wgpu::Features::empty(),
                required_limits: adapter.limits(),
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                trace: wgpu::Trace::Off,
            })
            .await
            .ok()
    })?;
    Some(Arc::new(
        viewport_renderer::TiledCompositor::new(device, queue).expect("compositor"),
    ))
}

/// #106: Tab shows or hides Develop's side panel and Shift+Tab every panel
/// of the view; each view remembers its own panels, across launches too
/// (in `<catalog>.layout`), with the Develop panel's collapsed headings.
/// Every Develop control fits at 1440x891. A focused slider keeps Tab for
/// moving focus.
#[test]
fn tab_and_shift_tab_hide_panels_per_view_and_are_remembered() {
    use crate::control::widgets;

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-panels-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let launch = || {
        let paths = library::LibraryPaths {
            catalog: catalog.clone(),
            cache_dir: workspace.join("cache"),
        };
        let mut ui = Harness::start(&catalog);
        let library = Rc::new(RefCell::new(LibraryController::new(
            &ui.app,
            Some(paths),
            crate::ui_check::fake_mounts::fake_mounts(),
        )));
        library.borrow_mut().set_caps_lock_probe(|| false);
        browse::install_callbacks(&ui.app, &library, &ui.editor);
        library.borrow_mut().open_folder(&fixtures).expect("open");
        browse::show_grid(&ui.app, &library);
        wait_for_grid(&mut ui, &library, 3);
        (ui, library)
    };
    let shift_tab = |ui: &mut Harness| {
        ui.shortcut(&[Key::Shift], Key::Tab.into());
        ui.render();
    };
    let tab = |ui: &mut Harness| {
        ui.press_key(Key::Tab);
        ui.render();
    };
    let shown = |ui: &Harness, id: &str| widgets::find(&ui.app, id).is_ok();
    let panels = |ui: &Harness| {
        let layout = ui.app.global::<LayoutState>();
        (
            layout.get_header(),
            layout.get_side_panel(),
            ui.app.global::<FilmstripState>().get_shown(),
        )
    };

    let (mut ui, library) = launch();
    let commands = Rc::clone(&ui.editor.commands);
    assert_eq!(layout::View::of(&ui.app), layout::View::Library);
    assert!(
        commands.is_enabled("view.side_panel"),
        "the Library sidebar (#228)"
    );
    assert!(!commands.is_enabled("view.filmstrip"), "no filmstrip");
    assert!(commands.is_enabled("view.toggle_panels"));
    ui.render();
    assert!(shown(&ui, "mode.library"));

    // The grid: Shift+Tab hides the header, with the filter bar.
    ui.press_key(Key::Home);
    shift_tab(&mut ui);
    assert!(!ui.app.global::<LayoutState>().get_header());
    assert!(!shown(&ui, "mode.library"));
    shift_tab(&mut ui);
    assert!(ui.app.global::<LayoutState>().get_header());
    assert!(shown(&ui, "mode.library"));

    // Develop shows all three; Tab hides the side panel and shows it again.
    ui.key('d');
    ui.render();
    assert_eq!(layout::View::of(&ui.app), layout::View::Develop);
    assert_eq!(panels(&ui), (true, true, true));
    assert!(shown(&ui, "slider.light.exposure"));
    tab(&mut ui);
    assert_eq!(panels(&ui), (true, false, true));
    assert!(!shown(&ui, "slider.light.exposure"));
    assert!(shown(&ui, "filmstrip"));
    tab(&mut ui);
    assert_eq!(panels(&ui), (true, true, true));
    assert!(shown(&ui, "slider.light.exposure"));

    // On a 13" MacBook (1440x900 less the title bar) the histogram (#144),
    // the Presets section (#188; open, here with no presets) and the
    // first sections show above the filmstrip, and the rest scroll beneath
    // it: sections B (#264) are roomy, and Thomas: "we don't need to
    // squeeze everything in on 13"". With every section open, each heading
    // scrolls into view and opens, nothing in the panel spills past its
    // sides or runs into the next part of its row, and the panel scrolls
    // down to its last control. All of it holds with Larger Text (#264).
    ui.resize(1440, 891);
    for larger in [false, true] {
        appearance::apply_text_size(&ui.app, larger);
        ui.render();
        let rect = |ui: &Harness, id: &str| widgets::find(&ui.app, id).expect(id).rect();
        let bottom = |ui: &Harness, id: &str| {
            let (_, top, _, height) = rect(ui, id);
            top + height
        };
        let (_, filmstrip_top, ..) = rect(&ui, "filmstrip");
        for id in [
            "develop.section.presets",
            "preset.empty",
            "develop.histogram.highlights",
            "develop.histogram.shadows",
            "slider.light.contrast",
        ] {
            assert!(bottom(&ui, id) <= filmstrip_top, "{id} shows");
        }
        // The scrolling content's sides, beneath the panel's title bar.
        let (panel_left, content_top, panel_width, _) = rect(&ui, "develop.section.histogram");
        let panel_right = panel_left + panel_width;
        // What the panel shows now stays between its sides, a label
        // before its slider.
        let fits = |ui: &Harness, at: &str| {
            let list = widgets::list(&ui.app);
            for widget in &list {
                let (left, top, width, _) = widget.rect();
                let panel_part = ["slider.", "reset.", "develop."]
                    .iter()
                    .any(|prefix| widget.id.starts_with(prefix));
                if !panel_part
                    || left + width <= panel_left
                    || top < content_top - 0.5
                    || top >= filmstrip_top
                {
                    continue;
                }
                assert!(
                    left >= panel_left - 0.5 && left + width <= panel_right + 0.5,
                    "{} at {left}..{} leaves the panel's {panel_left}..{panel_right} \
                     ({at}; larger text: {larger})",
                    widget.id,
                    left + width
                );
                if let Some(control) = widget.id.strip_prefix("slider.")
                    && let Some(label) = list
                        .iter()
                        .find(|other| other.id == format!("reset.{control}"))
                {
                    let (label_left, _, label_width, _) = label.rect();
                    assert!(
                        label_left + label_width <= left + 0.5,
                        "{}'s label runs into its slider ({at}; larger text: {larger})",
                        widget.id
                    );
                }
            }
        };
        commands
            .execute(
                "develop.section",
                &serde_json::json!({ "section": "all", "expanded": true }),
            )
            .expect("open every section");
        let headings: Vec<String> = edits::panel_headings()
            .into_iter()
            .map(|heading| heading.id)
            .take_while(|id| id != edits::PROFILE_HEADING)
            .chain([edits::PROFILE_HEADING.to_owned()])
            .collect();
        for id in &headings {
            scroll_panel_home(&mut ui);
            let heading = format!("develop.section.{id}");
            let at = scroll_panel_to(&mut ui, &heading);
            assert!(
                bottom(&ui, &heading) <= filmstrip_top,
                "{heading} scrolls into view (larger text: {larger})"
            );
            fits(&ui, &heading);
            let expanded = |ui: &Harness| {
                widgets::find(&ui.app, &heading).expect("heading").to_json()["expanded"].clone()
            };
            assert_eq!(expanded(&ui), true, "{heading}: open");
            let point = at.point(0.5, 0.5);
            ui.click(point.x, point.y);
            ui.render();
            assert_eq!(expanded(&ui), false, "{heading}: a click closes it");
            // Near the end the shorter panel scrolls back, moving it.
            let point = rect(&ui, &heading);
            let point = (point.0 + point.2 / 2.0, point.1 + point.3 / 2.0);
            ui.click(point.0, point.1);
            ui.render();
            assert_eq!(expanded(&ui), true, "{heading}: and opens it");
        }
        // The panel's end: the last control, Profile's menu or its note,
        // scrolls above the filmstrip.
        let last = scroll_panel_to(&mut ui, "develop.section.profile");
        let mut end = last.rect().1;
        for _ in 0..40 {
            for (delay, event) in widgets::scroll(last.point(0.5, 0.5), 0.0, -600.0) {
                ui.wait(delay.as_millis() as u64);
                ui.dispatch(event);
            }
            ui.wait(1_000);
            ui.render();
            let now = rect(&ui, "develop.section.profile").1;
            if now == end {
                break;
            }
            end = now;
        }
        let (_, top, _, height) = widgets::list(&ui.app)
            .into_iter()
            .filter(|widget| widget.id.starts_with("develop.profile."))
            .map(|widget| widget.rect())
            .max_by(|a, b| (a.1 + a.3).total_cmp(&(b.1 + b.3)))
            .unwrap_or_else(|| rect(&ui, "develop.section.profile"));
        assert!(
            top + height <= filmstrip_top,
            "the panel's last control ends at {} above the filmstrip at {filmstrip_top} \
             (larger text: {larger})",
            top + height
        );
        fits(&ui, "the panel's end");

        scroll_panel_home(&mut ui);
        commands
            .execute(
                "develop.section",
                &serde_json::json!({ "section": "all", "expanded": true }),
            )
            .expect("open every section");
        for id in layout::COLLAPSED_BY_DEFAULT {
            commands
                .execute(
                    "develop.section",
                    &serde_json::json!({ "section": id, "expanded": false }),
                )
                .expect(id);
        }
    }
    appearance::apply_text_size(&ui.app, false);
    ui.resize(WIDTH, HEIGHT);

    // A click on a heading collapses its controls; `develop.section`
    // collapses or expands one or all of them.
    let heading = |ui: &Harness, id: &str| {
        widgets::find(&ui.app, &format!("develop.section.{id}"))
            .expect(id)
            .to_json()
    };
    assert_eq!(heading(&ui, "sharpening")["expanded"], true);
    assert_eq!(heading(&ui, "sharpening")["role"], "button");
    let at = widgets::find(&ui.app, "develop.section.sharpening")
        .expect("heading")
        .point(0.5, 0.5);
    ui.click(at.x, at.y);
    ui.render();
    assert_eq!(heading(&ui, "sharpening")["expanded"], false);
    assert!(!shown(&ui, "slider.detail.sharpen_amount"));
    assert!(shown(&ui, "slider.light.exposure"), "only its own");
    ui.click(at.x, at.y);
    ui.render();
    assert!(shown(&ui, "slider.detail.sharpen_amount"));
    let section = |ui: &mut Harness, params: serde_json::Value| {
        commands
            .execute("develop.section", &params)
            .expect("section");
        ui.render();
    };
    section(
        &mut ui,
        serde_json::json!({ "section": "all", "expanded": false }),
    );
    assert!(!shown(&ui, "slider.light.exposure"));
    assert!(!shown(&ui, "develop.white_balance.mode"));
    assert!(shown(&ui, "develop.section.lens"), "the headings stay");
    section(&mut ui, serde_json::json!({ "section": "all" }));
    assert!(
        shown(&ui, "slider.light.exposure"),
        "all collapsed: expands"
    );
    section(&mut ui, serde_json::json!({ "section": "sharpening" }));
    assert!(!shown(&ui, "slider.detail.sharpen_amount"));
    assert!(
        commands
            .execute("develop.section", &serde_json::json!({ "section": "nope" }))
            .is_err()
    );

    // A focused slider keeps Tab for focus. (Without the develop pool no
    // photo decodes; enable the controls as a decode would.)
    ui.app.set_controls_enabled(true);
    ui.render();
    let slider = widgets::find(&ui.app, "slider.light.exposure").expect("slider");
    let at = slider.point(0.5, 0.5);
    ui.click(at.x, at.y);
    let value = |ui: &Harness| {
        widgets::find(&ui.app, "slider.light.exposure")
            .expect("slider")
            .to_json()["value"]
            .clone()
    };
    let before = value(&ui);
    ui.press_key(Key::RightArrow);
    ui.render();
    assert_ne!(value(&ui), before, "the slider has focus");
    tab(&mut ui);
    assert_eq!(panels(&ui), (true, true, true), "Tab moved focus instead");

    // Shift+Tab hides every panel and shows them again; the menu's
    // command does the same.
    commands
        .execute("view.toggle_panels", &serde_json::Value::Null)
        .expect("toggle");
    ui.render();
    assert_eq!(panels(&ui), (false, false, false));
    assert!(ui.app.global::<LayoutState>().get_all_hidden());
    assert!(!shown(&ui, "mode.develop"));
    assert!(!shown(&ui, "filmstrip"));
    ui.app.invoke_focus_current();
    shift_tab(&mut ui);
    assert_eq!(panels(&ui), (true, true, true));
    assert!(!ui.app.global::<LayoutState>().get_all_hidden());

    // Each view keeps its own: no side panel in Develop, no filmstrip in
    // Compare.
    tab(&mut ui);
    ui.key('c');
    ui.render();
    assert_eq!(layout::View::of(&ui.app), layout::View::Compare);
    assert!(panels(&ui).2, "Compare has its own filmstrip");
    commands
        .execute("view.filmstrip", &serde_json::json!({ "shown": false }))
        .expect("filmstrip");
    ui.render();
    assert!(!panels(&ui).2);
    assert!(!shown(&ui, "filmstrip"));
    ui.key('d');
    ui.render();
    assert_eq!(panels(&ui), (true, false, true));
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);

    let remembered = std::fs::read_to_string(layout::Layout::path_for(&catalog))
        .expect("the layout is saved beside the catalog");
    assert!(
        remembered.contains("develop=header,filmstrip"),
        "{remembered}"
    );
    assert!(
        remembered.contains("develop.collapsed=sharpening"),
        "{remembered}"
    );

    // The next launch remembers them (on a thread of its own: Slint's
    // platform is set once per thread).
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let (mut ui, library) = launch();
                ui.key('d');
                ui.render();
                assert_eq!(panels(&ui), (true, false, true));
                tab(&mut ui);
                assert!(
                    !shown(&ui, "slider.detail.sharpen_amount"),
                    "Sharpening stays collapsed"
                );
                assert!(shown(&ui, "slider.light.exposure"));
                ui.key('c');
                ui.render();
                assert!(!panels(&ui).2, "Compare remembers its hidden filmstrip");
                library.borrow_mut().shutdown();
            })
            .join()
            .expect("second launch");
    });
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The Develop panel's scroll bar sits in a gutter of its own at the
/// panel's right (#204): the controls end before it, as wide as before, so
/// the bar never covers a value; a drag in the gutter scrolls the panel,
/// and the wheel still scrolls it over the controls.
#[test]
fn the_develop_scroll_bar_sits_in_a_gutter_beside_the_controls() {
    use crate::control::widgets;
    let workspace =
        std::env::temp_dir().join(format!("desktop-gutter-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.render();
    let rect = |ui: &Harness, id: &str| widgets::find(&ui.app, id).expect(id).rect();
    // The panel's rows end space-xs before the gutter: where space-md
    // padding put them before, under Slint's overlaid bar.
    let (x, _, width, _) = rect(&ui, "develop.white_balance.pick");
    let gutter = WIDTH as f32 - 8.0;
    assert!(
        (gutter - 4.0 - (x + width)).abs() < 0.5,
        "the rows end at {} with the gutter at {gutter}",
        x + width
    );
    let (x, _, width, _) = rect(&ui, "slider.light.exposure");
    assert!(x + width < gutter - 4.0, "{} {gutter}", x + width);

    // A press low in the gutter brings the end of the controls into view,
    // and a drag back up returns to the top.
    let shown = |ui: &Harness, id: &str| widgets::find(&ui.app, id).is_ok();
    let (_, before, ..) = rect(&ui, "slider.light.exposure");
    assert!(!shown(&ui, "develop.section.effects"), "below the fold");
    let at = gutter + 4.0;
    ui.press(at, HEIGHT as f32 - 20.0);
    ui.wait(100);
    ui.release(at, HEIGHT as f32 - 20.0);
    ui.render();
    assert!(shown(&ui, "develop.section.effects"), "scrolled to the end");
    assert!(!shown(&ui, "slider.light.exposure"), "scrolled past");
    let (_, top, ..) = rect(&ui, "develop.section.histogram");
    ui.press(at, HEIGHT as f32 - 20.0);
    for step in 1..=10 {
        ui.wait(16);
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(at, HEIGHT as f32 - 20.0 - 70.0 * step as f32),
        });
    }
    ui.release(at, top);
    ui.render();
    let (_, back, ..) = rect(&ui, "slider.light.exposure");
    assert!((back - before).abs() < 0.5, "{back} back to {before}");

    // The wheel over the controls scrolls, as before.
    scroll_panel_to(&mut ui, "develop.section.effects");
    assert!(
        !shown(&ui, "slider.light.exposure"),
        "scrolled by the wheel"
    );
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Runs the renderer and the pump timer until both sides of the
/// comparison are open and composed.
fn pump_compare(ui: &Harness, stage: &str) {
    let deadline = Instant::now() + Duration::from_secs(300);
    let compare = ui.app.global::<CompareState>();
    while !(ui.editor.develop.render_report().opened && compare.get_candidate_ready()) {
        assert!(
            Instant::now() < deadline,
            "{stage}: timed out; opened {}, candidate ready {} loading {} status {:?}, pool {:?}",
            ui.editor.develop.render_report().opened,
            compare.get_candidate_ready(),
            compare.get_candidate_loading(),
            compare.get_candidate_status(),
            ui.editor.develop.render_report().pool,
        );
        ui.editor.develop.pump();
        slint::platform::update_timers_and_animations();
        assert_eq!(*ui.editor.fatal_error.borrow(), None, "{stage}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Runs the renderer and the pump timer until the open photo is open and
/// composed.
fn pump_develop(ui: &Harness, stage: &str) {
    let deadline = Instant::now() + Duration::from_secs(300);
    while !ui.editor.develop.render_report().opened {
        assert!(Instant::now() < deadline, "{stage}: timed out");
        ui.editor.develop.pump();
        slint::platform::update_timers_and_animations();
        assert_eq!(*ui.editor.fatal_error.borrow(), None, "{stage}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Pumps the Develop pool until the open photo's view (and, when given, the
/// compare candidate's) is exactly `expected`, and then until it settles.
/// Returns the views composed on the way, both panes per tick.
fn pump_zoom(
    ui: &Harness,
    stage: &str,
    expected: [Option<ViewState>; 2],
) -> Vec<[Option<ViewState>; 2]> {
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut seen: Vec<[Option<ViewState>; 2]> = Vec::new();
    loop {
        ui.editor.develop.pump();
        slint::platform::update_timers_and_animations();
        assert_eq!(*ui.editor.fatal_error.borrow(), None, "{stage}");
        let views = ui.editor.develop.view_states();
        if seen.last() != Some(&views) {
            seen.push(views);
        }
        let landed = views[0] == expected[0] && (expected[1].is_none() || views[1] == expected[1]);
        if landed && ui.editor.develop.render_report().settled {
            return seen;
        }
        assert!(
            Instant::now() < deadline,
            "{stage}: {views:?} never settled on {expected:?}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// How far a composed view has zoomed from `from` to `to`, geometrically.
fn zoom_progress(view: &ViewState, from: &ViewState, to: &ViewState) -> f64 {
    (view.zoom() / from.zoom()).ln() / (to.zoom() / from.zoom()).ln()
}

/// #71: Z, Cmd-1/2/0, the zoom bar and click-to-zoom glide on the real
/// Develop view (unless Reduce Motion is on) through views between where
/// they start and end, and land exactly where today's jump does; a second
/// Z mid-zoom heads back. The zoom bar shows where the zoom is heading.
/// Needs a GPU adapter; passes without one.
#[test]
fn animated_zooms_land_exactly_where_the_jumps_do() {
    use crate::control::widgets;

    let Some(compositor) = headless_compositor() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef");
    let workspace =
        std::env::temp_dir().join(format!("desktop-zoom-ease-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let mut ui = Harness::start(&workspace.join("catalog.sqlite3"));
    ui.editor.develop.start_on(compositor);
    install_input(&ui.app, Rc::clone(&ui.editor.develop) as Rc<dyn InputHost>);
    ui.app.global::<LibraryState>().set_active(false);
    ui.editor
        .open_photo(&source, develop::Surroundings::default());
    pump_develop(&ui, "open");
    // Never rendered from here on: the software renderer cannot draw the
    // viewport's GPU texture.
    let fit = ui.editor.develop.view_states()[0].expect("view");
    pump_zoom(&ui, "settle at Fit", [Some(fit), None]);
    let token = Duration::from_millis(
        u64::try_from(ui.app.global::<crate::Metrics>().get_zoom_ease()).expect("ms"),
    );
    assert!(
        (Duration::from_millis(150)..=Duration::from_millis(250)).contains(&token),
        "{token:?}"
    );
    let gliding = !crate::motion::zoom_ease(&ui.app).is_zero();
    let app = ui.app.clone_strong();
    let input = app.global::<DevelopInput>();

    // Each gesture against the jump it replaces.
    let check = |ui: &mut Harness,
                 what: &str,
                 act: &dyn Fn(&mut Harness),
                 jump: &dyn Fn(&mut ViewState)| {
        let from = ui.editor.develop.view_states()[0].expect("view");
        let mut expected = from;
        jump(&mut expected);
        act(ui);
        let seen = pump_zoom(ui, what, [Some(expected), None]);
        let between: Vec<f64> = seen
            .iter()
            .filter_map(|views| views[0])
            .filter(|view| *view != from && *view != expected)
            .map(|view| zoom_progress(&view, &from, &expected))
            .collect();
        assert!(
            between.iter().all(|progress| (0.0..1.0).contains(progress)),
            "{what}: {between:?}"
        );
        assert!(
            between.windows(2).all(|pair| pair[0] <= pair[1]),
            "{what} eases one way: {between:?}"
        );
        if gliding {
            assert!(!between.is_empty(), "{what} glides");
        } else {
            assert!(between.is_empty(), "{what} jumps under Reduce Motion");
        }
        expected
    };
    let viewport = fit.viewport();
    let centre = (viewport.0 * 0.5, viewport.1 * 0.5);
    let full = check(&mut ui, "Z", &|ui| ui.key('z'), &|view| {
        view.toggle_at(centre)
    });
    assert_eq!(full.zoom(), 1.0);
    assert_eq!(input.get_zoom_label(), "100%");
    assert_eq!(input.get_active_preset(), "full");
    check(&mut ui, "Z back", &|ui| ui.key('z'), &|view| {
        view.toggle_at(centre)
    });
    for (letter, preset) in [
        ('2', ZoomPreset::Half),
        ('1', ZoomPreset::Full),
        ('0', ZoomPreset::Fit),
    ] {
        check(
            &mut ui,
            &format!("Cmd-{letter}"),
            &|ui| ui.shortcut(&[Key::Control], letter),
            &|view| view.apply_preset(preset),
        );
    }
    for (button, preset) in [
        ("button:100%", ZoomPreset::Full),
        ("button:1:2", ZoomPreset::Half),
        ("button:Fit", ZoomPreset::Fit),
    ] {
        check(
            &mut ui,
            button,
            &|ui| {
                let at = widgets::find(&ui.app, button)
                    .expect(button)
                    .point(0.5, 0.5);
                ui.click(at.x, at.y);
            },
            &|view| view.apply_preset(preset),
        );
    }
    assert!(ui.editor.develop.view_states()[0].unwrap().is_fit());

    // A click keeps the clicked pixel under the pointer all the way in, to
    // the last zoom used (1:2, which the Fit button left, #196).
    let (x, y, width, height) = widgets::find(&ui.app, "develop.viewport")
        .expect("viewport")
        .rect();
    let scale = f64::from(ui.app.window().scale_factor());
    let at = (x + width * 0.3, y + height * 0.4);
    let anchor = (f64::from(at.0 - x) * scale, f64::from(at.1 - y) * scale);
    let before = ui.editor.develop.view_states()[0].unwrap();
    let pixel = before.screen_to_image(anchor);
    ui.click(at.0, at.1);
    let mut clicked = before;
    clicked.toggle_to(anchor, Some(0.5));
    for views in pump_zoom(&ui, "click", [Some(clicked), None]) {
        let under = views[0].unwrap().image_to_screen(pixel);
        assert!(
            close(under, anchor, 1e-6),
            "{under:?} drifted from {anchor:?}"
        );
    }

    // Out with Z, then Z twice in quick succession: in, and back out from
    // wherever it had got to.
    let mut back = clicked;
    back.fit();
    ui.key('z');
    pump_zoom(&ui, "Z out", [Some(back), None]);
    ui.key('z');
    ui.editor.develop.pump();
    ui.key('z');
    pump_zoom(&ui, "Z, Z", [Some(back), None]);
    assert!(input.get_zoom_label().starts_with("Fit "));

    ui.editor.develop.shutdown();
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// #71: with linked panes, a zoom in one side of a comparison glides both
/// together, and both land where the jump puts them. Needs a GPU adapter;
/// passes without one.
#[test]
fn linked_compare_panes_glide_together() {
    let Some(compositor) = headless_compositor() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-compare-ease-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    ui.editor.develop.start_on(compositor);
    install_input(&ui.app, Rc::clone(&ui.editor.develop) as Rc<dyn InputHost>);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    ui.press_key(Key::Home);
    ui.shortcut(&[Key::Shift], Key::RightArrow.into());
    ui.key('c');
    assert!(ui.app.global::<CompareState>().get_linked());
    pump_compare(&ui, "compare");
    let [Some(leader), Some(candidate)] = ui.editor.develop.view_states() else {
        panic!("two panes");
    };
    pump_zoom(&ui, "settle", [Some(leader), Some(candidate)]);
    let gliding = !crate::motion::zoom_ease(&ui.app).is_zero();

    let mut zoomed = leader;
    zoomed.apply_preset(ZoomPreset::Full);
    let mut following = candidate;
    following.follow(&zoomed);
    // As the view.zoom command and the active pane's 100% button do.
    ui.app.global::<DevelopInput>().invoke_preset("full".into());
    // Both panes glide on one clock: the same start and length, each to
    // its own landing view. (Each composes at its own moment, so the
    // views they last composed may be a few milliseconds apart.)
    let [Some(left), Some(right)] = ui.editor.develop.zoom_eases() else {
        assert!(!gliding, "both panes glide");
        pump_zoom(&ui, "100%", [Some(zoomed), Some(following)]);
        return finish_compare(ui, library, &workspace);
    };
    assert_eq!((left.0, right.0), (zoomed, following), "landing views");
    assert_eq!((left.1, left.2), (right.1, right.2), "one clock");
    let seen = pump_zoom(&ui, "100%", [Some(zoomed), Some(following)]);
    let between = |pane: usize, from: &ViewState, to: &ViewState| {
        seen.iter().filter_map(|views| views[pane]).any(|view| {
            let progress = zoom_progress(&view, from, to);
            progress > 0.0 && progress < 1.0
        })
    };
    assert!(
        between(0, &leader, &zoomed) && between(1, &candidate, &following),
        "both panes pass through views in between: {seen:?}"
    );
    finish_compare(ui, library, &workspace);
}

fn finish_compare(ui: Harness, library: Rc<RefCell<LibraryController>>, workspace: &Path) {
    ui.editor.develop.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(workspace);
}

/// #103: with the develop pool running, swapping linked sides (S), and
/// picking the candidate (Tab, Return, which swaps), opened the
/// prefetched photo while the pool was still borrowed, and syncing the
/// panes panicked. So did Pick after an unlinked swap and relinking. The
/// pool needs a GPU adapter; the check passes without one.
#[test]
fn compare_swap_and_pick_with_linked_panes_on_the_develop_pool() {
    let Some(compositor) = headless_compositor() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-compare-pool-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    ui.editor.develop.start_on(compositor);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let compare = app.global::<CompareState>();
    let ids = grid_ids(&library);
    let open = |ui: &Harness| ui.editor.edits.borrow().photo_id().cloned();
    let pair = |ui: &Harness| (open(ui), ui.editor.candidate());
    let both =
        |select: usize, candidate: usize| (Some(ids[select].clone()), Some(ids[candidate].clone()));
    let flag_of = |index: usize| {
        library
            .borrow()
            .culling_of(&ids[index])
            .expect("culling")
            .flag
    };

    ui.press_key(Key::Home);
    ui.shortcut(&[Key::Shift], Key::RightArrow.into());
    ui.key('c');
    assert_eq!(pair(&ui), both(0, 1));
    assert!(compare.get_linked());
    pump_compare(&ui, "compare");

    // S with linked panes.
    ui.key('s');
    assert_eq!(pair(&ui), both(1, 0));
    pump_compare(&ui, "swap");
    ui.key('s');
    assert_eq!(pair(&ui), both(0, 1));
    pump_compare(&ui, "swap back");

    // Tab, Return: the candidate wins, which swaps.
    ui.press_key(Key::Tab);
    assert_eq!(compare.get_active_pane(), 1);
    ui.press_key(Key::Return);
    assert_eq!(flag_of(1), Flag::Picked);
    assert_eq!(pair(&ui), both(1, 2));
    assert_eq!(compare.get_active_pane(), 0);
    pump_compare(&ui, "switch and pick");

    // Unlinked, a swap makes the candidate side active; Return after
    // relinking picks it, which swaps with linked panes.
    ui.key('l');
    assert!(!compare.get_linked());
    ui.key('s');
    assert_eq!(pair(&ui), both(2, 1));
    assert_eq!(compare.get_active_pane(), 1);
    pump_compare(&ui, "unlinked swap");
    ui.key('l');
    assert!(compare.get_linked());
    ui.press_key(Key::Return);
    assert_eq!(pair(&ui), both(1, 2));
    pump_compare(&ui, "relinked pick");

    // #106: D on the candidate side opens it in Develop (a swap, then the
    // end of the comparison); C from Develop compares again; Esc ends in
    // the grid with the pair selected.
    ui.press_key(Key::Tab);
    ui.key('d');
    assert!(!compare.get_active());
    assert!(!app.global::<LibraryState>().get_active());
    assert_eq!(pair(&ui), (Some(ids[2].clone()), None));
    pump_develop(&ui, "develop the candidate");
    ui.key('c');
    assert!(compare.get_active());
    pump_compare(&ui, "compare from Develop");
    ui.press_key(Key::Escape);
    assert!(!compare.get_active());
    assert!(app.global::<LibraryState>().get_active());
    assert_eq!(library.borrow().selection_ids().len(), 2);
    ui.editor.develop.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// One pass of the bench: open `folder`, scroll while it indexes, report.
fn bench_pass(ui: &mut Harness, library: &RefCell<LibraryController>, folder: &Path, label: &str) {
    let opened = Instant::now();
    library.borrow_mut().open_folder(folder).expect("open");
    let mut first_ready = None;
    let mut frames = Vec::new();
    let mut direction = 1.0;
    let deadline = opened + Duration::from_secs(120);
    while Instant::now() < deadline {
        let frame = Instant::now();
        library.borrow_mut().drain();
        if first_ready.is_some() {
            // Wheel-scroll the grid half a row per frame, bouncing at the ends.
            let before = ui.app.global::<LibraryState>().get_viewport_y();
            ui.dispatch(WindowEvent::PointerScrolled {
                position: LogicalPosition::new(400.0, 400.0),
                delta_x: 0.0,
                delta_y: -90.0 * direction,
            });
            if ui.app.global::<LibraryState>().get_viewport_y() == before {
                direction = -direction;
            }
        }
        ui.render();
        if first_ready.is_some() {
            frames.push(frame.elapsed());
        } else if !ready_tiles(&ui.app).is_empty() {
            first_ready = Some(opened.elapsed());
        }
        if library.borrow().is_idle() && first_ready.is_some() && frames.len() > 120 {
            break;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    let scanned = opened.elapsed();
    frames.sort();
    let percentile = |p: usize| frames[(frames.len() - 1) * p / 100].as_secs_f64() * 1e3;
    eprintln!(
        "bench {label}: {} photos; first thumbnail drawn in the grid after {:.0} ms; \
         idle after {:.2} s; {} frames while scrolling: p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms",
        library.borrow().photos().len(),
        first_ready.expect("a thumbnail").as_secs_f64() * 1e3,
        scanned.as_secs_f64(),
        frames.len(),
        percentile(50),
        percentile(95),
        percentile(100),
    );
}

/// Pastes a strong edit (white balance, exposure, saturation -100) onto
/// every photo, like syncing an edit to all (#108), and scrolls until every
/// thumbnail is developed: how long the paste blocks, how long until every
/// thumbnail shows it, and the frame cost meanwhile.
fn bench_sync(ui: &mut Harness, library: &RefCell<LibraryController>) {
    let ids: Vec<PhotoId> = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.id.clone())
        .collect();
    let mut edit = develop_settings::Adjustments::default();
    edit.white_balance.mode = develop_settings::WhiteBalanceMode::Custom;
    edit.white_balance.temperature_k = 8000.0;
    edit.light.exposure_ev = 1.0;
    edit.color.saturation = -100.0;
    let transfer = develop_settings::SettingsTransfer::new(
        edit,
        [
            develop_settings::Section::WhiteBalance,
            develop_settings::Section::Light,
            develop_settings::Section::Color,
        ],
    );
    let pasted = Instant::now();
    library
        .borrow_mut()
        .paste_settings(&ids, &transfer, "Paste Settings")
        .expect("paste");
    let blocked = pasted.elapsed();
    let mut frames = Vec::new();
    let mut visible_done = None;
    let mut direction = 1.0;
    let deadline = pasted + Duration::from_secs(900);
    while Instant::now() < deadline {
        let frame = Instant::now();
        library.borrow_mut().drain();
        let before = ui.app.global::<LibraryState>().get_viewport_y();
        ui.dispatch(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(400.0, 400.0),
            delta_x: 0.0,
            delta_y: -90.0 * direction,
        });
        if ui.app.global::<LibraryState>().get_viewport_y() == before {
            direction = -direction;
        }
        ui.render();
        frames.push(frame.elapsed());
        if visible_done.is_none() && library.borrow().developed_count() > 0 {
            visible_done = Some(pasted.elapsed());
        }
        if library.borrow().is_idle() && library.borrow().developed_count() >= ids.len() {
            break;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    let developed = library.borrow().developed_count();
    frames.sort();
    let percentile = |p: usize| frames[(frames.len() - 1) * p / 100].as_secs_f64() * 1e3;
    eprintln!(
        "bench sync: pasted onto {} photos in {:.1} ms; first developed thumbnail after {:.0} ms; \
         {developed} developed after {:.2} s; {} frames meanwhile: p50 {:.2} ms, p95 {:.2} ms, \
         max {:.2} ms",
        ids.len(),
        blocked.as_secs_f64() * 1e3,
        visible_done.unwrap_or_default().as_secs_f64() * 1e3,
        pasted.elapsed().as_secs_f64(),
        frames.len(),
        percentile(50),
        percentile(95),
        percentile(100),
    );
    assert_eq!(developed, ids.len(), "every thumbnail developed");
}

/// Measures the Library on a large folder with the software renderer
/// (a pessimistic stand-in for the GPU-composited window):
/// `PHOTO_WORKFLOW_LIBRARY_BENCH=/path/to/folder cargo test --release \
///  -p photo-workflow-desktop library_bench -- --ignored --nocapture`.
/// The catalog and cache go to a temp dir; the folder is only read. After
/// the cold and warm passes it syncs an edit to every photo
/// ([`bench_sync`]) and scrolls the developed thumbnails after a relaunch.
#[test]
#[ignore = "needs PHOTO_WORKFLOW_LIBRARY_BENCH=<folder>"]
fn library_bench() {
    let folder = PathBuf::from(
        std::env::var_os("PHOTO_WORKFLOW_LIBRARY_BENCH").expect("PHOTO_WORKFLOW_LIBRARY_BENCH"),
    );
    let workspace =
        std::env::temp_dir().join(format!("desktop-library-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    browse::show_grid(&ui.app, &library);
    bench_pass(&mut ui, &library, &folder, "cold");
    // A fresh controller has no decoded thumbnails, like a relaunch.
    library.borrow_mut().shutdown();
    drop(library);
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    browse::show_grid(&ui.app, &library);
    bench_pass(&mut ui, &library, &folder, "warm");
    bench_sync(&mut ui, &library);
    library.borrow_mut().shutdown();
    drop(library);
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    browse::show_grid(&ui.app, &library);
    bench_pass(&mut ui, &library, &folder, "developed");
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// A folder of `count` photos: hard links to (or copies of) the fixtures.
fn many_photos(folder: &Path, count: usize) {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let sources = [
        "pentax-k10d-iso100.pef",
        "fujifilm-x-pro2-iso500-compressed.raf",
    ];
    std::fs::create_dir_all(folder).expect("folder");
    for index in 0..count {
        let source = fixtures.join(sources[index % sources.len()]);
        let extension = source.extension().expect("extension");
        let link = folder
            .join(format!("photo-{index:03}"))
            .with_extension(extension);
        if std::fs::hard_link(&source, &link).is_err() {
            std::fs::copy(&source, &link).expect("copy");
        }
    }
}

#[test]
fn library_round_trip_keeps_the_scroll_position_and_selection() {
    let workspace =
        std::env::temp_dir().join(format!("desktop-library-scroll-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    let folder = workspace.join("photos");
    many_photos(&folder, 40);
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&folder).expect("open");
    browse::show_grid(&ui.app, &library);
    // Rows arrive as files are found; thumbnails may still be pending.
    let deadline = Instant::now() + Duration::from_secs(60);
    while library.borrow().photos().len() < 40 {
        library.borrow_mut().drain();
        ui.render();
        assert!(Instant::now() < deadline, "discovery timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    assert!(
        state.get_content_height() > HEIGHT as f32 + 400.0,
        "scrollable"
    );

    // Scroll the grid with the wheel, away from the selected first photo.
    for _ in 0..4 {
        ui.dispatch(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(400.0, 400.0),
            delta_x: 0.0,
            delta_y: -90.0,
        });
        ui.render();
    }
    let scrolled = state.get_viewport_y();
    assert!(scrolled < -300.0, "{scrolled}");
    let visible: Vec<LibraryTile> = state
        .get_tiles()
        .iter()
        .filter(|tile| {
            let top = tile.y + scrolled;
            tile.shown && top >= 0.0 && top + state.get_cell_height() <= 600.0
        })
        .collect();
    let target = visible[visible.len() / 2].index;
    assert!(target > 0, "a photo further down the grid: {target}");
    let id = library.borrow().photos()[target as usize].id.clone();

    // Double-click it into Develop, then come back with Esc.
    state.invoke_tile_activated(target);
    ui.render();
    assert_eq!(
        state.get_viewport_y(),
        scrolled,
        "a visible photo opens in place"
    );
    assert!(!state.get_active());
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&id));
    for _ in 0..3 {
        library.borrow_mut().drain();
        ui.render();
    }
    ui.press_key(Key::Escape);
    ui.render();
    assert!(state.get_active());
    assert_eq!(state.get_viewport_y(), scrolled, "same scroll position");
    assert_eq!(library.borrow().selected_id(), Some(&id));
    assert_eq!(selected_tile(&ui.app), Some(target));
    ui.snapshot("library-3-returned");

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

const SESSION_PHOTOS: usize = 120;

/// A long Library session holds no more than [`open_files::BUDGET`]
/// descriptors and lets go of them all at the end (#180):
/// [`long_library_session`], in a process of its own so the count is the
/// session's alone.
///
/// [`open_files::BUDGET`]: crate::open_files::BUDGET
#[test]
fn a_long_library_session_stays_within_the_open_file_budget() {
    let mut command = std::process::Command::new(std::env::current_exe().expect("the test binary"));
    command.args([
        "ui_check::long_library_session",
        "--exact",
        "--ignored",
        "--test-threads=1",
        "--nocapture",
    ]);
    let output = run_within(command, SESSION_LIMIT).unwrap_or_else(|failed| panic!("{failed}"));
    let (stdout, stderr) = (
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(output.status.success(), "{stdout}\n{stderr}");
    assert!(stdout.contains("1 passed"), "the session ran: {stdout}");
    for line in stderr
        .lines()
        .filter(|line| line.starts_with("open files:"))
    {
        eprintln!("{line}");
    }
}

/// How long the long session may take before it counts as hung (#309); it
/// takes well under a minute on a quiet machine.
const SESSION_LIMIT: Duration = Duration::from_secs(900);

/// Runs `command` to completion, or for at most `limit`: past it the child
/// is killed and the error holds what it wrote so far. The child is not
/// waited for after the kill (it may be stuck in the kernel), only polled
/// briefly.
fn run_within(
    mut command: std::process::Command,
    limit: Duration,
) -> Result<std::process::Output, String> {
    use std::io::Read;
    use std::process::Stdio;
    use std::sync::Mutex;

    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("could not start {command:?}: {error}"))?;
    let collect = |pipe: Option<Box<dyn Read + Send>>| {
        let written = Arc::new(Mutex::new(Vec::new()));
        let reader = pipe.map(|mut pipe| {
            let written = Arc::clone(&written);
            std::thread::spawn(move || {
                let mut chunk = [0u8; 8192];
                while let Ok(read @ 1..) = pipe.read(&mut chunk) {
                    written.lock().unwrap().extend_from_slice(&chunk[..read]);
                }
            })
        });
        (written, reader)
    };
    let (stdout, stdout_reader) = collect(
        child
            .stdout
            .take()
            .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
    );
    let (stderr, stderr_reader) = collect(
        child
            .stderr
            .take()
            .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
    );
    let written = |buffer: &Mutex<Vec<u8>>| buffer.lock().unwrap().clone();

    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                for reader in [stdout_reader, stderr_reader].into_iter().flatten() {
                    let _ = reader.join();
                }
                return Ok(std::process::Output {
                    status,
                    stdout: written(&stdout),
                    stderr: written(&stderr),
                });
            }
            Ok(None) if started.elapsed() < limit => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) => break,
            Err(error) => return Err(format!("could not wait for {command:?}: {error}")),
        }
    }
    let killed = child.kill();
    let gone = Instant::now() + Duration::from_secs(2);
    while Instant::now() < gone && matches!(child.try_wait(), Ok(None)) {
        std::thread::sleep(Duration::from_millis(20));
    }
    // Whatever was in flight when it died.
    std::thread::sleep(Duration::from_millis(100));
    Err(format!(
        "{command:?} ran past {limit:?} and was killed ({killed:?})\n\
         --- stdout ---\n{}\n--- stderr ---\n{}",
        String::from_utf8_lossy(&written(&stdout)),
        String::from_utf8_lossy(&written(&stderr)),
    ))
}

#[test]
fn a_hanging_child_fails_within_its_limit() {
    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", "echo started; echo trouble >&2; exec sleep 60"]);
    let started = Instant::now();
    let failed = run_within(command, Duration::from_secs(1)).expect_err("the child hangs");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
    assert!(failed.contains("ran past"), "{failed}");
    assert!(failed.contains("started"), "its stdout: {failed}");
    assert!(failed.contains("trouble"), "its stderr: {failed}");

    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", "echo done"]);
    let output = run_within(command, Duration::from_secs(30)).expect("a quick child");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "done\n");
}

/// [`SESSION_PHOTOS`] photos indexed, scrolled through, a run of them
/// opened in Develop and back, and an edit pasted onto them, which
/// develops their thumbnails; then the app shuts the Library down.
#[test]
#[ignore = "run in a process of its own by a_long_library_session_stays_within_the_open_file_budget"]
fn long_library_session() {
    use crate::open_files;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let Some(baseline) = open_files::count() else {
        eprintln!("open files: not counted on this platform");
        return;
    };
    let (peak, stop) = (
        Arc::new(AtomicUsize::new(baseline)),
        Arc::new(AtomicBool::new(false)),
    );
    let sampler = std::thread::spawn({
        let (peak, stop) = (peak.clone(), stop.clone());
        move || {
            while !stop.load(Ordering::Relaxed) {
                if let Some(count) = open_files::count() {
                    peak.fetch_max(count, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    });

    let workspace =
        std::env::temp_dir().join(format!("desktop-long-session-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    let folder = workspace.join("photos");
    many_photos(&folder, SESSION_PHOTOS);
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    settings_sync::install(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&folder).expect("open");
    browse::show_grid(&ui.app, &library);
    let settle = |ui: &mut Harness, what: &str, done: &dyn Fn(&LibraryController) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(300);
        loop {
            library.borrow_mut().drain();
            ui.render();
            if done(&library.borrow()) {
                return;
            }
            assert!(Instant::now() < deadline, "{what} timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    settle(&mut ui, "indexing", &|library| {
        library.photos().len() == SESSION_PHOTOS && library.is_idle()
    });
    let indexed = peak.load(Ordering::Relaxed);

    // Down the grid with the wheel, to the end.
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    for _ in 0..60 {
        ui.dispatch(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(400.0, 400.0),
            delta_x: 0.0,
            delta_y: -120.0,
        });
        library.borrow_mut().drain();
        ui.render();
    }
    assert!(state.get_viewport_y() < -1000.0, "scrolled down the grid");

    // A run of photos in Develop and back.
    for index in (0..SESSION_PHOTOS).step_by(10) {
        state.invoke_tile_activated(index as i32);
        ui.render();
        assert!(!state.get_active(), "photo {index} opens in Develop");
        for _ in 0..3 {
            library.borrow_mut().drain();
            ui.render();
        }
        ui.press_key(Key::Escape);
        ui.render();
        assert!(state.get_active(), "back to the grid");
    }

    // An edit pasted onto every photo (a dozen in an unoptimised build):
    // each thumbnail is developed, and the developed cache trimmed.
    let pasted = if cfg!(debug_assertions) {
        12
    } else {
        SESSION_PHOTOS
    };
    ui.press_key(Key::Home);
    ui.key('d');
    ui.app.set_controls_enabled(true);
    ui.app.set_loading(false);
    ui.app.invoke_focus_current();
    app.invoke_control_changed(ControlId::EXPOSURE.as_str().into(), 1.0);
    app.invoke_control_released(ControlId::EXPOSURE.as_str().into());
    ui.press_key(Key::Escape);
    ui.shortcut(&[Key::Control, Key::Shift], 'c');
    ui.press_key(Key::Return);
    let ids: Vec<_> = library.borrow().photos()[..pasted]
        .iter()
        .map(|photo| photo.id.clone())
        .collect();
    library.borrow_mut().select_ids(&ids, &ids[0]);
    ui.shortcut(&[Key::Control, Key::Shift], 'v');
    settle(&mut ui, "developing the pasted edit", &|library| {
        library.is_idle() && library.developed_count() == pasted
    });

    library.borrow_mut().shutdown();
    drop(state);
    drop((library, app, ui));
    let _ = std::fs::remove_dir_all(&workspace);
    stop.store(true, Ordering::Relaxed);
    sampler.join().expect("the sampler");
    let (peak, end) = (
        peak.load(Ordering::Relaxed),
        open_files::count().expect("the count"),
    );
    eprintln!(
        "open files: {baseline} at the start, {indexed} at most while indexing \
         {SESSION_PHOTOS} photos, {peak} at most in the whole session (budget {}), \
         {end} after shutdown",
        open_files::BUDGET
    );
    assert!(peak <= open_files::BUDGET, "peak {peak}");
    assert!(
        end <= baseline + 2,
        "held after shutdown: {end} vs {baseline}"
    );
}

/// Quitting while a folder is still indexing must not hang, and it must
/// leave the catalog consistent: every photo is either indexed, with its
/// thumbnail on disk, or still pending for the next scan.
#[test]
fn library_shutdown_during_indexing_joins_promptly_and_keeps_the_catalog_consistent() {
    use catalog_sqlite::{Availability, IndexState, Library, PhotoFilter};

    const COPIES: usize = 16;
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace =
        std::env::temp_dir().join(format!("desktop-library-quit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    let folder = workspace.join("photos");
    std::fs::create_dir_all(&folder).expect("workspace");
    // Enough photos that the scan is still running at shutdown. Hard links
    // (or APFS clones) take no space and the indexer only reads them.
    let originals = [
        "fujifilm-gfx-50r-iso100-compressed.raf",
        "fujifilm-x-pro2-iso500-compressed.raf",
        "pentax-k10d-iso100.pef",
    ];
    for copy in 0..COPIES {
        for name in originals {
            let (source, target) = (
                fixtures.join(name),
                folder.join(format!("{copy:02}-{name}")),
            );
            if std::fs::hard_link(&source, &target).is_err() {
                std::fs::copy(&source, &target).expect("copy fixture");
            }
        }
    }
    let total = COPIES * originals.len();
    let catalog = workspace.join("catalog.sqlite3");
    let cache_dir = workspace.join("cache");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: cache_dir.clone(),
    };

    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&folder).expect("open");
    browse::show_grid(&ui.app, &library);
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        library.borrow_mut().drain();
        ui.render();
        let (count, indexed) = {
            let library = library.borrow();
            let photos = library.photos();
            let indexed = photos
                .iter()
                .any(|photo| photo.index_state == IndexState::Indexed);
            (photos.len(), indexed)
        };
        if indexed {
            assert_eq!(count, total, "the walk registered every photo");
            break;
        }
        assert!(Instant::now() < deadline, "indexing never started");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!library.borrow().is_idle(), "the scan is still running");

    // What the app does after its event loop returns.
    let started = Instant::now();
    library.borrow_mut().shutdown();
    let joined = started.elapsed();
    eprintln!("library shutdown during indexing joined in {joined:?}");
    // Each worker finishes the RAW it is on: ~0.1 s optimised, a few
    // seconds in an unoptimised test build.
    let budget = Duration::from_secs(if cfg!(debug_assertions) { 30 } else { 2 });
    assert!(joined < budget, "shutdown took {joined:?}");
    // Late wake-ups and drains after shutdown are harmless.
    library.borrow_mut().drain();
    ui.render();

    let reopened = Library::open(&catalog).expect("reopen the catalog");
    let root = reopened.recent_roots(1).expect("roots").remove(0);
    let photos = reopened
        .photos_under(&root.path, &PhotoFilter::default())
        .expect("photos");
    assert_eq!(photos.len(), total);
    let store = library_index::ThumbnailStore::new(&cache_dir);
    let (mut indexed, mut pending) = (0, 0);
    for photo in &photos {
        // A cancelled scan never takes photos offline.
        assert_eq!(photo.availability, Availability::Online, "{photo:?}");
        match photo.index_state {
            IndexState::Indexed => {
                indexed += 1;
                assert!(photo.metadata.is_some(), "{photo:?}");
                let thumbnail = photo.thumbnail.as_ref().expect("indexed with a thumbnail");
                assert!(store.contains(thumbnail), "{photo:?}");
            }
            IndexState::Pending => {
                pending += 1;
                assert!(photo.thumbnail.is_none(), "{photo:?}");
            }
            state => panic!("unexpected {state:?} for {}", photo.path.display()),
        }
    }
    eprintln!("at shutdown: {indexed} indexed, {pending} pending of {total}");
    assert!(
        indexed > 0 && pending > 0,
        "{indexed} indexed, {pending} pending"
    );
    // Thumbnails are written to a temporary file and renamed into place.
    let mut stack = vec![store.root().to_path_buf()];
    while let Some(directory) = stack.pop() {
        for entry in std::fs::read_dir(&directory).expect("cache dir") {
            let path = entry.expect("cache entry").path();
            if path.is_dir() {
                stack.push(path);
            } else {
                assert_ne!(
                    path.extension().and_then(|extension| extension.to_str()),
                    Some("tmp"),
                    "partial thumbnail {}",
                    path.display()
                );
            }
        }
    }

    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

fn export_files(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .map(|entries| {
            entries
                .map(|entry| {
                    entry
                        .expect("entry")
                        .file_name()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn finish_export(ui: &mut Harness, export: &RefCell<export::ExportController>) {
    let deadline = Instant::now() + Duration::from_secs(600);
    while !export.borrow_mut().drain() {
        ui.render();
        assert!(Instant::now() < deadline, "the export timed out");
        std::thread::sleep(Duration::from_millis(20));
    }
    ui.render();
}

#[test]
fn export_dialog_validates_exports_in_the_background_and_remembers() {
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-export-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let out = workspace.join("out");

    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    let export = export::install(&ui.app, &library, &ui.editor);
    export.borrow_mut().run_at_normal_priority();
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let state = app.global::<ExportState>();
    let sources: Vec<PathBuf> = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.path.clone())
        .collect();
    let stem = |index: usize| {
        sources[index]
            .file_stem()
            .expect("stem")
            .to_string_lossy()
            .into_owned()
    };

    // Develop the first photo +1 EV; it is exported with that setting.
    ui.key('d');
    ui.app
        .invoke_control_changed(ControlId::EXPOSURE.as_str().into(), 1.0);
    ui.app
        .invoke_control_released(ControlId::EXPOSURE.as_str().into());
    assert_eq!(ui.exposure(), 1.0);

    // In Develop, File > Export… exports the open photo.
    ui.shortcut(&[Key::Control, Key::Shift], 'E');
    ui.render();
    assert!(state.get_dialog_open(), "Shift-Cmd-E opens the dialog");
    assert_eq!(state.get_title(), "Export 1 Photo");
    ui.press_key(Key::Escape);
    ui.render();
    assert!(!state.get_dialog_open(), "Esc closes it");
    assert!(
        !app.global::<LibraryState>().get_active(),
        "and stays in Develop"
    );

    // In the Library it exports the selection, with stored settings.
    ui.press_key(Key::Escape);
    ui.shortcut(&[Key::Control], 'a');
    let (jobs, left_out) = export::jobs(&ui.app, &library, &ui.editor);
    assert!(left_out.is_empty(), "{left_out:?}");
    let exposures: Vec<f32> = jobs.iter().map(|job| job.edits.exposure.stops()).collect();
    assert_eq!(exposures, [1.0, 0.0, 0.0]);
    ui.shortcut(&[Key::Control, Key::Shift], 'E');
    ui.render();
    assert!(state.get_dialog_open());
    assert_eq!(state.get_title(), "Export 3 Photos");
    assert_eq!(state.get_note(), "");
    assert_eq!(state.get_problem(), "Choose a destination folder.");
    ui.snapshot("export-1-dialog");

    // The picker cannot run headless: choose the folder as it would.
    export.borrow_mut().set_folder(out.clone());
    assert_eq!(state.get_problem(), "");
    state.set_size_mode(1);
    state.set_long_edge("zero".into());
    state.invoke_edited();
    assert!(
        state.get_problem().contains("long edge"),
        "{}",
        state.get_problem()
    );
    state.set_long_edge("256".into());
    state.set_template("../{original}".into());
    state.invoke_edited();
    assert!(
        state.get_problem().contains("File name"),
        "{}",
        state.get_problem()
    );
    state.set_template("{original}-web".into());
    state.set_quality(80);
    state.invoke_edited();
    assert_eq!(state.get_problem(), "");
    assert_eq!(state.get_example(), format!("{}-web.jpg", stem(0)));

    // Export runs in the background; the strip shows progress.
    state.invoke_start();
    ui.render();
    assert!(!state.get_dialog_open());
    assert!(state.get_running() && state.get_status_visible());
    assert!(export.borrow().is_running());
    finish_export(&mut ui, &export);
    assert!(!state.get_running());
    assert_eq!(state.get_progress_label(), "Exported 3 photos to out");
    ui.snapshot("export-2-done");
    let expected: Vec<String> = {
        let mut names: Vec<String> = (0..3)
            .map(|index| format!("{}-web.jpg", stem(index)))
            .collect();
        names.sort();
        names
    };
    assert_eq!(export_files(&out), expected);
    for name in &expected {
        let image = image::open(out.join(name)).expect("jpeg");
        assert_eq!(image.width().max(image.height()), 256, "{name}");
    }
    state.invoke_dismiss_status();
    assert!(!state.get_status_visible());

    // The choices are remembered, also by the next launch.
    let remembered = export::ExportSettings {
        folder: Some(out.clone()),
        size: render_core::export::ExportSize::LongEdge(256),
        quality: 80,
        template: "{original}-web".to_owned(),
        policy: render_core::export::OverwritePolicy::Number,
        metadata: true,
        strip_gps: false,
        keywords: render_core::export::KeywordExport::WithHierarchy,
        sharpening: render_core::export::OutputSharpening::OFF,
    };
    assert_eq!(export.borrow().settings(), &remembered);
    assert_eq!(
        export::ExportController::new(&ui.app, Some(&catalog)).settings(),
        &remembered
    );

    // Skip keeps the existing files.
    state.invoke_open();
    assert_eq!(state.get_long_edge(), "256");
    assert_eq!(state.get_template(), "{original}-web");
    state.set_policy(0);
    state.invoke_start();
    finish_export(&mut ui, &export);
    assert!(
        state.get_progress_label().contains("3 skipped"),
        "{}",
        state.get_progress_label()
    );
    assert_eq!(export_files(&out), expected);

    // Cancel stops the batch and leaves no partial file behind.
    state.invoke_open();
    state.set_policy(1);
    state.invoke_start();
    state.invoke_cancel_export();
    finish_export(&mut ui, &export);
    assert!(
        state.get_progress_label().starts_with("Export cancelled"),
        "{}",
        state.get_progress_label()
    );
    let files = export_files(&out);
    assert!(
        files
            .iter()
            .all(|name| !name.starts_with(render_core::export::TEMP_PREFIX)),
        "{files:?}"
    );
    assert!(files.len() < 6, "{files:?}");

    export.borrow_mut().shutdown();
    library.borrow_mut().shutdown();
    drop(export);
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Export profiles, path templates and File ▸ Export with (#298): saving
/// "Web & sharing" in the dialog with a live example, editing, renaming
/// and deleting profiles, exporting two photos with the profile from the
/// menu without the dialog (`YYYYMMDD-<stem>.jpg`, long edge 2000), and a
/// missing or read-only folder opening the dialog with the problem shown.
/// "Web & sharing" sharpens for Screen at Standard (#300), whose Custom
/// sliders show only for Custom.
#[test]
fn export_profiles_and_export_with() {
    use crate::control::widgets;
    use i_slint_core::window::WindowInner;
    use serde_json::json;
    use slint::Model;

    let fixtures = three_fixtures();
    let workspace = std::env::temp_dir().join(format!(
        "desktop-export-profiles-check-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let data = workspace.join("data");
    let web = workspace.join("Pictures").join("Web");
    std::fs::create_dir_all(&web).expect("folder");

    let mut ui = Harness::start(&catalog);
    ui.editor.presets.borrow_mut().set_root(Some(&data));
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    let export = export::install(&ui.app, &library, &ui.editor);
    export.borrow_mut().run_at_normal_priority();
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let state = app.global::<ExportState>();
    let commands = Rc::clone(&ui.editor.commands);
    let names = |state: &ExportState| -> Vec<String> {
        state
            .get_profile_names()
            .iter()
            .map(|name| name.to_string())
            .collect()
    };
    // Each photo's stem and capture date from the catalog, as `{date}`
    // reads it: YYYYMMDD in the camera's own time.
    let photos: Vec<(PhotoId, String, String)> = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| {
            let capture = photo
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.capture_time.clone())
                .expect("the fixtures have capture times");
            let digits: String = capture.chars().filter(char::is_ascii_digit).collect();
            let stem = photo.path.file_stem().expect("stem").to_string_lossy();
            (photo.id.clone(), stem.into_owned(), digits[..8].to_owned())
        })
        .collect();
    let named = |index: usize| format!("{}-{}.jpg", photos[index].2, photos[index].1);

    // No profiles yet: File ▸ Export with shows a disabled hint.
    assert!(names(&state).is_empty());
    assert!(!commands.is_enabled("export.with_profile"));
    let _ = submenu_item(
        &mut ui,
        "File",
        "Export with",
        "Save a profile in File ▸ Export…",
    );
    WindowInner::from_pub(app.window()).close_all_popups();
    ui.render();

    // Two photos selected; the dialog has the profile row and the
    // template field with its live example.
    library
        .borrow_mut()
        .select_ids(&[photos[0].0.clone(), photos[1].0.clone()], &photos[0].0);
    ui.render();
    ui.shortcut(&[Key::Control, Key::Shift], 'E');
    ui.render();
    assert!(state.get_dialog_open());
    assert_eq!(state.get_title(), "Export 2 Photos");
    assert!(state.get_profiles_available());
    assert_eq!(state.get_profile_index(), 0);
    assert_eq!(state.get_template(), "{original}");
    assert_eq!(state.get_example(), format!("{}.jpg", photos[0].1));
    export.borrow_mut().set_folder(web.clone());
    state.set_size_mode(1);
    state.set_long_edge("2000".into());
    state.set_strip_gps(true);
    for (template, problem) in [
        ("../{original}", "'..'"),
        ("/tmp/{original}", "start with '/'"),
        ("{YYYY}//{original}", "empty"),
        ("{YYYY}/.cache/{original}", "start with '.'"),
        ("{nope}-{original}", "{nope} is not a token"),
        ("{original", "not matched"),
    ] {
        state.set_template(template.into());
        state.invoke_edited();
        let shown = state.get_problem();
        assert!(
            shown.starts_with("File name:") && shown.contains(problem),
            "{template}: {shown}"
        );
    }
    let (year, month) = (&photos[0].2[..4], &photos[0].2[4..6]);
    state.set_template("{YYYY}/{YYYY}-{MM}/{date}-{original}".into());
    state.invoke_edited();
    assert_eq!(state.get_problem(), "");
    assert_eq!(
        state.get_example(),
        format!("{year}/{year}-{month}/{}", named(0))
    );
    state.set_template("{date}-{original}".into());
    state.invoke_edited();
    assert_eq!(state.get_example(), named(0));

    // Save As… names a new profile in place of the menu, and chooses it.
    let click = |ui: &mut Harness, id: &str| {
        let widget = widgets::find(&app, id).unwrap_or_else(|error| panic!("{id}: {error}"));
        let at = widget.point(0.5, 0.5);
        ui.click(at.x, at.y);
        ui.render();
    };
    let problems = widgets::unlabelled(&app);
    assert!(problems.is_empty(), "{problems:#?}");
    for id in [
        "export.profile",
        "export.profile.save",
        "export.profile.update",
        "export.profile.rename",
        "export.profile.delete",
        "export.template",
    ] {
        assert!(widgets::find(&app, id).is_ok(), "{id}");
    }

    // Sharpening (#300): Off, and its level waits; for Screen at
    // Standard, Custom shows the sliders, starting from Standard's values.
    assert_eq!(state.get_sharpen_mode(), 0);
    assert!(widgets::find(&app, "slider.export.sharpen_amount").is_err());
    click(&mut ui, "export.sharpen");
    click(&mut ui, "export.sharpen.1");
    assert_eq!(state.get_sharpen_mode(), 1);
    assert_eq!(state.get_sharpen_level(), 1);
    ui.snapshot("export-sharpening");
    click(&mut ui, "export.sharpen_level");
    click(&mut ui, "export.sharpen_level.3");
    assert_eq!(state.get_sharpen_level(), 3);
    for id in [
        "slider.export.sharpen_amount",
        "slider.export.sharpen_radius",
        "slider.export.sharpen_threshold",
    ] {
        assert!(widgets::find(&app, id).is_ok(), "{id}");
    }
    assert_eq!(
        (
            state.get_sharpen_amount(),
            state.get_sharpen_radius(),
            state.get_sharpen_threshold()
        ),
        (70.0, 0.7, 2.0)
    );
    let problems = widgets::unlabelled(&app);
    assert!(problems.is_empty(), "{problems:#?}");
    ui.snapshot("export-sharpening-custom");
    // Back to Standard: its fixed values, and no sliders.
    state.set_sharpen_amount(120.0);
    state.invoke_choose_sharpen_level(1);
    ui.render();
    assert_eq!(state.get_sharpen_amount(), 70.0);
    assert!(widgets::find(&app, "slider.export.sharpen_amount").is_err());

    click(&mut ui, "export.profile.save");
    assert_eq!(state.get_naming_profile(), 1);
    assert!(widgets::find(&app, "export.profile").is_err());
    type_text(&ui, "Web & sharing");
    ui.press_key(Key::Return);
    ui.render();
    assert!(state.get_dialog_open(), "Return saves, and does not export");
    assert_eq!(state.get_naming_profile(), 0);
    assert_eq!(names(&state), ["Web & sharing"]);
    assert_eq!(state.get_profile_index(), 1);
    assert!(!state.get_profile_modified());
    assert_eq!(state.get_profile_note(), "");
    ui.snapshot("export-profile-dialog");
    let saved = export::profiles::Profiles::load(&data.join(export::profiles::FILE_NAME));
    let profile = &saved.list()[0];
    assert_eq!(profile.name, "Web & sharing");
    assert_eq!(
        profile.settings,
        export::ExportSettings {
            folder: Some(web.clone()),
            size: render_core::export::ExportSize::LongEdge(2000),
            template: "{date}-{original}".to_owned(),
            strip_gps: true,
            sharpening: render_core::export::OutputSharpening::screen(
                render_core::export::SharpenLevel::Standard
            ),
            ..export::ExportSettings::default()
        }
    );
    assert_eq!(
        state.get_profile_summary(),
        "2000 px, JPEG 90, Sharpen for Screen (Standard)"
    );

    // Custom values from a command choose Custom, from the level before.
    commands
        .execute("export.profile.update", &json!({ "sharpen_amount": 90 }))
        .expect("update");
    assert_eq!(state.get_sharpen_level(), 3);
    assert_eq!(
        (
            state.get_sharpen_amount(),
            state.get_sharpen_radius(),
            state.get_sharpen_threshold()
        ),
        (90.0, 0.7, 2.0)
    );
    assert_eq!(
        state.get_profile_summary(),
        "2000 px, JPEG 90, Sharpen for Screen (Custom 90%, 0.7 px, 2)"
    );
    // A Custom value with `sharpen` `off` is refused before any choice
    // changes.
    let fields = |state: &ExportState| {
        (
            state.get_size_mode(),
            state.get_long_edge(),
            state.get_template(),
            state.get_metadata(),
            state.get_strip_gps(),
            state.get_keywords_mode(),
            (state.get_sharpen_mode(), state.get_sharpen_level()),
            state.get_example(),
            state.get_profile_modified(),
        )
    };
    let before = fields(&state);
    assert!(
        commands
            .execute(
                "export.start",
                &json!({
                    "size": "1000",
                    "template": "{original}-small",
                    "metadata": false,
                    "strip_gps": false,
                    "keywords": "leaves",
                    "sharpen": "off",
                    "sharpen_radius": 1.0,
                })
            )
            .is_err()
    );
    assert_eq!(fields(&state), before, "nothing changed");
    assert!(!export.borrow().is_running());
    commands
        .execute(
            "export.profile.update",
            &json!({ "sharpen": "screen", "sharpen_level": "standard" }),
        )
        .expect("update");
    assert_eq!(state.get_sharpen_level(), 1);
    assert_eq!(state.get_sharpen_amount(), 70.0);

    // Edited fields no longer match it until it is updated.
    state.set_quality(80);
    state.invoke_edited();
    assert!(state.get_profile_modified());
    ui.snapshot("export-profile-edited");
    assert_eq!(state.invoke_update_profile(), "");
    assert!(!state.get_profile_modified());
    state.set_quality(90);
    state.invoke_edited();
    assert!(state.get_profile_modified());
    commands
        .execute("export.profile.update", &json!({}))
        .expect("update");
    assert!(!state.get_profile_modified());

    // A second profile: names are unique, it renames, choosing one fills
    // the fields, and deleting keeps them.
    assert!(
        commands
            .execute("export.profile.save", &json!({ "name": "web & SHARING" }))
            .is_err()
    );
    assert!(state.get_profile_note().contains("already"));
    commands
        .execute("export.start", &json!({ "size": "64" }))
        .expect("start");
    finish_export(&mut ui, &export);
    state.invoke_dismiss_status();
    state.invoke_open();
    assert_eq!(
        state.get_profile_index(),
        1,
        "the profile last exported with"
    );
    assert_eq!(state.get_long_edge(), "64");
    assert!(
        state.get_profile_modified(),
        "remembered with a 64-pixel edge"
    );
    state.set_size_mode(0);
    commands
        .execute(
            "export.profile.save",
            &json!({ "name": "Print", "sharpen": "off" }),
        )
        .expect("save");
    assert_eq!(
        state.get_profile_summary(),
        "Original size, JPEG 90, No output sharpening"
    );
    commands
        .execute("export.profile.rename", &json!({ "name": "Print shop" }))
        .expect("rename");
    assert_eq!(names(&state), ["Web & sharing", "Print shop"]);
    click(&mut ui, "export.profile");
    ui.snapshot("export-profile-chooser");
    WindowInner::from_pub(app.window()).close_all_popups();
    ui.render();
    assert!(state.get_dialog_open());
    commands
        .execute("export.profile.choose", &json!({ "name": "web & sharing" }))
        .expect("choose");
    assert_eq!(state.get_size_mode(), 1);
    assert_eq!(state.get_long_edge(), "2000");
    assert_eq!(state.get_template(), "{date}-{original}");
    assert_eq!(
        (state.get_sharpen_mode(), state.get_sharpen_level()),
        (1, 1)
    );
    commands
        .execute("export.profile.choose", &json!({ "name": "Print shop" }))
        .expect("choose");
    assert_eq!(state.get_size_mode(), 0);
    assert_eq!(state.get_sharpen_mode(), 0);
    commands
        .execute("export.profile.delete", &json!({}))
        .expect("delete");
    assert_eq!(names(&state), ["Web & sharing"]);
    assert_eq!(state.get_profile_index(), 0);
    assert_eq!(state.get_size_mode(), 0, "the fields stay");
    ui.press_key(Key::Escape);
    ui.render();
    assert!(!state.get_dialog_open());
    for file in std::fs::read_dir(&web).expect("folder").flatten() {
        std::fs::remove_file(file.path()).expect("clean");
    }
    let remembered = export.borrow().settings().clone();

    // File ▸ Export with ▸ Web & sharing exports at once, no dialog.
    assert!(commands.is_enabled("export.with_profile"));
    let (at, _) = submenu_item(&mut ui, "File", "Export with", "Web & sharing");
    ui.snapshot("export-with-menu");
    ui.click(at.x, at.y);
    ui.render();
    assert!(!state.get_dialog_open());
    assert!(export.borrow().is_running());
    finish_export(&mut ui, &export);
    assert_eq!(
        state.get_progress_label(),
        "Exported 2 photos with “Web & sharing” to Web"
    );
    let mut expected = vec![named(0), named(1)];
    expected.sort();
    assert_eq!(export_files(&web), expected);
    for name in &expected {
        let image = image::open(web.join(name)).expect("jpeg");
        assert_eq!(image.width().max(image.height()), 2000, "{name}");
    }
    assert_eq!(
        export.borrow().settings(),
        &remembered,
        "Export with leaves the dialog's remembered choices"
    );
    state.invoke_dismiss_status();

    // A missing folder opens the dialog with the profile and the problem;
    // its Export creates the folder.
    std::fs::remove_dir_all(&web).expect("remove");
    commands
        .execute("export.with_profile", &json!({ "name": "Web & sharing" }))
        .expect("export with");
    ui.render();
    assert!(state.get_dialog_open());
    assert!(!export.borrow().is_running());
    assert_eq!(state.get_profile_index(), 1);
    assert!(!state.get_profile_modified());
    assert_eq!(state.get_problem(), "");
    assert!(
        state.get_folder_note().contains("“Web” is missing"),
        "{}",
        state.get_folder_note()
    );
    ui.snapshot("export-with-missing-folder");
    state.invoke_start();
    finish_export(&mut ui, &export);
    assert_eq!(export_files(&web), expected);
    state.invoke_dismiss_status();

    // A folder that cannot be written to is a problem that disables
    // Export.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let locked = workspace.join("Locked");
        std::fs::create_dir_all(&locked).expect("folder");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).expect("lock");
        let mut profiles =
            export::profiles::Profiles::load(&data.join(export::profiles::FILE_NAME));
        let mut settings = profiles.list()[0].settings.clone();
        settings.folder = Some(locked.clone());
        profiles.add("Locked", settings).expect("add");
        profiles
            .save(&data.join(export::profiles::FILE_NAME))
            .expect("save");
        export.borrow_mut().reload_profiles();
        if export::check_folder(&locked) != export::FolderCheck::Ready {
            commands
                .execute("export.with_profile", &json!({ "index": 1 }))
                .expect("export with");
            assert!(state.get_dialog_open());
            assert_eq!(state.get_profile_index(), 2);
            assert!(
                state.get_problem().contains("cannot be written"),
                "{}",
                state.get_problem()
            );
            assert!(!commands.is_enabled("export.start"));
            ui.press_key(Key::Escape);
        }
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("unlock");
    }

    // The file changed on disk since the menu was built: Export with goes
    // by the name the menu shows, never by its old position, and a
    // profile that is gone exports nothing.
    let profiles_path = data.join(export::profiles::FILE_NAME);
    let web_settings = export::profiles::Profiles::load(&profiles_path)
        .list()
        .iter()
        .find(|profile| profile.name == "Web & sharing")
        .expect("Web & sharing")
        .settings
        .clone();
    let decoy = workspace.join("Decoy");
    std::fs::create_dir_all(&decoy).expect("folder");
    let mut decoy_settings = web_settings.clone();
    decoy_settings.folder = Some(decoy.clone());
    decoy_settings.template = "decoy-{original}".to_owned();
    let mut edited = export::profiles::Profiles::default();
    edited.add("Decoy", decoy_settings).expect("add");
    edited.add("Web & sharing", web_settings).expect("add");
    edited.save(&profiles_path).expect("save");
    assert_eq!(
        names(&state)[0],
        "Web & sharing",
        "the menu is not read again yet"
    );
    for file in std::fs::read_dir(&web).expect("folder").flatten() {
        std::fs::remove_file(file.path()).expect("clean");
    }
    commands
        .execute("export.with_profile", &json!({ "index": 0 }))
        .expect("export with");
    ui.render();
    assert!(!state.get_dialog_open());
    finish_export(&mut ui, &export);
    assert_eq!(
        state.get_progress_label(),
        "Exported 2 photos with “Web & sharing” to Web"
    );
    assert_eq!(export_files(&web), expected);
    assert!(export_files(&decoy).is_empty(), "never the decoy");
    assert_eq!(names(&state), ["Decoy", "Web & sharing"], "read again");
    state.invoke_dismiss_status();
    let mut gone = export::profiles::Profiles::default();
    gone.add(
        "Decoy",
        export::profiles::Profiles::load(&profiles_path).list()[0]
            .settings
            .clone(),
    )
    .expect("add");
    gone.save(&profiles_path).expect("save");
    commands
        .execute("export.with_profile", &json!({ "index": 1 }))
        .expect("export with");
    ui.render();
    assert!(!state.get_dialog_open());
    assert!(!export.borrow().is_running());
    assert_eq!(
        state.get_progress_label(),
        "The export profile “Web & sharing” no longer exists"
    );
    assert!(export_files(&decoy).is_empty(), "nothing exported");
    assert_eq!(names(&state), ["Decoy"]);
    state.invoke_dismiss_status();

    // A file from a newer version is used but not changed.
    std::fs::write(
        data.join(export::profiles::FILE_NAME),
        r#"{"version": 2, "profiles": [{"name": "Web & sharing", "size": 2000, "format": "avif"}]}"#,
    )
    .expect("write");
    state.invoke_open();
    assert_eq!(names(&state), ["Web & sharing"]);
    assert!(state.get_profiles_read_only());
    assert!(state.get_profile_note().contains("newer"));
    assert!(
        commands
            .execute("export.profile.save", &json!({ "name": "Other" }))
            .is_err()
    );
    let kept = std::fs::read_to_string(data.join(export::profiles::FILE_NAME)).expect("read");
    assert!(kept.contains("avif"));
    ui.press_key(Key::Escape);

    export.borrow_mut().shutdown();
    library.borrow_mut().shutdown();
    drop(export);
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// One tag of an exported file as exiftool reads it, list items split;
/// `None` when exiftool is not installed.
fn exiftool_list(path: &Path, tag: &str) -> Option<Vec<String>> {
    let output = std::process::Command::new("exiftool")
        .args(["-s3", "-sep", "␞", "-charset", "iptc=UTF8"])
        .arg(format!("-{tag}"))
        .arg(path)
        .output()
        .ok()?;
    assert!(output.status.success(), "exiftool on {}", path.display());
    let text = String::from_utf8(output.stdout).expect("UTF-8");
    let text = text.trim_end_matches('\n');
    Some(if text.is_empty() {
        Vec::new()
    } else {
        text.split('␞').map(str::to_owned).collect()
    })
}

/// Export with the keyword hierarchy (#228, step 3): a Lightroom-style
/// tree, `Places › Denmark › Copenhagen` with Denmark left out of exports
/// and København a synonym, and a private `to print`, exports as the
/// design says with each Keywords choice, read back with `raw-loader` and
/// (when installed) exiftool; the choice is remembered and fits the
/// dialog.
#[test]
fn export_writes_keywords_with_their_hierarchy_or_leaves_only() {
    use serde_json::json;

    let fixtures = three_fixtures();
    let workspace = std::env::temp_dir().join(format!(
        "desktop-export-keywords-check-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    let export = export::install(&ui.app, &library, &ui.editor);
    export.borrow_mut().run_at_normal_priority();
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let state = app.global::<ExportState>();
    let commands = Rc::clone(&ui.editor.commands);
    let id = |path: &str| -> i64 {
        library
            .borrow()
            .keyword_named(path)
            .unwrap_or_else(|error| panic!("{error}"))
            .value()
    };

    ui.press_key(Key::Home);
    commands
        .execute(
            "library.keyword.assign",
            &json!({ "keywords": "Places > Denmark > Copenhagen, to print" }),
        )
        .expect("assign");
    for edit in [
        json!({ "keyword": id("Denmark"), "export": false }),
        json!({ "keyword": id("to print"), "export": false }),
        json!({ "keyword": id("Copenhagen"), "synonyms": "København" }),
    ] {
        commands
            .execute("library.keyword.edit", &edit)
            .expect("edit");
    }

    // The dialog's Keywords choice: With hierarchy by default, inside the
    // window.
    ui.shortcut(&[Key::Control, Key::Shift], 'E');
    ui.render();
    assert!(state.get_dialog_open());
    assert_eq!(state.get_title(), "Export 1 Photo");
    assert_eq!(state.get_keywords_mode(), 0);
    let choice = crate::control::widgets::find(&app, "export.keywords").expect("Keywords");
    let start = crate::control::widgets::find(&app, "export.start").expect("Export");
    let (_, y, _, height) = start.rect();
    assert!(
        y + height <= HEIGHT as f32,
        "the dialog fits: {y} + {height}"
    );
    assert!(choice.rect().1 < y);
    ui.snapshot("export-keywords-dialog");
    let out = workspace.join("out");
    export.borrow_mut().set_folder(out.clone());
    state.set_size_mode(1);
    state.set_long_edge("64".into());
    state.invoke_edited();
    state.invoke_start();
    finish_export(&mut ui, &export);
    let files = export_files(&out);
    assert_eq!(files.len(), 1, "{files:?}");
    let hierarchy = out.join(&files[0]);

    // Leaves only, from the control channel; remembered.
    state.invoke_dismiss_status();
    state.invoke_open();
    let leaves_out = workspace.join("leaves");
    std::fs::create_dir_all(&leaves_out).expect("folder");
    commands
        .execute(
            "export.choose_folder",
            &json!({ "path": leaves_out.display().to_string() }),
        )
        .expect("folder");
    assert!(
        commands
            .execute("export.start", &json!({ "keywords": "all" }))
            .is_err(),
        "an unknown choice is refused"
    );
    commands
        .execute("export.start", &json!({ "keywords": "leaves" }))
        .expect("start");
    finish_export(&mut ui, &export);
    let files = export_files(&leaves_out);
    assert_eq!(files.len(), 1, "{files:?}");
    let leaves = leaves_out.join(&files[0]);
    assert_eq!(
        export.borrow().settings().keywords,
        render_core::export::KeywordExport::LeavesOnly
    );
    assert_eq!(
        export::ExportController::new(&ui.app, Some(&catalog))
            .settings()
            .keywords,
        render_core::export::KeywordExport::LeavesOnly
    );

    for (file, subjects, paths) in [
        (
            &hierarchy,
            &["Copenhagen", "Places", "København"][..],
            &["Places"][..],
        ),
        (&leaves, &["Copenhagen"][..], &[][..]),
    ] {
        let bytes = std::fs::read(file).expect("exported");
        let read = raw_loader::read_jpeg_metadata(&bytes).embedded;
        assert_eq!(read.keywords, subjects, "{}", file.display());
        assert_eq!(read.hierarchical_keywords, paths, "{}", file.display());
        for private in [&b"Denmark"[..], b"to print"] {
            assert!(
                !bytes.windows(private.len()).any(|window| window == private),
                "{} holds {}",
                file.display(),
                String::from_utf8_lossy(private)
            );
        }
        for (tag, expected) in [
            ("XMP-dc:Subject", subjects),
            ("XMP-lr:HierarchicalSubject", paths),
            ("IPTC:Keywords", subjects),
        ] {
            match exiftool_list(file, tag) {
                Some(found) => assert_eq!(found, expected, "exiftool {tag} {}", file.display()),
                None => eprintln!("SKIPPED: exiftool is not installed"),
            }
        }
    }

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// #32: the full window registers every command with its parameters, each
/// key binding fits its command, and running commands by id (as the menus,
/// keys and the control channel do) changes the same state.
#[test]
fn commands_are_listed_and_drive_the_library_and_develop() {
    use serde_json::{Value, json};

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-commands-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    let installed = install_library(&ui.app, &library, &ui.editor);
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);

    // Introspection: every bound command exists and its key's parameters
    // fit it; develop.set lists every develop control with its range.
    let listed = commands.describe();
    let listed = listed.as_array().expect("a list");
    let find = |id: &str| {
        listed
            .iter()
            .find(|command| command["id"] == id)
            .unwrap_or_else(|| panic!("{id} is not listed"))
    };
    for binding in commands.bindings() {
        assert!(commands.contains(binding.command), "{binding:?}");
        commands
            .check_binding(binding)
            .unwrap_or_else(|error| panic!("{binding:?}: {error}"));
    }
    for id in [
        "develop.set",
        "develop.reset",
        "edit.undo",
        "edit.redo",
        "cull.flag",
        "view.zoom",
        "nav.step",
        "crop.toggle",
        "crop.rotate",
        "settings.copy",
        "settings.paste",
        "settings.sync",
        "develop.reset_all",
        "develop.reset_geometry",
        "develop.update_process",
        "export.choose_folder",
        "export.start",
        "library.compare",
        "compare.end",
        "compare.develop",
        "compare.switch",
        "library.survey",
        "survey.end",
        "survey.develop",
        "survey.move",
        "survey.activate",
        "survey.remove",
        "view.develop",
        "view.loupe",
        "view.side_panel",
        "view.toggle_panels",
    ] {
        find(id);
    }
    let exposure = ControlId::EXPOSURE.as_str();
    let set = find("develop.set");
    let params = set["params"].as_array().expect("params");
    for spec in develop_settings::CONTROLS {
        assert!(
            params.iter().any(|param| param["name"] == spec.id.as_str()),
            "{} is a develop.set parameter",
            spec.id.as_str()
        );
    }
    let exposure_param = params
        .iter()
        .find(|param| param["name"] == exposure)
        .expect("exposure is a develop.set parameter");
    assert_eq!(
        (&exposure_param["min"], &exposure_param["max"]),
        (&json!(-5.0), &json!(5.0))
    );
    assert_eq!(find("edit.undo")["menu"], "Edit");
    assert!(
        find("cull.flag")["keys"]
            .as_array()
            .is_some_and(|keys| keys.len() == 15),
        "P, X and U in the grid, in Compare, in Survey, in the Loupe and in Develop"
    );
    // Shift+Tab hides every panel: a key that needs Shift says so.
    assert!(
        find("view.toggle_panels")["keys"]
            .as_array()
            .is_some_and(|keys| keys.iter().any(|key| key["shift"] == true)),
        "Shift+Tab is listed with Shift"
    );

    // The Library: open a folder by path, move, extend, cull, undo.
    run("library.open_folder", json!({ "path": fixtures })).expect("open folder");
    wait_for_grid(&mut ui, &library, 3);
    let ids = grid_ids(&library);
    let state_of = |index: usize| library.borrow().culling_of(&ids[index]).expect("culling");
    run("library.move", json!({ "to": "end" })).expect("move");
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));
    run("library.move", json!({ "to": "left", "extend": true })).expect("extend");
    assert_eq!(library.borrow().selection_ids(), ids[1..].to_vec());
    run("cull.flag", json!({ "flag": "pick" })).expect("pick");
    assert_eq!(
        (state_of(1).flag, state_of(2).flag),
        (Flag::Picked, Flag::Picked)
    );
    run("edit.undo", Value::Null).expect("undo in the grid");
    assert_eq!(state_of(1).flag, Flag::Unflagged, "the Library's step");
    run("library.collapse", Value::Null).expect("collapse");
    assert_eq!(library.borrow().selection_ids(), vec![ids[1].clone()]);
    assert_eq!(
        run("library.collapse", Value::Null),
        Err(commands::CommandError::Disabled("library.collapse".into()))
    );

    // Indices beyond the grid are refused, not ignored (#109).
    let failed = |result| matches!(result, Err(commands::CommandError::Failed { .. }));
    let invalid = |result| matches!(result, Err(commands::CommandError::InvalidParams { .. }));
    assert!(failed(run("library.select", json!({ "index": 3 }))));
    assert!(failed(run("nav.open", json!({ "index": 99 }))));
    assert_eq!(library.borrow().selection_ids(), vec![ids[1].clone()]);

    // The filter (#109): toggled or set by part, cleared first.
    let shown = || grid_ids(&library);
    let bar = || app.global::<LibraryState>().get_filter();
    run("cull.rate", json!({ "stars": 2 })).expect("rate");
    run("library.filter", json!({ "rating": 2, "on": true })).expect("set");
    run("library.filter", json!({ "rating": 2, "on": true })).expect("again");
    assert_eq!((shown(), bar().min_rating), (vec![ids[1].clone()], 2));
    assert!(failed(run("library.select", json!({ "index": 1 }))));
    run("library.select", json!({ "index": 0 })).expect("the shown photo");
    run("library.filter", json!({ "rating": 2 })).expect("toggle off");
    assert_eq!(shown(), ids);
    run("library.filter", json!({ "flag": "unflagged" })).expect("toggle on");
    run("library.filter", json!({ "flag": "pick" })).expect("toggle on");
    assert!(bar().unflagged && bar().picked && !bar().rejected);
    run("library.filter", json!({ "flag": "pick", "on": false })).expect("off");
    assert!(bar().unflagged && !bar().picked);
    run(
        "library.filter",
        json!({ "clear": true, "label": "red", "unreviewed": false }),
    )
    .expect("clear, then red");
    assert!(bar().red && !bar().unflagged && !bar().unreviewed);
    assert!(shown().is_empty());
    assert!(failed(run("library.select", json!({ "index": 0 }))));
    assert!(failed(run("library.filter", json!({}))));
    assert!(failed(run("library.filter", json!({ "on": true }))));
    assert!(failed(run("library.filter", json!({ "clear": false }))));
    assert!(invalid(run("library.filter", json!({ "rating": 6 }))));
    assert!(invalid(run("library.filter", json!({ "flag": "none" }))));
    assert!(invalid(run("library.filter", json!({ "label": "purple" }))));
    run("library.filter", json!({ "clear": true })).expect("clear");
    assert!(!bar().active);
    assert_eq!(shown(), ids);
    run("library.select", json!({ "index": 1 })).expect("select");
    assert_eq!(find("library.filter")["menu"], "View > Filter");

    // Develop-only commands refuse in the grid; parameters are checked
    // first.
    assert_eq!(
        run("develop.set", json!({ exposure: 1.0 })),
        Err(commands::CommandError::Disabled("develop.set".into()))
    );
    assert!(matches!(
        run("develop.set", json!({ exposure: 9.0 })),
        Err(commands::CommandError::InvalidParams { .. })
    ));
    assert!(matches!(
        run("no.such", Value::Null),
        Err(commands::CommandError::Unknown(_))
    ));

    // Develop: settings, one step per command, and the photo's history
    // behind Edit > Undo.
    run("library.open", Value::Null).expect("open in Develop");
    assert!(!app.global::<LibraryState>().get_active());
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[1]));
    // Never rendered on a GPU, so nothing opens: enable the controls.
    app.set_controls_enabled(true);
    app.set_loading(false);
    run("develop.set", json!({ exposure: 0.75 })).expect("set exposure");
    assert_eq!((ui.exposure(), ui.steps()), (0.75, (1, 1)));
    run(
        "develop.set",
        json!({ exposure: 1.25, ControlId::TINT.as_str(): 12.0 }),
    )
    .expect("set two controls");
    assert_eq!((ui.exposure(), ui.steps()), (1.25, (2, 2)), "one step");
    run("edit.undo", Value::Null).expect("undo in Develop");
    assert_eq!((ui.exposure(), ui.steps()), (0.75, (1, 2)));
    run("edit.redo", Value::Null).expect("redo in Develop");
    run("develop.reset", json!({ "control": exposure })).expect("reset");
    assert_eq!((ui.exposure(), ui.steps()), (0.0, (3, 3)));
    // Controls added to the registry later (tone, color) come for free.
    run(
        "develop.set",
        json!({
            ControlId::CONTRAST.as_str(): 20.0,
            ControlId::VIBRANCE.as_str(): -15.0,
        }),
    )
    .expect("set tone and color");
    let committed = ui.editor.edits.borrow().document().committed().clone();
    let value = |id: ControlId| {
        develop_settings::control(id.as_str())
            .expect("a registered control")
            .get(&committed.adjustments)
    };
    assert_eq!(
        (
            value(ControlId::CONTRAST),
            value(ControlId::VIBRANCE),
            ui.steps()
        ),
        (20.0, -15.0, (4, 4))
    );
    run("develop.white_balance", json!({ "mode": "as_shot" })).expect("as shot");
    assert_eq!(
        ui.editor.edits.borrow().white_balance_mode(),
        develop_settings::WhiteBalanceMode::AsShot
    );
    run("crop.rotate", json!({ "clockwise": true })).expect("rotate");
    let turns = || {
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .geometry
            .quarter_turns
    };
    assert_eq!(turns(), 1);
    // Perspective and distortion (#121) are registry controls too: one
    // step, and they travel in the geometry with the quarter turn.
    let (steps_before, _) = ui.steps();
    run(
        "develop.set",
        json!({
            ControlId::PERSPECTIVE_VERTICAL.as_str(): -40.0,
            ControlId::DISTORTION.as_str(): 20.0,
        }),
    )
    .expect("set perspective and distortion");
    let geometry = ui
        .editor
        .edits
        .borrow()
        .document()
        .committed()
        .adjustments
        .geometry;
    assert_eq!(geometry.warp_sliders(), [-40.0, 0.0, 20.0]);
    assert_eq!(
        (geometry.quarter_turns, ui.steps().0),
        (1, steps_before + 1)
    );
    assert!(matches!(
        run(
            "develop.set",
            json!({ ControlId::PERSPECTIVE_HORIZONTAL.as_str(): 101.0 })
        ),
        Err(commands::CommandError::InvalidParams { .. })
    ));
    run(
        "develop.reset",
        json!({ "control": ControlId::PERSPECTIVE_VERTICAL.as_str() }),
    )
    .expect("reset vertical");
    run(
        "develop.reset",
        json!({ "control": ControlId::DISTORTION.as_str() }),
    )
    .expect("reset distortion");
    assert_eq!(ui.editor.edits.borrow().geometry().warp_sliders(), [0.0; 3]);
    run("view.before", Value::Null).expect("before");
    assert!(app.global::<SettingsSync>().get_showing_before());
    run("view.before", Value::Null).expect("after");
    assert!(!app.global::<SettingsSync>().get_showing_before());

    // Zoom presets reach the view (stood in for here: no GPU).
    let presets = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&presets);
    app.global::<DevelopInput>()
        .on_preset(move |preset| log.borrow_mut().push(preset.to_string()));
    run("view.zoom", json!({ "preset": "full" })).expect("zoom");
    assert!(run("view.zoom", json!({ "preset": "huge" })).is_err());
    assert_eq!(*presets.borrow(), ["full"]);

    // Culling and stepping in Develop.
    run("cull.rate", json!({ "stars": 4 })).expect("rate");
    assert_eq!(state_of(1).rating, 4);
    run("nav.step", json!({ "delta": 1 })).expect("next");
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[2]));
    run("nav.step", json!({ "delta": -1 })).expect("previous");
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[1]));
    app.set_controls_enabled(true);
    // A key runs the same command.
    app.invoke_focus_current();
    ui.key('7');
    assert_eq!(state_of(1).color_label, ColorLabel::Yellow);

    // Settings and export open their dialogs; a second Export… refuses
    // while one is open.
    run("settings.copy", Value::Null).expect("copy");
    assert!(app.global::<SettingsSync>().get_dialog_open());
    app.global::<SettingsSync>().invoke_cancel();
    run("export.open", Value::Null).expect("export dialog");
    assert!(app.global::<ExportState>().get_dialog_open());
    assert_eq!(
        run("export.open", Value::Null),
        Err(commands::CommandError::Disabled("export.open".into()))
    );
    app.global::<ExportState>().invoke_close_dialog();

    run("view.grid", Value::Null).expect("grid");
    assert!(app.global::<LibraryState>().get_active());

    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Opens `menu` in the menu bar Slint draws when there is no native one
/// and returns where its item `title` is and whether it shows a check
/// mark. The menu stays open.
fn menu_item(ui: &mut Harness, menu: &str, title: &str) -> (LogicalPosition, bool) {
    use crate::control::widgets;

    let bar = widgets::list(&ui.app)
        .into_iter()
        .find(|widget| widget.label.as_deref() == Some(menu))
        .unwrap_or_else(|| panic!("no {menu} menu"));
    let at = bar.point(0.5, 0.5);
    ui.click(at.x, at.y);
    ui.render();
    popup_item(ui, title).unwrap_or_else(|| panic!("no {title} in the {menu} menu"))
}

/// Like [`menu_item`], for the item `title` of the submenu `submenu`: opens
/// it and leaves both open.
fn submenu_item(
    ui: &mut Harness,
    menu: &str,
    submenu: &str,
    title: &str,
) -> (LogicalPosition, bool) {
    let (at, _) = menu_item(ui, menu, submenu);
    ui.click(at.x, at.y);
    ui.render();
    popup_item(ui, title).unwrap_or_else(|| panic!("no {title} in {menu} ▸ {submenu}"))
}

/// Where the item `title` of the newest open menu is, and whether it shows
/// a check mark.
fn popup_item(ui: &Harness, title: &str) -> Option<(LogicalPosition, bool)> {
    use i_slint_core::accessibility::AccessibleStringProperty;
    use i_slint_core::item_tree::ItemRc;
    use i_slint_core::window::{PopupWindowLocation, WindowInner};
    use std::ops::ControlFlow;

    let inner = WindowInner::from_pub(ui.app.window());
    let popups = inner.active_popups();
    let popup = popups.last().expect("no menu is open");
    let PopupWindowLocation::ChildWindow(origin) = popup.location else {
        panic!("the menu is a top-level window");
    };
    // An entry's row is an optional check mark, its title and its keys.
    let mut previous = String::new();
    let mut found = None;
    ItemRc::new_root(popup.component.clone()).visit_descendants(|item| {
        let Some(label) = item.accessible_string_property(AccessibleStringProperty::Label) else {
            return ControlFlow::Continue(());
        };
        if item.is_visible() && label.as_str() == title {
            let geometry = item.geometry();
            let corner = item.map_to_window(geometry.origin);
            found = Some((
                LogicalPosition::new(
                    origin.x + corner.x + geometry.size.width / 2.0,
                    origin.y + corner.y + geometry.size.height / 2.0,
                ),
                previous == "✓",
            ));
            return ControlFlow::Break(());
        }
        previous = label.to_string();
        ControlFlow::Continue(())
    });
    found
}

/// View ▸ Before / After shows a check mark while the before look
/// shows, whether the menu or the Y key (or its \ alias) toggled it
/// (#111, #106): activating a checkable item must not leave its check mark
/// behind.
#[test]
fn before_after_menu_check_mark_follows_menu_and_key() {
    use i_slint_core::window::WindowInner;

    let workspace =
        std::env::temp_dir().join(format!("desktop-before-menu-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let mut ui = Harness::new(&workspace.join("catalog.sqlite3"), &source);
    const TITLE: &str = "Before / After  (Y)";
    let checked = |ui: &mut Harness| {
        let (_, checked) = menu_item(ui, "View", TITLE);
        WindowInner::from_pub(ui.app.window()).close_all_popups();
        ui.render();
        checked
    };
    let showing = |ui: &Harness| ui.app.global::<SettingsSync>().get_showing_before();
    let choose = |ui: &mut Harness| {
        let (at, _) = menu_item(ui, "View", TITLE);
        ui.click(at.x, at.y);
        ui.render();
    };
    assert!(!showing(&ui));
    assert!(!checked(&mut ui));

    choose(&mut ui);
    assert!(showing(&ui), "the menu shows the before look");
    assert!(checked(&mut ui));
    ui.key('y');
    ui.render();
    assert!(!showing(&ui), "Y shows the edit again");
    assert!(!checked(&mut ui), "the check mark follows the key");

    ui.key('\\');
    ui.render();
    assert!(showing(&ui));
    assert!(checked(&mut ui), "the check mark follows the key");
    choose(&mut ui);
    assert!(!showing(&ui), "the menu shows the edit again");
    assert!(!checked(&mut ui));
    choose(&mut ui);
    assert!(showing(&ui));
    assert!(checked(&mut ui));

    // An edit ends the before look, and the check mark goes with it.
    let exposure = ControlId::EXPOSURE.as_str();
    ui.app.invoke_control_changed(exposure.into(), 1.0);
    ui.app.invoke_control_released(exposure.into());
    ui.render();
    assert!(!showing(&ui), "editing shows the edit");
    assert!(!checked(&mut ui));
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Settings window’s Appearance section (#94): Graphite by default; Warm applies live,
/// with no restart, and is remembered app-wide. The checked choices
/// follow the theme however it was chosen, and a checked item stays
/// checked when chosen again.
#[test]
fn appearance_menu_switches_the_theme_live_and_it_is_remembered() {
    use crate::appearance::Theme;

    let workspace =
        std::env::temp_dir().join(format!("desktop-appearance-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let launch = || {
        let paths = library::LibraryPaths {
            catalog: catalog.clone(),
            cache_dir: workspace.join("cache"),
        };
        let mut ui = Harness::start(&catalog);
        let library = Rc::new(RefCell::new(LibraryController::new(
            &ui.app,
            Some(paths),
            crate::ui_check::fake_mounts::fake_mounts(),
        )));
        browse::install_callbacks(&ui.app, &library, &ui.editor);
        browse::show_grid(&ui.app, &library);
        ui.render();
        (ui, library)
    };
    let checks = |ui: &mut Harness| {
        let appearance = ui.app.global::<Appearance>();
        (
            appearance.get_theme() == crate::Theme::Graphite,
            appearance.get_theme() == crate::Theme::Warm,
        )
    };
    let choose = |ui: &mut Harness, title: &str| {
        ui.editor
            .commands
            .execute(
                "appearance.theme",
                &serde_json::json!({"name": title.to_lowercase()}),
            )
            .expect("theme");
        ui.render();
    };
    let theme = |ui: &Harness| Theme::of(&ui.app);
    let background = |ui: &Harness| ui.app.global::<Palette>().get_background();
    let rgb = |hex: u32| {
        let [_, r, g, b] = hex.to_be_bytes();
        slint::Color::from_rgb_u8(r, g, b)
    };
    // A pixel of the window's own background, below the empty grid.
    let window_pixel = |ui: &Harness| ui.pixel(WIDTH / 2, HEIGHT - 4);
    let layout_file = || std::fs::read_to_string(catalog.with_extension("preferences"));

    let (mut ui, library) = launch();
    assert_eq!(theme(&ui), Theme::Graphite, "the default");
    assert_eq!(background(&ui), rgb(0x151515));
    assert_eq!(checks(&mut ui), (true, false));
    let graphite_pixel = window_pixel(&ui);

    choose(&mut ui, "Warm");
    assert_eq!(theme(&ui), Theme::Warm);
    assert_eq!(background(&ui), rgb(0x13110e), "applied live");
    assert_ne!(window_pixel(&ui), graphite_pixel, "the window repaints");
    assert_eq!(checks(&mut ui), (false, true), "the menu follows");
    choose(&mut ui, "Warm");
    assert_eq!(theme(&ui), Theme::Warm);
    assert_eq!(
        checks(&mut ui),
        (false, true),
        "a checked item stays checked"
    );
    assert!(layout_file().expect("saved").contains("appearance=warm\n"));

    // The command (and so the control channel's `ui.theme`) moves the
    // check marks too.
    ui.editor
        .commands
        .execute(
            "appearance.theme",
            &serde_json::json!({ "name": "graphite" }),
        )
        .expect("graphite");
    ui.render();
    assert_eq!(theme(&ui), Theme::Graphite);
    assert_eq!(window_pixel(&ui), graphite_pixel);
    assert_eq!(checks(&mut ui), (true, false));
    assert!(
        layout_file()
            .expect("saved")
            .contains("appearance=graphite\n")
    );
    assert!(
        ui.editor
            .commands
            .execute("appearance.theme", &serde_json::json!({ "name": "sepia" }))
            .is_err()
    );

    choose(&mut ui, "Warm");
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);

    // A relaunch on the same catalog comes back Warm (on a thread of its
    // own: Slint's platform is set once per thread).
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let (mut ui, library) = launch();
                assert_eq!(theme(&ui), Theme::Warm, "remembered");
                assert_eq!(background(&ui), rgb(0x13110e));
                assert_eq!(checks(&mut ui), (false, true));
                library.borrow_mut().shutdown();
            })
            .join()
            .expect("second launch");
    });
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Settings window’s Appearance section, Larger Text (#264) sets the type scale one step
/// larger live, through the menu or `appearance.larger_text`, and a
/// relaunch remembers it.
#[test]
fn larger_text_menu_item_switches_the_type_scale_and_it_is_remembered() {
    use crate::control::widgets;

    let workspace =
        std::env::temp_dir().join(format!("desktop-larger-text-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let launch = || {
        let paths = library::LibraryPaths {
            catalog: catalog.clone(),
            cache_dir: workspace.join("cache"),
        };
        let mut ui = Harness::start(&catalog);
        let library = Rc::new(RefCell::new(LibraryController::new(
            &ui.app,
            Some(paths),
            crate::ui_check::fake_mounts::fake_mounts(),
        )));
        browse::install_callbacks(&ui.app, &library, &ui.editor);
        browse::show_grid(&ui.app, &library);
        ui.render();
        (ui, library)
    };
    let checked = |ui: &mut Harness| ui.app.global::<Appearance>().get_larger_text();
    let choose = |ui: &mut Harness| {
        ui.editor
            .commands
            .execute("appearance.larger_text", &serde_json::json!({}))
            .expect("larger text");
        ui.render();
    };
    let sizes = |ui: &Harness| {
        let metrics = ui.app.global::<Metrics>();
        (
            metrics.get_font_sm(),
            metrics.get_font_body(),
            metrics.get_font_title(),
        )
    };
    let layout_file = || std::fs::read_to_string(catalog.with_extension("preferences"));
    let mode_width = |ui: &Harness| {
        widgets::find(&ui.app, "mode.library")
            .expect("mode")
            .rect()
            .2
    };

    let (mut ui, library) = launch();
    assert_eq!(sizes(&ui), (11.0, 12.0, 14.0), "B's scale is the default");
    assert!(!checked(&mut ui));
    let narrow = mode_width(&ui);

    choose(&mut ui);
    assert_eq!(sizes(&ui), (12.0, 13.0, 15.0), "C's scale, live");
    assert!(checked(&mut ui), "the menu follows");
    assert!(mode_width(&ui) > narrow, "the toolbar's labels grow");
    assert!(
        layout_file()
            .expect("saved")
            .contains("appearance.text=larger\n")
    );

    // The command (and so the control channel) sets it, or toggles it
    // without `enabled`.
    let run = |ui: &mut Harness, params: serde_json::Value| {
        ui.editor
            .commands
            .execute("appearance.larger_text", &params)
            .expect("larger text");
        ui.render();
    };
    run(&mut ui, serde_json::json!({ "enabled": false }));
    assert_eq!(sizes(&ui), (11.0, 12.0, 14.0));
    assert!(!checked(&mut ui));
    assert!(
        layout_file()
            .expect("saved")
            .contains("appearance.text=normal\n")
    );
    run(&mut ui, serde_json::json!({}));
    assert_eq!(sizes(&ui), (12.0, 13.0, 15.0), "toggled");
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);

    // A relaunch on the same catalog comes back larger (on a thread of its
    // own: Slint's platform is set once per thread).
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let (mut ui, library) = launch();
                assert_eq!(sizes(&ui), (12.0, 13.0, 15.0), "remembered");
                assert!(checked(&mut ui));
                library.borrow_mut().shutdown();
            })
            .join()
            .expect("second launch");
    });
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Alt/Option-dragging a Sharpening slider shows its mask or detail in the
/// viewport until release (#127), through `view.detail_preview`, and still
/// records the drag as one step; a plain drag shows the photo. View ▸ Show
/// Sharpening Mask's check mark follows the mode however it was set.
#[test]
fn alt_dragging_a_sharpening_slider_previews_its_mask_or_detail() {
    use crate::develop::{ViewPreview, detail_preview_name};
    use i_slint_core::window::WindowInner;

    let workspace =
        std::env::temp_dir().join(format!("desktop-sharpen-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let mut ui = Harness::new(&workspace.join("catalog.sqlite3"), &source);
    let mode = |ui: &Harness| detail_preview_name(ui.editor.develop.detail_preview());
    let global = |ui: &Harness| ui.app.global::<DetailPreview>().get_mode().to_string();
    // Drags `id` 40 px right, reporting the preview mid-drag.
    let drag = |ui: &mut Harness, id: &str, alt: bool| {
        let slider = scroll_panel_to(ui, id);
        let from = slider.point(0.5, 0.5);
        if alt {
            ui.dispatch(WindowEvent::KeyPressed {
                text: Key::Alt.into(),
            });
        }
        ui.press(from.x, from.y);
        let mut during = Vec::new();
        for step in 1..=4 {
            ui.wait(16);
            ui.dispatch(WindowEvent::PointerMoved {
                position: LogicalPosition::new(from.x + 10.0 * step as f32, from.y),
            });
            during.push(mode(ui));
        }
        ui.release(from.x + 40.0, from.y);
        if alt {
            ui.dispatch(WindowEvent::KeyReleased {
                text: Key::Alt.into(),
            });
        }
        ui.wait(1_000);
        ui.render();
        during
    };
    let steps = ui.steps().0;
    assert_eq!(
        drag(&mut ui, "slider.detail.sharpen_masking", true),
        ["mask"; 4]
    );
    assert_eq!(
        (mode(&ui), global(&ui).as_str()),
        ("off", "off"),
        "released"
    );
    assert_eq!(ui.steps().0, steps + 1, "an Alt-drag is still one step");
    let masking = ui
        .editor
        .edits
        .borrow()
        .document()
        .live()
        .adjustments
        .detail
        .sharpen_masking;
    assert!(masking > 0.0, "masking {masking}");
    assert_eq!(
        drag(&mut ui, "slider.detail.sharpen_amount", true),
        ["detail"; 4]
    );
    assert_eq!(
        drag(&mut ui, "slider.detail.sharpen_radius", false),
        ["off"; 4]
    );
    assert_eq!(
        drag(&mut ui, "slider.geometry.distortion", true),
        ["off"; 4]
    );
    assert_eq!(ui.steps().0, steps + 4);

    // The View menu's item and the command agree.
    const TITLE: &str = "Show Sharpening Mask";
    let checked = |ui: &mut Harness| {
        let (_, checked) = menu_item(ui, "View", TITLE);
        WindowInner::from_pub(ui.app.window()).close_all_popups();
        ui.render();
        checked
    };
    let choose = |ui: &mut Harness| {
        let (at, _) = menu_item(ui, "View", TITLE);
        ui.click(at.x, at.y);
        ui.render();
    };
    assert!(!checked(&mut ui));
    choose(&mut ui);
    assert_eq!(ui.editor.develop.detail_preview(), ViewPreview::Mask);
    assert!(checked(&mut ui));
    choose(&mut ui);
    assert_eq!(mode(&ui), "off");
    assert!(!checked(&mut ui));
    let run = |ui: &Harness, mode: &str| {
        let params = format!("{{\"mode\":\"{mode}\"}}");
        ui.app
            .global::<Commands>()
            .invoke_run("view.detail_preview".into(), params.into());
    };
    run(&ui, "detail");
    assert_eq!(mode(&ui), "detail");
    assert!(!checked(&mut ui), "the detail is not the mask");
    run(&ui, "mask");
    assert!(checked(&mut ui));
    // Opening a photo shows it, not the previous photo's mask.
    ui.editor
        .open_photo(&source, develop::Surroundings::default());
    assert_eq!((mode(&ui), global(&ui).as_str()), ("off", "off"));
    assert!(!checked(&mut ui));
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Lens ▸ Vignetting Correction and Effects ▸ Post-Crop Vignette (#189,
/// #204): their rows open from their disclosures; a drag renders the photo
/// with the new shape, and the falloff or mask shows only while Option/Alt
/// is held during it, pressed before or mid-drag (#197); `view.detail_preview`
/// and `develop.set` reach them, beyond 100 too; a collapsed Effects heading
/// names a changed vignette, a collapsed Lens heading and a closed
/// Vignetting Correction what is changed in them, and `ui.inspect` reports
/// the lens gain at the corners.
#[test]
fn vignetting_sliders_preview_their_falloff_and_effects_names_a_changed_vignette() {
    use crate::control::widgets;
    use crate::develop::detail_preview_name;

    let workspace =
        std::env::temp_dir().join(format!("desktop-vignetting-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let commands = Rc::clone(&ui.editor.commands);
    let mode = |ui: &Harness| detail_preview_name(ui.editor.develop.detail_preview());
    let drag = |ui: &mut Harness, id: &str, alt: bool| {
        let slider = scroll_panel_to(ui, id);
        let from = slider.point(0.5, 0.5);
        if alt {
            ui.dispatch(WindowEvent::KeyPressed {
                text: Key::Alt.into(),
            });
        }
        ui.press(from.x, from.y);
        let mut during = Vec::new();
        for step in 1..=4 {
            ui.wait(16);
            ui.dispatch(WindowEvent::PointerMoved {
                position: LogicalPosition::new(from.x + 10.0 * step as f32, from.y),
            });
            during.push(mode(ui));
        }
        ui.release(from.x + 40.0, from.y);
        if alt {
            ui.dispatch(WindowEvent::KeyReleased {
                text: Key::Alt.into(),
            });
        }
        ui.wait(1_000);
        ui.render();
        during
    };
    let section = |id: &str, expanded: bool| {
        commands
            .execute(
                "develop.section",
                &serde_json::json!({ "section": id, "expanded": expanded }),
            )
            .expect(id);
    };
    ui.render();
    assert!(
        widgets::find(&ui.app, "slider.lens.vignetting").is_err(),
        "closed"
    );
    for id in ["lens", "lens_vignetting", "effects", "effects_detail"] {
        section(id, true);
    }
    let steps = ui.steps().0;
    assert_eq!(
        drag(&mut ui, "slider.lens.vignetting_midpoint", false),
        ["off"; 4]
    );
    assert_eq!(
        drag(&mut ui, "slider.lens.vignetting_midpoint", true),
        ["falloff"; 4]
    );
    assert_eq!(mode(&ui), "off", "released");
    assert_eq!(drag(&mut ui, "slider.lens.vignetting", false), ["off"; 4]);
    assert_eq!(
        drag(&mut ui, "slider.lens.vignetting", true),
        ["falloff"; 4]
    );
    assert_eq!(
        drag(&mut ui, "slider.effects.vignette_feather", false),
        ["off"; 4]
    );
    assert_eq!(
        drag(&mut ui, "slider.effects.vignette", true),
        ["vignette"; 4]
    );
    assert_eq!(
        drag(&mut ui, "slider.effects.vignette_highlights", true),
        ["off"; 4]
    );
    // Option pressed and let go mid-drag shows and hides the mask.
    let slider = scroll_panel_to(&mut ui, "slider.effects.vignette_roundness");
    let from = slider.point(0.5, 0.5);
    ui.press(from.x, from.y);
    let mut during = Vec::new();
    for step in 1..=6 {
        if step == 3 {
            ui.dispatch(WindowEvent::KeyPressed {
                text: Key::Alt.into(),
            });
        }
        if step == 5 {
            ui.dispatch(WindowEvent::KeyReleased {
                text: Key::Alt.into(),
            });
        }
        ui.wait(16);
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(from.x + 8.0 * step as f32, from.y),
        });
        during.push(mode(&ui));
    }
    ui.release(from.x + 48.0, from.y);
    ui.wait(1_000);
    ui.render();
    assert_eq!(
        during,
        ["off", "off", "vignette", "vignette", "off", "off"],
        "Option mid-drag"
    );
    assert_eq!(mode(&ui), "off", "released");
    assert_eq!(ui.steps().0, steps + 8, "each drag is one step");
    let live = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .live()
            .adjustments
            .clone()
    };
    assert!(live(&ui).lens.vignetting > 0.0, "{:?}", live(&ui).lens);
    assert!(live(&ui).effects.vignette > 0.0, "{:?}", live(&ui).effects);
    let inspect = |ui: &Harness| crate::control::lens_report(&ui.editor)["vignetting"].clone();
    assert_eq!(inspect(&ui)["available"], true);
    let corner = inspect(&ui)["corner_ev"].as_f64().expect("corner");
    let expected = f64::from(live(&ui).lens.vignetting) / 50.0;
    assert!((corner - expected).abs() < 1e-6, "{corner} {expected}");

    commands
        .execute(
            "view.detail_preview",
            &serde_json::json!({ "mode": "falloff" }),
        )
        .expect("falloff");
    assert_eq!(mode(&ui), "falloff");
    commands
        .execute("view.detail_preview", &serde_json::json!({ "mode": "off" }))
        .expect("off");

    // Beyond 100 (#204): 150 is 3 EV at the corners. Closed, Vignetting
    // Correction names its amount; collapsed, Lens names it too.
    commands
        .execute(
            "develop.set",
            &serde_json::json!({ "lens.vignetting": 150.0 }),
        )
        .expect("set");
    ui.render();
    assert_eq!(live(&ui).lens.vignetting, 150.0);
    let corner = inspect(&ui)["corner_ev"].as_f64().expect("corner");
    assert!((corner - 3.0).abs() < 1e-6, "{corner}");
    section("lens_vignetting", false);
    ui.render();
    assert!(widgets::find(&ui.app, "slider.lens.vignetting").is_err());
    let group = scroll_panel_to(&mut ui, "develop.section.lens_vignetting").to_json();
    assert_eq!(group["expanded"], false, "{group}");
    assert!(
        group["description"]
            .as_str()
            .is_some_and(|text| text.contains("(changed)")),
        "{group}"
    );
    section("lens", false);
    ui.render();
    let summary = widgets::find(&ui.app, "develop.lens.summary").expect("summary");
    assert_eq!(
        summary.to_json()["label"],
        "Vignetting +150",
        "{}",
        summary.to_json()
    );
    section("lens", true);
    section("lens_vignetting", true);

    // Collapsed, Effects names a changed vignette.
    commands
        .execute(
            "develop.set",
            &serde_json::json!({ "effects.vignette": -30.0 }),
        )
        .expect("set");
    section("effects", false);
    ui.render();
    let summary = widgets::find(&ui.app, "develop.effects.summary").expect("summary");
    assert_eq!(
        summary.to_json()["label"],
        "Post-Crop Vignette -30",
        "{}",
        summary.to_json()
    );
    // The style (#197) is one step, shown in the summary and the menu.
    let steps = ui.steps().0;
    commands
        .execute(
            "develop.vignette_style",
            &serde_json::json!({ "style": "paint" }),
        )
        .expect("paint");
    ui.render();
    assert_eq!(ui.steps().0, steps + 1);
    assert_eq!(
        ui.editor.edits.borrow().vignette_style(),
        image_domain::VignetteStyle::Paint
    );
    assert_eq!(ui.app.global::<VignetteState>().get_style_index(), 1);
    let summary = widgets::find(&ui.app, "develop.effects.summary").expect("summary");
    assert_eq!(summary.to_json()["label"], "Post-Crop Vignette -30 (Paint)");
    assert!(
        commands
            .execute(
                "develop.vignette_style",
                &serde_json::json!({ "style": "overlay" }),
            )
            .is_err()
    );
    section("effects", true);
    ui.render();
    let style = scroll_panel_to(&mut ui, "develop.effects.vignette_style");
    assert_eq!(style.to_json()["value"], "Paint", "{}", style.to_json());
    commands
        .execute(
            "develop.vignette_style",
            &serde_json::json!({ "style": "exposure" }),
        )
        .expect("exposure");
    section("effects", false);
    commands
        .execute(
            "develop.set",
            &serde_json::json!({ "effects.vignette": 0.0 }),
        )
        .expect("set");
    ui.render();
    assert!(widgets::find(&ui.app, "develop.effects.summary").is_err());
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Lens ▸ Defringe (#173): its group's sub-heading opens six compact rows
/// named for themselves; `develop.defringe` sets them as one step (and
/// `reset` returns them to off); closed, the group and the collapsed Lens
/// heading name the amounts; `ui.inspect`'s lens report carries them.
#[test]
fn defringe_group_command_and_inspect_follow_the_photo() {
    use crate::control::widgets;

    let workspace =
        std::env::temp_dir().join(format!("desktop-defringe-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let commands = Rc::clone(&ui.editor.commands);
    let section = |id: &str, expanded: bool| {
        commands
            .execute(
                "develop.section",
                &serde_json::json!({ "section": id, "expanded": expanded }),
            )
            .expect(id);
    };
    let inspect = |ui: &Harness| crate::control::lens_report(&ui.editor)["defringe"].clone();
    assert_eq!(inspect(&ui)["available"], true);
    assert_eq!(inspect(&ui)["applied"], false);
    assert_eq!(inspect(&ui)["purple"]["hue_min"], 250.0);

    section("lens", true);
    ui.render();
    let group = scroll_panel_to(&mut ui, "develop.section.lens_defringe").to_json();
    assert_eq!(
        (&group["role"], &group["label"], &group["expanded"]),
        (&"button".into(), &"Defringe".into(), &false.into()),
        "{group}"
    );
    assert!(widgets::find(&ui.app, "slider.lens.defringe_purple_amount").is_err());
    section("lens_defringe", true);
    ui.render();
    for id in [
        "slider.lens.defringe_purple_amount",
        "slider.lens.defringe_purple_hue_min",
        "slider.lens.defringe_purple_hue_max",
        "slider.lens.defringe_green_amount",
        "slider.lens.defringe_green_hue_min",
        "slider.lens.defringe_green_hue_max",
    ] {
        let slider = scroll_panel_to(&mut ui, id).to_json();
        assert_eq!(slider["role"], "slider", "{slider}");
    }
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");

    let steps = ui.steps().0;
    commands
        .execute(
            "develop.defringe",
            &serde_json::json!({ "purple": 6.0, "green": 3.0, "green_hue_max": 165.0 }),
        )
        .expect("defringe");
    ui.render();
    assert_eq!(ui.steps().0, steps + 1, "one step");
    let lens = ui
        .editor
        .edits
        .borrow()
        .document()
        .live()
        .adjustments
        .lens
        .clone();
    assert_eq!(
        (
            lens.defringe_purple_amount,
            lens.defringe_green_amount,
            lens.defringe_green_hue_max
        ),
        (6.0, 3.0, 165.0)
    );
    let report = inspect(&ui);
    assert_eq!(report["applied"], true, "{report}");
    assert_eq!(report["green"]["hue_max"], 165.0, "{report}");
    assert!(
        report["radius"].as_u64().is_some_and(|radius| radius >= 1),
        "{report}"
    );
    assert_eq!(report["summary"], "Purple 6, Green 3 (hue)", "{report}");
    let slider = scroll_panel_to(&mut ui, "slider.lens.defringe_purple_amount").to_json();
    assert_eq!(slider["value"], 6.0, "{slider}");
    assert!(
        commands
            .execute("develop.defringe", &serde_json::json!({}))
            .is_err(),
        "nothing to set"
    );

    section("lens_defringe", false);
    ui.render();
    let group = scroll_panel_to(&mut ui, "develop.section.lens_defringe").to_json();
    assert!(
        group["description"]
            .as_str()
            .is_some_and(|text| text.contains("(changed)")),
        "{group}"
    );
    section("lens", false);
    ui.render();
    let summary = widgets::find(&ui.app, "develop.lens.summary").expect("summary");
    assert_eq!(
        summary.to_json()["label"],
        "Defringe Purple 6, Green 3 (hue)",
        "{}",
        summary.to_json()
    );

    commands
        .execute("develop.defringe", &serde_json::json!({ "reset": true }))
        .expect("reset");
    ui.render();
    assert_eq!(inspect(&ui)["applied"], false);
    assert!(
        ui.editor
            .edits
            .borrow()
            .document()
            .live()
            .adjustments
            .lens
            .defringe()
            .is_default()
    );
    assert!(widgets::find(&ui.app, "develop.lens.summary").is_err());
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Effects ▸ Grain (#265): its group's sub-heading, closed by default,
/// opens three compact rows named for themselves with full accessible
/// labels; closed, the group lights and names its Amount, and the
/// collapsed Effects heading names the grain beside the vignette.
#[test]
fn grain_group_opens_its_rows_and_the_effects_heading_names_it() {
    use crate::control::widgets;

    let workspace =
        std::env::temp_dir().join(format!("desktop-grain-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let commands = Rc::clone(&ui.editor.commands);
    let section = |id: &str, expanded: bool| {
        commands
            .execute(
                "develop.section",
                &serde_json::json!({ "section": id, "expanded": expanded }),
            )
            .expect(id);
    };

    section("effects", true);
    ui.render();
    let group = scroll_panel_to(&mut ui, "develop.section.effects_grain").to_json();
    assert_eq!(
        (&group["role"], &group["label"], &group["expanded"]),
        (&"button".into(), &"Grain".into(), &false.into()),
        "{group}"
    );
    assert!(widgets::find(&ui.app, "slider.effects.grain_amount").is_err());
    section("effects_grain", true);
    ui.render();
    for (id, label) in [
        ("slider.effects.grain_amount", "Grain Amount"),
        ("slider.effects.grain_size", "Grain Size"),
        ("slider.effects.grain_roughness", "Grain Roughness"),
    ] {
        let slider = scroll_panel_to(&mut ui, id).to_json();
        assert_eq!(
            (&slider["role"], &slider["label"]),
            (&"slider".into(), &label.into()),
            "{slider}"
        );
        assert_eq!(
            (&slider["minimum"], &slider["maximum"]),
            (&0.0.into(), &100.0.into()),
            "{slider}"
        );
    }
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");

    let steps = ui.steps().0;
    commands
        .execute(
            "develop.set",
            &serde_json::json!({ "effects.grain_amount": 35.0, "effects.grain_size": 60.0 }),
        )
        .expect("set");
    ui.render();
    assert_eq!(ui.steps().0, steps + 1, "one step");
    let grain = ui
        .editor
        .edits
        .borrow()
        .document()
        .live()
        .adjustments
        .effects
        .grain();
    assert_eq!(
        (grain.amount, grain.size, grain.roughness),
        (35.0, 60.0, 50.0)
    );
    section("effects_grain", false);
    ui.render();
    let group = scroll_panel_to(&mut ui, "develop.section.effects_grain").to_json();
    assert!(
        group["description"]
            .as_str()
            .is_some_and(|text| text.contains("(changed)")),
        "{group}"
    );
    section("effects", false);
    ui.render();
    let summary = widgets::find(&ui.app, "develop.effects.summary").expect("summary");
    assert_eq!(
        summary.to_json()["label"],
        "Grain 35",
        "{}",
        summary.to_json()
    );
    commands
        .execute(
            "develop.set",
            &serde_json::json!({ "effects.grain_amount": 0.0 }),
        )
        .expect("set");
    ui.render();
    assert!(widgets::find(&ui.app, "develop.effects.summary").is_err());
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Masked local adjustments by command (#198): `develop.mask.add`, `set`,
/// `shape` and `remove` each make one named undo step on the last mask (or
/// the one given), parameters of the other kind and missing masks are
/// errors, and the masks reach the edit parameters the renderer gets.
#[test]
fn mask_commands_make_one_step_each_and_reach_the_render() {
    use develop_settings::{MaskPoint, MaskShape};

    let workspace =
        std::env::temp_dir().join(format!("desktop-masks-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let ui = Harness::new(&catalog, &source);
    let commands = Rc::clone(&ui.editor.commands);
    let run = |name: &str, params: serde_json::Value| commands.execute(name, &params);
    let undo_label = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .undo_label()
            .map(str::to_owned)
            .unwrap_or_default()
    };
    let rendered = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .edit_parameters()
            .expect("edits")
            .masks
            .len()
    };

    let steps = ui.steps().0;
    run(
        "develop.mask.add",
        serde_json::json!({ "kind": "linear", "start_y": 0.1, "end_y": 0.45 }),
    )
    .expect("add linear");
    run("develop.mask.add", serde_json::json!({ "kind": "radial" })).expect("add radial");
    assert_eq!(ui.steps().0, steps + 2);
    assert_eq!(undo_label(&ui), "Add Radial Mask");
    assert_eq!(rendered(&ui), 0, "masks without edits render nothing");
    {
        let edits = ui.editor.edits.borrow();
        let masks = edits.masks();
        assert_eq!(
            masks
                .iter()
                .map(|mask| mask.name.as_str())
                .collect::<Vec<_>>(),
            ["Linear 1", "Radial 1"]
        );
        assert_eq!(
            masks[0].shape,
            MaskShape::Linear {
                start: MaskPoint::new(0.5, 0.1),
                end: MaskPoint::new(0.5, 0.45),
            }
        );
    }

    run(
        "develop.mask.set",
        serde_json::json!({ "index": 0, "exposure": -0.754, "highlights": -40 }),
    )
    .expect("set");
    assert_eq!(undo_label(&ui), "Edit Mask");
    run("develop.mask.set", serde_json::json!({ "shadows": 30 })).expect("set last");
    assert_eq!(undo_label(&ui), "Mask Shadows");
    run("develop.mask.set", serde_json::json!({ "invert": true })).expect("invert");
    assert_eq!(undo_label(&ui), "Invert Mask");
    run("develop.mask.set", serde_json::json!({ "temperature": 35 })).expect("temp");
    assert_eq!(undo_label(&ui), "Mask Temp");
    run(
        "develop.mask.set",
        serde_json::json!({ "index": 0, "tint": -20 }),
    )
    .expect("tint");
    assert_eq!(undo_label(&ui), "Mask Tint");
    assert!(run("develop.mask.set", serde_json::json!({ "tint": 101 })).is_err());
    // Texture and Clarity (#198 step 4).
    run("develop.mask.set", serde_json::json!({ "texture": 45 })).expect("texture");
    assert_eq!(undo_label(&ui), "Mask Texture");
    run("develop.mask.set", serde_json::json!({ "clarity": -30 })).expect("clarity");
    assert_eq!(undo_label(&ui), "Mask Clarity");
    assert!(run("develop.mask.set", serde_json::json!({ "clarity": -101 })).is_err());
    assert_eq!(rendered(&ui), 2);
    {
        let edits = ui.editor.edits.borrow();
        let masks = edits.masks();
        assert_eq!(masks[0].edits.exposure, -0.75, "rounded as the slider");
        assert_eq!(masks[1].edits.shadows, 30.0);
        assert_eq!(masks[1].edits.temperature, 35.0);
        assert_eq!(masks[0].edits.tint, -20.0);
        assert_eq!(masks[1].edits.texture, 45.0);
        assert_eq!(masks[1].edits.clarity, -30.0);
        assert!(masks[1].invert);
        let inspected = crate::masks::inspect_masks(masks);
        assert_eq!(inspected[1]["kind"], "radial");
        assert_eq!(inspected[1]["renders"], true);
    }

    run(
        "develop.mask.shape",
        serde_json::json!({ "radius_x": 0.2, "radius_y": 0.1 }),
    )
    .expect("resize");
    assert_eq!(undo_label(&ui), "Resize Mask");
    run(
        "develop.mask.shape",
        serde_json::json!({ "angle": 30, "feather": 80 }),
    )
    .expect("reshape");
    assert_eq!(undo_label(&ui), "Reshape Mask");
    let steps = ui.steps().0;
    assert!(run("develop.mask.shape", serde_json::json!({ "start_x": 0.2 })).is_err());
    assert!(
        run(
            "develop.mask.shape",
            serde_json::json!({ "index": 0, "radius_x": 0.2 })
        )
        .is_err()
    );
    assert!(
        run(
            "develop.mask.set",
            serde_json::json!({ "index": 5, "contrast": 10 })
        )
        .is_err()
    );
    assert!(run("develop.mask.set", serde_json::json!({ "exposure": 9 })).is_err());
    assert_eq!(ui.steps().0, steps, "errors make no step");

    run("develop.mask.remove", serde_json::json!({ "index": 0 })).expect("remove");
    assert_eq!(undo_label(&ui), "Delete Mask");
    assert_eq!(rendered(&ui), 1);
    run("develop.mask.remove", serde_json::json!({})).expect("remove last");
    assert!(ui.editor.edits.borrow().masks().is_empty());
    assert!(run("develop.mask.remove", serde_json::json!({})).is_err());
    ui.editor.undo();
    assert_eq!(ui.editor.edits.borrow().masks().len(), 1);
    for _ in 0..image_domain::MAX_MASKS - 1 {
        run("develop.mask.add", serde_json::json!({ "kind": "linear" })).expect("add");
    }
    assert!(run("develop.mask.add", serde_json::json!({ "kind": "linear" })).is_err());
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Brush masks by command (#198, step 5): `develop.mask.add` makes an
/// empty one, which renders nothing; `develop.mask.stroke` paints and
/// erases as one named step each; shape parameters and strokes on other
/// kinds are errors; and `develop.mask.brush` and `develop.mask.erase` set
/// the tool's brush, which `ui.inspect` reports.
#[test]
fn brush_commands_paint_erase_and_set_the_brush() {
    let workspace =
        std::env::temp_dir().join(format!("desktop-brush-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let ui = Harness::new(&catalog, &source);
    let commands = Rc::clone(&ui.editor.commands);
    let run = |name: &str, params: serde_json::Value| commands.execute(name, &params);
    let undo_label = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .undo_label()
            .map(str::to_owned)
            .unwrap_or_default()
    };
    let rendered = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .edit_parameters()
            .expect("edits")
            .masks
            .len()
    };
    let inspected = |ui: &Harness| crate::masks::inspect_masks(ui.editor.edits.borrow().masks());

    run("develop.mask.add", serde_json::json!({ "kind": "brush" })).expect("add");
    assert_eq!(undo_label(&ui), "Add Brush Mask");
    run("develop.mask.set", serde_json::json!({ "exposure": 1.0 })).expect("set");
    assert_eq!(rendered(&ui), 0, "nothing painted renders nothing");
    assert_eq!(inspected(&ui)[0]["renders"], false);

    let steps = ui.steps().0;
    run(
        "develop.mask.stroke",
        serde_json::json!({ "points": "0.2,0.5 0.5,0.52 0.8,0.5", "radius": 0.05, "flow": 80 }),
    )
    .expect("stroke");
    assert_eq!(undo_label(&ui), "Brush Stroke");
    assert_eq!(rendered(&ui), 1);
    run(
        "develop.mask.stroke",
        serde_json::json!({ "points": "0.5,0.52", "radius": 0.02, "erase": true }),
    )
    .expect("erase");
    assert_eq!(undo_label(&ui), "Erase Stroke");
    assert_eq!(ui.steps().0, steps + 2);
    let strokes = inspected(&ui)[0]["strokes"].clone();
    assert_eq!(strokes.as_array().map(Vec::len), Some(2), "{strokes}");
    assert_eq!(strokes[0]["points"], 3);
    assert_eq!(strokes[0]["flow"], 80.0);
    assert_eq!(strokes[1]["erase"], true);
    assert_eq!(inspected(&ui)[0]["renders"], true);

    // Errors make no step.
    let steps = ui.steps().0;
    for (name, params) in [
        ("develop.mask.stroke", serde_json::json!({ "points": "" })),
        (
            "develop.mask.stroke",
            serde_json::json!({ "points": "0.5;0.5" }),
        ),
        (
            "develop.mask.stroke",
            serde_json::json!({ "points": "0.5,0.5", "radius": 2.0 }),
        ),
        ("develop.mask.shape", serde_json::json!({ "feather": 20 })),
        ("develop.mask.shape", serde_json::json!({ "centre_x": 0.4 })),
    ] {
        assert!(run(name, params.clone()).is_err(), "{name} {params}");
    }
    run("develop.mask.add", serde_json::json!({ "kind": "radial" })).expect("radial");
    let steps = steps + 1;
    assert!(
        run(
            "develop.mask.stroke",
            serde_json::json!({ "points": "0.5,0.5" })
        )
        .is_err(),
        "a radial takes no stroke"
    );
    assert_eq!(ui.steps().0, steps);
    run(
        "develop.mask.stroke",
        serde_json::json!({ "index": 0, "points": "0.3,0.3" }),
    )
    .expect("the brush by index");
    ui.editor.undo();
    ui.editor.undo();
    assert_eq!(ui.editor.edits.borrow().masks().len(), 1);

    // The tool's brush, while the Masks tool is open.
    ui.editor.develop.set_test_photo(develop::TestPhoto {
        stored: IMAGE,
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: None,
        lens: None,
        dynamic_range: None,
        chromatic: false,
    });
    run("develop.mask.toggle", serde_json::json!({})).expect("open");
    assert!(ui.editor.inspect_mask_tool().is_some(), "the tool is open");
    let brush = |ui: &Harness| ui.editor.inspect_mask_tool().expect("the tool")["brush"].clone();
    run(
        "develop.mask.brush",
        serde_json::json!({ "radius": 0.1, "feather": 20, "flow": 40 }),
    )
    .expect("brush");
    run("develop.mask.brush", serde_json::json!({ "factor": 0.8 })).expect("smaller");
    let set = brush(&ui);
    assert!(
        (set["radius"].as_f64().expect("radius") - 0.08).abs() < 1e-6,
        "{set}"
    );
    assert_eq!(
        (set["feather"].clone(), set["flow"].clone()),
        (20.0.into(), 40.0.into())
    );
    assert_eq!(set["erase"], false);
    run("develop.mask.erase", serde_json::json!({})).expect("erase");
    assert_eq!(brush(&ui)["erase"], true);
    let steps = ui.steps().0;
    run(
        "develop.mask.stroke",
        serde_json::json!({ "points": "0.2,0.5" }),
    )
    .expect("an erasing stroke with the brush");
    assert_eq!(undo_label(&ui), "Erase Stroke");
    assert_eq!(ui.steps().0, steps + 1);
    let last = inspected(&ui)[0]["strokes"][2].clone();
    assert_eq!(last["erase"], true);
    assert_eq!(last["flow"], 40.0);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Range masks and components by command and in the panel (#198 step 6):
/// a luminance or colour mask on its own; a gradient combined with ranges,
/// a brush and shapes, each change one named step; errors for parameters
/// of another kind, a second brush, the cap and the first component's
/// mode; the combined mask in the render and the tint; and the panel's
/// Components list, the selected component's sliders and Pick, at 13".
#[test]
fn range_masks_and_components_by_command_and_in_the_panel() {
    use crate::control::widgets;
    use develop_settings::{MaskMode, MaskShape};

    let (mut ui, workspace, _library) = lens_crop_harness("mask-range-check");
    layout::install(&ui.app, &ui.editor.commands, None, || {});
    let commands = Rc::clone(&ui.editor.commands);
    let run = |name: &str, params: serde_json::Value| commands.execute(name, &params);
    let undo_label = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .undo_label()
            .map(str::to_owned)
            .unwrap_or_default()
    };
    let inspected = |ui: &Harness| crate::masks::inspect_masks(ui.editor.edits.borrow().masks());
    let mask = |ui: &Harness, index: usize| ui.editor.edits.borrow().masks()[index].clone();

    // A luminance mask on its own.
    run(
        "develop.mask.add",
        serde_json::json!({ "kind": "luminance", "low": 60, "feather": 10 }),
    )
    .expect("luminance");
    assert_eq!(undo_label(&ui), "Add Luminance Mask");
    assert_eq!(
        mask(&ui, 0).shape,
        MaskShape::Luminance {
            low: 60.0,
            high: 100.0,
            feather: 10.0
        }
    );
    assert_eq!(mask(&ui, 0).name, "Luminance 1");
    run("develop.mask.shape", serde_json::json!({ "high": 90 })).expect("high");
    assert_eq!(undo_label(&ui), "Luminance Range");
    let steps = ui.steps().0;
    for params in [
        serde_json::json!({ "hue": 30 }),
        serde_json::json!({ "start_x": 0.2 }),
        serde_json::json!({ "roundness": 20 }),
        serde_json::json!({ "low": 101 }),
    ] {
        assert!(
            run("develop.mask.shape", params.clone()).is_err(),
            "{params}"
        );
    }
    assert_eq!(ui.steps().0, steps, "errors make no step");

    // A gradient that spares the dark and the green.
    run(
        "develop.mask.add",
        serde_json::json!({ "kind": "linear", "end_y": 0.5 }),
    )
    .expect("linear");
    run("develop.mask.set", serde_json::json!({ "exposure": -1 })).expect("set");
    run(
        "develop.mask.component.add",
        serde_json::json!({ "kind": "luminance", "low": 40 }),
    )
    .expect("intersect a luminance range");
    assert_eq!(undo_label(&ui), "Add Luminance Component");
    run(
        "develop.mask.component.add",
        serde_json::json!({ "kind": "colour", "mode": "subtract", "hue": 120, "saturation": 30 }),
    )
    .expect("subtract a colour range");
    assert_eq!(undo_label(&ui), "Add Colour Component");
    run(
        "develop.mask.component.add",
        serde_json::json!({ "kind": "brush" }),
    )
    .expect("add a brush");
    let steps = ui.steps().0;
    assert!(
        run(
            "develop.mask.component.add",
            serde_json::json!({ "kind": "brush" })
        )
        .is_err(),
        "one brush"
    );
    assert!(
        run(
            "develop.mask.component.set",
            serde_json::json!({ "component": 0, "mode": "add" })
        )
        .is_err(),
        "the first has no mode"
    );
    assert!(
        run(
            "develop.mask.shape",
            serde_json::json!({ "component": 2, "start_x": 0.1 })
        )
        .is_err()
    );
    assert_eq!(ui.steps().0, steps, "errors make no step");
    run(
        "develop.mask.stroke",
        serde_json::json!({ "points": "0.5,0.2" }),
    )
    .expect("the stroke paints the brush component");
    assert_eq!(undo_label(&ui), "Brush Stroke");
    run(
        "develop.mask.component.set",
        serde_json::json!({ "component": 3, "mode": "subtract" }),
    )
    .expect("mode");
    assert_eq!(undo_label(&ui), "Component Mode");
    run(
        "develop.mask.shape",
        serde_json::json!({ "component": 2, "range": 50 }),
    )
    .expect("range");
    assert_eq!(undo_label(&ui), "Colour Range");
    let sky = mask(&ui, 1);
    assert_eq!(sky.kind(), "combined");
    assert_eq!(
        sky.components
            .iter()
            .map(|component| (component.mode, component.shape.kind()))
            .collect::<Vec<_>>(),
        [
            (MaskMode::Intersect, "luminance"),
            (MaskMode::Subtract, "colour"),
            (MaskMode::Subtract, "brush"),
        ]
    );
    assert_eq!(
        sky.component(2).and_then(|shape| shape.number("hue")),
        Some(120.0)
    );
    assert_eq!(
        sky.component(2).and_then(|shape| shape.number("range")),
        Some(50.0)
    );
    let json = inspected(&ui);
    assert_eq!(json[1]["kind"], "combined");
    assert_eq!(json[1]["components"][1]["mode"], "intersect");
    assert_eq!(json[1]["components"][1]["low"], 40.0);
    assert_eq!(json[1]["components"][3]["strokes"][0]["points"], 1);
    // Only the combined mask has an edit: it renders, with its parts.
    {
        let edits = ui.editor.edits.borrow();
        let parameters = edits.edit_parameters().expect("edits");
        assert_eq!(parameters.masks.len(), 1);
        assert_eq!(parameters.masks.as_slice()[0].parts.len(), 3);
    }

    // The cap, and deleting: the first goes, the next starts the mask.
    run(
        "develop.mask.component.add",
        serde_json::json!({ "kind": "radial", "centre_x": 0.3 }),
    )
    .expect("a radial adds");
    assert_eq!(mask(&ui, 1).components[3].mode, MaskMode::Add);
    assert!(
        run(
            "develop.mask.component.add",
            serde_json::json!({ "kind": "radial" })
        )
        .is_err(),
        "five components at most"
    );
    run(
        "develop.mask.component.remove",
        serde_json::json!({ "component": 0 }),
    )
    .expect("remove the first");
    assert_eq!(undo_label(&ui), "Delete Mask Component");
    assert_eq!(mask(&ui, 1).shape.kind(), "luminance");
    assert_eq!(mask(&ui, 1).component_count(), 4);
    ui.editor.undo();
    ui.editor.undo();
    assert_eq!(mask(&ui, 1).component_count(), 4);
    assert_eq!(mask(&ui, 1).shape.kind(), "linear");
    assert!(
        run(
            "develop.mask.component.remove",
            serde_json::json!({ "index": 0, "component": 0 })
        )
        .is_err(),
        "a mask keeps its last component"
    );
    // A pick needs an open photo's pixels (the harness has none).
    let steps = ui.steps().0;
    assert!(
        run(
            "develop.mask.pick",
            serde_json::json!({ "index": 1, "x": 0.5, "y": 0.5 })
        )
        .is_err()
    );
    assert!(
        run(
            "develop.mask.pick",
            serde_json::json!({ "index": 0, "x": 0.5, "y": 0.5 })
        )
        .is_err(),
        "a luminance mask has no colour"
    );
    assert_eq!(ui.steps().0, steps);

    // The panel: the Components list and the selected one's sliders.
    run("develop.mask.toggle", serde_json::json!({})).expect("open");
    run(
        "develop.mask.select",
        serde_json::json!({ "index": 1, "component": 2 }),
    )
    .expect("select the colour range");
    ui.render();
    let app = ui.app.clone_strong();
    let state = app.global::<MaskState>();
    assert_eq!(state.get_component(), 2);
    assert_eq!(state.get_shape_heading(), "COLOUR RANGE");
    assert!(state.get_pickable());
    assert_eq!(state.get_components().row_count(), 4);
    let shown = |ui: &Harness, id: &str| widgets::find(&ui.app, id).is_ok();
    let rect = |ui: &Harness, id: &str| widgets::find(&ui.app, id).expect(id).rect();
    const PANEL: [&str; 12] = [
        "mask.section.components",
        "mask.component.add",
        "mask.components",
        "mask.component.0",
        "mask.component.3",
        "mask.component.mode.1",
        "mask.section.shape",
        "mask.pick",
        "slider.mask.hue",
        "slider.mask.colour_saturation",
        "slider.mask.range",
        "slider.mask.feather",
    ];
    // On a 13" MacBook a combined mask's controls, up to the selected
    // colour range's last slider, show above the pinned footer.
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    let (_, footer_top, ..) = rect(&ui, "mask.cancel");
    for id in PANEL {
        let (_, top, _, height) = rect(&ui, id);
        assert!(
            top + height <= footer_top,
            "{id} ends at {} below the footer at {footer_top}",
            top + height
        );
    }
    let (_, top, _, height) = rect(&ui, "mask.done");
    assert!(top + height <= 891.0, "Done ends at {}", top + height);
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
    ui.render();
    let tool = ui.editor.inspect_mask_tool().expect("the tool");
    assert_eq!(tool["component"], 2);
    assert!(
        tool["on_screen"][1]["pin"].is_array(),
        "the gradient's handles show while a range is selected: {tool}"
    );
    assert!(tool["on_screen"][0]["pin"].is_null(), "a range has no pin");
    // The tint shows the combined mask.
    run("develop.mask.overlay", serde_json::json!({})).expect("overlay");
    let overlay = ui.editor.develop.mask_overlay().expect("the tint");
    assert_eq!(overlay.parts.len(), 3);
    ui.snapshot("mask-panel-3-components");
    run("develop.mask.overlay", serde_json::json!({})).expect("overlay off");

    // A click selects a component; its mode turns.
    let click = |ui: &mut Harness, id: &str| {
        let at = widgets::find(&ui.app, id).expect(id).point(0.5, 0.5);
        ui.click(at.x, at.y);
        ui.render();
    };
    click(&mut ui, "mask.component.1");
    assert_eq!(state.get_component(), 1);
    assert_eq!(state.get_shape_heading(), "LUMINANCE RANGE");
    assert!(shown(&ui, "slider.mask.low") && !shown(&ui, "mask.pick"));
    click(&mut ui, "mask.component.mode.1");
    assert_eq!(mask(&ui, 1).components[0].mode, MaskMode::Add);
    assert_eq!(undo_label(&ui), "Component Mode");
    // Pick arms and disarms.
    click(&mut ui, "mask.component.2");
    click(&mut ui, "mask.pick");
    assert!(state.get_picking());
    assert_eq!(
        ui.editor.inspect_mask_tool().expect("tool")["picking"],
        true
    );
    run("develop.mask.pick", serde_json::json!({ "armed": false })).expect("disarm");
    assert!(!state.get_picking());
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Hovering a Sharpening slider for a moment shows what an Alt/Option-drag
/// previews (#143): the mask on Masking, the detail on the others, and
/// nothing on sliders without a preview. The hint hides while dragging and
/// when the pointer leaves, and the slider's accessible description says
/// the same.
#[test]
fn hovering_a_sharpening_slider_hints_at_its_preview() {
    use crate::control::widgets;

    let workspace =
        std::env::temp_dir().join(format!("desktop-preview-hint-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let mut ui = Harness::new(&workspace.join("catalog.sqlite3"), &source);
    let hint = |ui: &mut Harness| {
        ui.render();
        widgets::find(&ui.app, "develop.preview_hint")
            .ok()
            .and_then(|hint| hint.label)
    };
    let hover = |ui: &mut Harness, at: LogicalPosition| {
        ui.dispatch(WindowEvent::PointerMoved { position: at });
        ui.render();
    };
    let suffix = |label: Option<String>| {
        label.map(|label| {
            assert!(
                label.starts_with("⌥-drag ") || label.starts_with("Alt-drag "),
                "{label}"
            );
            label.split_once("-drag ").expect("drag").1.to_owned()
        })
    };

    let masking = scroll_panel_to(&mut ui, "slider.detail.sharpen_masking");
    let at = masking.point(0.5, 0.5);
    hover(&mut ui, at);
    assert_eq!(hint(&mut ui), None, "not at once");
    ui.wait(500);
    let shown = hint(&mut ui);
    assert_eq!(suffix(shown).as_deref(), Some("to preview the mask"));
    let (_, hint_y, _, hint_height) = widgets::find(&ui.app, "develop.preview_hint")
        .expect("hint")
        .rect();
    assert!(
        hint_y + hint_height <= masking.rect().1,
        "the hint sits above the slider"
    );
    assert_eq!(
        masking.to_json()["description"],
        "Option-drag (⌥, Alt) to preview the edge mask"
    );
    ui.snapshot("preview-hint");
    // Pressing hides it; it does not change the preview without Alt.
    ui.press(at.x, at.y);
    assert_eq!(hint(&mut ui), None, "hidden while dragging");
    ui.release(at.x, at.y);
    ui.wait(1_000);

    let amount = widgets::find(&ui.app, "slider.detail.sharpen_amount").expect("amount");
    hover(&mut ui, amount.point(0.5, 0.5));
    ui.wait(500);
    assert_eq!(
        suffix(hint(&mut ui)).as_deref(),
        Some("to preview the detail")
    );
    assert_eq!(
        amount.to_json()["description"],
        "Option-drag (⌥, Alt) to preview the detail"
    );

    // Off the slider, and on one without a preview, there is none.
    hover(
        &mut ui,
        LogicalPosition::new(WIDTH as f32 / 3.0, HEIGHT as f32 / 2.0),
    );
    assert_eq!(hint(&mut ui), None, "gone when the pointer leaves");
    let distortion = scroll_panel_to(&mut ui, "slider.geometry.distortion");
    hover(&mut ui, distortion.point(0.5, 0.5));
    ui.wait(1_000);
    assert_eq!(hint(&mut ui), None, "Distortion previews nothing");
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The clipping overlay (#144): J, View ▸ Show Clipping and
/// `view.clipping` toggle both sides; a histogram triangle's click toggles
/// its side and hovering it shows that side meanwhile. The menu's check
/// mark and the triangles follow however it was set, it stays on from
/// photo to photo, and it is never an edit.
#[test]
fn j_the_view_menu_and_the_histogram_triangles_toggle_the_clipping_overlay() {
    use crate::control::widgets;
    use i_slint_core::window::WindowInner;
    use viewport_renderer::ClippingOverlay;

    let workspace =
        std::env::temp_dir().join(format!("desktop-clipping-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let mut ui = Harness::new(&workspace.join("catalog.sqlite3"), &source);
    let app = ui.app.clone_strong();
    let state = app.global::<HistogramState>();
    let highlights = ClippingOverlay {
        highlights: true,
        shadows: false,
    };
    let sides = |ui: &Harness| ui.editor.develop.clipping();
    let shown = |ui: &Harness| ui.editor.develop.shown_clipping();
    let triangles = |ui: &mut Harness| {
        ui.render();
        (
            widget_checked(ui, "develop.histogram.highlights"),
            widget_checked(ui, "develop.histogram.shadows"),
        )
    };
    const TITLE: &str = "Show Clipping  (J)";
    let checked = |ui: &mut Harness| {
        let (_, checked) = menu_item(ui, "View", TITLE);
        WindowInner::from_pub(ui.app.window()).close_all_popups();
        ui.render();
        checked
    };
    let choose = |ui: &mut Harness| {
        let (at, _) = menu_item(ui, "View", TITLE);
        ui.click(at.x, at.y);
        ui.render();
    };
    let steps = ui.steps().0;
    assert_eq!(sides(&ui), ClippingOverlay::OFF);
    assert!(!checked(&mut ui));

    ui.key('j');
    assert_eq!(sides(&ui), ClippingOverlay::BOTH, "J shows both sides");
    assert!(state.get_show_highlights() && state.get_show_shadows());
    assert_eq!(triangles(&mut ui), (true, true));
    assert!(checked(&mut ui));
    ui.key('j');
    assert_eq!(sides(&ui), ClippingOverlay::OFF);
    assert_eq!(triangles(&mut ui), (false, false));
    assert!(!checked(&mut ui));

    choose(&mut ui);
    assert_eq!(sides(&ui), ClippingOverlay::BOTH, "the View menu");
    assert!(checked(&mut ui));
    choose(&mut ui);
    assert_eq!(sides(&ui), ClippingOverlay::OFF);
    assert!(!checked(&mut ui));

    // A triangle's click: its side only.
    click_widget(&mut ui, "develop.histogram.highlights");
    assert_eq!(sides(&ui), highlights);
    assert_eq!(triangles(&mut ui), (true, false));
    assert!(checked(&mut ui), "one side checks the menu item");
    click_widget(&mut ui, "develop.histogram.shadows");
    assert_eq!(sides(&ui), ClippingOverlay::BOTH);
    ui.key('j');
    assert_eq!(sides(&ui), ClippingOverlay::OFF, "J hides any side");
    let run = |ui: &Harness, params: &str| {
        ui.app
            .global::<Commands>()
            .invoke_run("view.clipping".into(), params.into());
    };
    run(&ui, r#"{"shown":true,"side":"highlights"}"#);
    assert_eq!(sides(&ui), highlights);
    run(&ui, r#"{"shown":false}"#);
    assert_eq!(sides(&ui), ClippingOverlay::OFF);

    // Hovering a triangle shows its side until the pointer leaves.
    let at = widgets::find(&ui.app, "develop.histogram.shadows")
        .expect("triangle")
        .point(0.5, 0.5);
    let away = LogicalPosition::new(at.x - 120.0, at.y + 200.0);
    ui.dispatch(WindowEvent::PointerMoved { position: away });
    ui.render();
    assert_eq!(shown(&ui), ClippingOverlay::OFF);
    ui.dispatch(WindowEvent::PointerMoved { position: at });
    ui.render();
    assert_eq!(sides(&ui), ClippingOverlay::OFF, "a hover toggles nothing");
    assert!(shown(&ui).shadows && !shown(&ui).highlights);
    assert!(state.get_show_shadows());
    assert!(!checked(&mut ui), "a hover does not check the menu item");
    ui.dispatch(WindowEvent::PointerMoved { position: away });
    ui.render();
    assert_eq!(shown(&ui), ClippingOverlay::OFF, "left");
    assert!(!state.get_show_shadows());

    // Collapsing the histogram hides the triangles; the overlay is a view
    // mode of its own.
    ui.key('j');
    run(&ui, "");
    assert_eq!(sides(&ui), ClippingOverlay::OFF, "no parameters toggle");
    ui.key('j');
    let collapse = |ui: &mut Harness, collapsed: bool| {
        ui.app
            .global::<LayoutState>()
            .set_collapsed(Rc::new(slint::VecModel::from(vec![collapsed])).into());
        ui.render();
    };
    collapse(&mut ui, true);
    assert!(widgets::find(&ui.app, "develop.histogram.highlights").is_err());
    assert_eq!(sides(&ui), ClippingOverlay::BOTH);
    collapse(&mut ui, false);
    assert_eq!(triangles(&mut ui), (true, true));

    // Kept from photo to photo, and never a step.
    ui.editor
        .open_photo(&source, develop::Surroundings::default());
    assert_eq!(sides(&ui), ClippingOverlay::BOTH);
    assert!(checked(&mut ui));
    assert_eq!(ui.steps().0, steps, "the overlay is not an edit");
    ui.key('j');
    let _ = std::fs::remove_dir_all(&workspace);
}

/// An exposure drag to +3 EV on a real photo (#144): the histogram of the
/// viewport frame updates while the slider moves, with no source, linear
/// or spatial rerun, and its highlight triangle lights up in every
/// channel; J then lays the overlay over the photo, still with no rerun.
/// Runs the develop pool on a headless GPU adapter; passes without one.
#[test]
fn an_exposure_drag_to_plus_three_shows_highlight_clipping() {
    use crate::control::widgets;
    use viewport_renderer::ClippingOverlay;

    let Some(compositor) = headless_compositor() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    if !compositor.has_histogram() {
        eprintln!("no compute shaders; skipping");
        return;
    }
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef");
    let workspace =
        std::env::temp_dir().join(format!("desktop-histogram-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let ui = Harness::start(&workspace.join("catalog.sqlite3"));
    ui.editor.develop.start_on(compositor);
    install_input(&ui.app, Rc::clone(&ui.editor.develop) as Rc<dyn InputHost>);
    ui.app.global::<LibraryState>().set_active(false);
    ui.editor
        .open_photo(&source, develop::Surroundings::default());
    let settle = |ui: &Harness, stage: &str| {
        let deadline = Instant::now() + Duration::from_secs(300);
        loop {
            let report = ui.editor.develop.render_report();
            if report.settled && ui.editor.develop.histogram().is_some() {
                return;
            }
            assert!(Instant::now() < deadline, "{stage}: did not settle");
            assert_eq!(*ui.editor.fatal_error.borrow(), None, "{stage}");
            ui.editor.develop.pump();
            slint::platform::update_timers_and_animations();
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    // No `ui.render()`: the software renderer cannot draw the GPU frame.
    settle(&ui, "open");
    let app = ui.app.clone_strong();
    let state = app.global::<HistogramState>();
    assert!(state.get_ready(), "the panel draws the histogram");
    let before = ui.editor.develop.histogram().expect("histogram");
    assert!(before.histogram.pixels() > 0);
    let runs = |ui: &Harness| ui.editor.develop.render_report().stats.expect("stats").runs;
    let start = runs(&ui);

    // Drag Exposure right until it reaches +3, a frame per pointer move.
    let slider = widgets::find(&ui.app, "slider.light.exposure").expect("Exposure");
    let from = slider.point(0.5, 0.5);
    ui.press(from.x, from.y);
    let mut serials = Vec::new();
    let mut x = from.x;
    while ui.live_exposure() < 3.0 {
        assert!(
            x < from.x + 400.0,
            "Exposure stopped at {}",
            ui.live_exposure()
        );
        x += 4.0;
        ui.wait(16);
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x, from.y),
        });
        slint::platform::update_timers_and_animations();
        ui.editor.develop.pump();
        std::thread::sleep(Duration::from_millis(4));
        ui.editor.develop.pump();
        if let Some(frame) = ui.editor.develop.histogram() {
            serials.push(frame.serial);
        }
    }
    let during = runs(&ui);
    ui.release(x, from.y);
    serials.dedup();
    assert!(
        serials.len() >= 5,
        "the histogram follows the drag live: {serials:?}"
    );
    assert_eq!(
        (during.source, during.linear, during.spatial),
        (start.source, start.linear, start.spatial),
        "a histogram per frame reruns no stage"
    );
    assert!(during.histogram > start.histogram + 5, "{during:?}");
    settle(&ui, "drag");
    let clipped = ui.editor.develop.histogram().expect("histogram");
    assert!(ui.live_exposure() >= 3.0);
    let highlights = clipped.histogram.highlights();
    assert!(
        highlights.iter().all(|&count| count > 0),
        "+3 EV clips red, green and blue: {highlights:?}"
    );
    assert!(state.get_highlights_clipped());
    assert_eq!(
        state.get_highlights_color(),
        slint::Color::from_rgb_u8(255, 255, 255),
        "all three clip: white"
    );
    let label = widgets::find(&ui.app, "develop.histogram.highlights")
        .expect("triangle")
        .to_json()["label"]
        .clone();
    assert!(
        label.as_str().is_some_and(|label| label.contains("red")
            && label.contains("green")
            && label.contains("blue")),
        "{label}"
    );
    assert!(clipped.histogram.means()[3] > before.histogram.means()[3] + 30.0);

    // J: the overlay over the photo, a final pass only.
    let runs_before = runs(&ui);
    ui.key('j');
    assert_eq!(ui.editor.develop.shown_clipping(), ClippingOverlay::BOTH);
    settle(&ui, "overlay");
    let after = runs(&ui);
    assert_eq!(
        (after.source, after.linear, after.spatial),
        (runs_before.source, runs_before.linear, runs_before.spatial)
    );
    assert!(after.final_pass > runs_before.final_pass, "composed again");
    assert_eq!(
        ui.editor.develop.histogram().expect("histogram").histogram,
        clipped.histogram,
        "the histogram reads the photo under the overlay"
    );
    ui.key('j');
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Update to Current Process (#140). Photos edited under process 2, as an
/// earlier version left them: in Develop, Sharpening is disabled and its
/// heading says why with an Update button; Update moves the photo to the
/// current process as one step, enabling Sharpening and keeping every
/// adjustment byte for byte; undo restores process 2 and redo the update.
/// The thumbnail is developed anew. In the Library, Photo ▸ Update to
/// Current Process updates the rest of the selection as one Library step,
/// undone and redone photo by photo.
#[test]
fn update_process_enables_sharpening_keeps_the_edits_and_undoes() {
    use crate::control::widgets;
    use catalog_sqlite::EditCatalog;
    use develop_settings::{EditDocument, EditHistory, ProcessVersion, control};

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-process-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    // Every fixture edited (+0.5 EV, contrast +30) under process 2.
    let mut document = EditDocument::new(
        DevelopSettings {
            process_version: ProcessVersion::V2,
            ..DevelopSettings::default()
        },
        EditHistory::default(),
    );
    for (id, value) in [(ControlId::EXPOSURE, 0.5), (ControlId::CONTRAST, 30.0)] {
        let spec = control(id.as_str()).expect("control");
        document.preview(spec, value).expect("preview");
        assert!(document.commit_control(spec));
    }
    let seeded = document.committed().clone();
    {
        let mut edits = EditCatalog::open(&catalog).expect("catalog");
        for entry in std::fs::read_dir(&fixtures).expect("fixtures") {
            let path = entry.expect("entry").path();
            if raw_loader::formats::is_raw_path(&path) {
                let photo = edits.photo_for_source(&path).expect("photo");
                edits.save(&photo, &document).expect("save");
            }
        }
    }

    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    settings_sync::install(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let ids = grid_ids(&library);
    let stored = |index: usize| {
        EditCatalog::open(&catalog)
            .expect("catalog")
            .load(&ids[index])
            .expect("load")
    };
    for index in 0..3 {
        assert_eq!(stored(index).committed(), &seeded, "photo {index}");
    }
    wait_for(
        &mut ui,
        &library,
        "the process 2 thumbnails",
        |_, library| library.is_idle() && library.developed_count() == 3,
    );
    let process_2: Vec<_> = (0..3).map(|index| tile_pixels(&app, index)).collect();
    // The grid's current photo alone is selected.
    assert_eq!(app.global::<LibraryState>().get_selection_outdated(), 1);

    // Develop: Sharpening is disabled and its heading offers the update.
    ui.press_key(Key::Home);
    ui.key('d');
    ui.app.set_controls_enabled(true);
    ui.app.set_loading(false);
    ui.app.invoke_focus_current();
    assert_eq!(app.get_process_version(), 2);
    let latest = i32::try_from(ProcessVersion::LATEST.number()).expect("process");
    assert_eq!(app.get_latest_process(), latest);
    let amount = scroll_panel_to(&mut ui, "slider.detail.sharpen_amount");
    assert_eq!(amount.to_json()["enabled"], false);
    let button = widgets::find(&ui.app, "develop.update_process")
        .expect("the Update button")
        .to_json();
    assert_eq!(
        (&button["role"], &button["label"], &button["enabled"]),
        (
            &"button".into(),
            &"Update to Current Process".into(),
            &true.into()
        ),
        "{button}"
    );
    // Presence (#128) needs process 6 too: it says so, but only the first
    // heading offers the button.
    let clarity = scroll_panel_to(&mut ui, "slider.detail.clarity");
    assert_eq!(clarity.to_json()["enabled"], false);
    let notes = widgets::list(&ui.app)
        .into_iter()
        .filter(|widget| widget.label.as_deref() == Some("Needs process 6"))
        .count();
    assert_eq!(notes, 2, "Sharpening and Presence say so");
    assert!(
        widgets::find(&ui.app, "develop.update_process#2").is_err(),
        "one Update button"
    );
    let process = widgets::find(&ui.app, "develop.process")
        .expect("the process label")
        .to_json();
    assert_eq!(
        process["label"],
        format!("Process 2 of {latest}"),
        "{process}"
    );
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");
    assert!(commands.is_enabled("develop.update_process"));
    ui.snapshot("process-2");

    // Update: the latest process, Sharpening enabled, the adjustments as stored.
    click_widget(&mut ui, "develop.update_process");
    let updated = stored(0).committed().clone();
    assert_eq!(updated.process_version, ProcessVersion::LATEST);
    assert_eq!(updated.adjustments, seeded.adjustments);
    assert_eq!(
        updated.encode(),
        seeded.encode().replace(
            "\"process_version\":2,",
            &format!("\"process_version\":{latest},"),
        ),
        "only the process changed"
    );
    assert_eq!(stored(0).history().len(), 3, "one step");
    assert_eq!(app.get_undo_label(), "Undo Update Process");
    assert_eq!(app.get_process_version(), latest);
    assert!(widgets::find(&ui.app, "develop.update_process").is_err());
    let amount = scroll_panel_to(&mut ui, "slider.detail.sharpen_amount");
    assert_eq!(amount.to_json()["enabled"], true);
    assert_eq!(
        widgets::find(&ui.app, "develop.process")
            .expect("process")
            .to_json()["label"],
        format!("Process {latest}")
    );
    assert!(!commands.is_enabled("develop.update_process"));
    ui.snapshot("process-updated");

    // Undo restores process 2 (and the disabled Sharpening); redo updates.
    click_widget(&mut ui, "develop.undo");
    assert_eq!(stored(0).committed(), &seeded);
    assert_eq!(app.get_process_version(), 2);
    assert!(widgets::find(&ui.app, "develop.update_process").is_ok());
    assert!(commands.is_enabled("develop.update_process"));
    click_widget(&mut ui, "develop.redo");
    assert_eq!(stored(0).committed(), &updated);
    assert_eq!(app.get_process_version(), latest);
    assert!(widgets::find(&ui.app, "develop.update_process").is_err());

    // The thumbnail is developed anew under the latest process.
    ui.press_key(Key::Escape);
    assert!(app.global::<LibraryState>().get_active());
    wait_for(&mut ui, &library, "photo 0 re-developed", |ui, library| {
        library.is_idle() && tile_pixels(&ui.app, 0) != process_2[0]
    });
    assert_eq!(library.borrow().developed_count(), 4);
    let photo_0 = tile_pixels(&app, 0);

    // The Library: the rest of the selection, as one step.
    assert_eq!(app.global::<LibraryState>().get_selection_outdated(), 0);
    assert!(!commands.is_enabled("develop.update_process"));
    ui.shortcut(&[Key::Control], 'a');
    assert_eq!(app.global::<LibraryState>().get_selection_outdated(), 2);
    assert!(commands.is_enabled("develop.update_process"));
    let (at, _) = menu_item(&mut ui, "Photo", "Update to Current Process");
    ui.click(at.x, at.y);
    ui.render();
    for index in 0..3 {
        let document = stored(index);
        assert_eq!(document.committed(), &updated, "photo {index}");
        assert_eq!(document.history().undo_label(), Some("Update Process"));
    }
    assert_eq!(
        app.global::<CullState>().get_undo_label(),
        "Undo Update Process (2 Photos)"
    );
    assert_eq!(app.global::<LibraryState>().get_selection_outdated(), 0);
    assert!(!commands.is_enabled("develop.update_process"));
    wait_for(
        &mut ui,
        &library,
        "photos 1 and 2 re-developed",
        |ui, library| {
            library.is_idle()
                && (1..3).all(|index| tile_pixels(&ui.app, index) != process_2[index as usize])
        },
    );
    let updated_tiles: Vec<_> = (0..3).map(|index| tile_pixels(&app, index)).collect();
    assert_eq!(updated_tiles[0], photo_0, "photo 0 was already current");

    // Undo puts photos 1 and 2 back on process 2, thumbnails and all.
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(stored(0).committed(), &updated);
    for index in 1..3 {
        assert_eq!(stored(index).committed(), &seeded, "photo {index}");
    }
    assert_eq!(app.global::<LibraryState>().get_selection_outdated(), 2);
    wait_for(&mut ui, &library, "the undo", |ui, _| {
        (1..3).all(|index| tile_pixels(&ui.app, index) == process_2[index as usize])
    });
    ui.shortcut(&[Key::Control, Key::Shift], 'z');
    for index in 0..3 {
        assert_eq!(stored(index).committed(), &updated, "photo {index}");
    }
    wait_for(&mut ui, &library, "the redo", |ui, _| {
        (0..3).all(|index| tile_pixels(&ui.app, index) == updated_tiles[index as usize])
    });

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Process CPU time (user + system, every thread) for the UI tick stage.
#[cfg(unix)]
fn process_cpu_time() -> Option<Duration> {
    // SAFETY: getrusage only writes the zeroed struct it is given.
    let usage = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        (libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0).then_some(usage)
    }?;
    let time = |value: libc::timeval| {
        Duration::from_secs(value.tv_sec as u64) + Duration::from_micros(value.tv_usec as u64)
    };
    Some(time(usage.ru_utime) + time(usage.ru_stime))
}

#[cfg(not(unix))]
fn process_cpu_time() -> Option<Duration> {
    None
}

#[cfg(unix)]
fn load_average() -> Option<[f64; 3]> {
    let mut loads = [0.0_f64; 3];
    // SAFETY: getloadavg writes at most `3` values into `loads`.
    let count = unsafe { libc::getloadavg(loads.as_mut_ptr(), 3) };
    (count == 3).then_some(loads)
}

#[cfg(not(unix))]
fn load_average() -> Option<[f64; 3]> {
    None
}

/// Waits (at most 5 s) until this process uses under 5 % of a core, so the
/// opened photo's stand-in decode does not count as UI work.
fn quiesce() {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let (Some(before), wall) = (process_cpu_time(), Instant::now()) else {
            return;
        };
        std::thread::sleep(Duration::from_millis(100));
        let used = process_cpu_time().map_or(Duration::ZERO, |after| after - before);
        if used * 20 < wall.elapsed() {
            return;
        }
    }
}

/// Pointer moves per measured exposure drag.
const UI_TICK_MOVES: usize = 120;

/// One exposure drag of [`UI_TICK_MOVES`] moves; returns the process CPU
/// and wall time of the moves alone (not the press or the release, which
/// records the step).
fn ui_tick_drag(ui: &Harness, (x, y): (f32, f32)) -> (Option<Duration>, Duration) {
    ui.press(x, y);
    let cpu = process_cpu_time();
    let wall = Instant::now();
    for index in 0..UI_TICK_MOVES {
        // Out and back over 60 px, so every move changes the value.
        let offset = (index % 120) as f32;
        let offset = if offset < 60.0 {
            offset
        } else {
            120.0 - offset
        };
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x + 1.0 + offset, y),
        });
    }
    let wall = wall.elapsed();
    let cpu = cpu.zip(process_cpu_time()).map(|(from, to)| to - from);
    ui.release(x, y);
    (cpu, wall)
}

/// The UI tick stage of `cargo xtask bench` (#29): the cost of one exposure
/// slider move in the real window, edit controller and catalog, with no
/// pixels rendered (the Develop view is not installed and the window is not
/// redrawn while dragging). Each sample is one drag's moves, divided by the
/// move count; the line reports their median. Inputs come from
/// `PWL_BENCH_INPUTS` (one path per line, default the GFX 50R fixture) and
/// the JSON lines are appended to `PWL_BENCH_OUT` (default stdout).
#[test]
#[ignore = "a benchmark: run by `cargo xtask bench`"]
fn stage_bench_ui_tick() {
    let inputs: Vec<PathBuf> = std::env::var("PWL_BENCH_INPUTS").map_or_else(
        |_| {
            vec![
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf"),
            ]
        },
        |inputs| inputs.lines().map(PathBuf::from).collect(),
    );
    let repeats: usize = std::env::var("PWL_BENCH_REPEATS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(5);
    let workspace =
        std::env::temp_dir().join(format!("desktop-ui-tick-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog);
    let mut lines = String::new();
    for input in &inputs {
        ui.open(input);
        quiesce();
        let slider = ui.slider_row();
        // A move changes the live value (no step until the release).
        let before = ui.live_exposure();
        ui.press(slider.0, slider.1);
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(slider.0 + 30.0, slider.1),
        });
        assert_ne!(ui.live_exposure(), before, "the drag moves exposure");
        ui.release(slider.0 + 30.0, slider.1);
        ui_tick_drag(&ui, slider);
        let load = load_average();
        let samples: Vec<(Option<Duration>, Duration)> =
            (0..repeats).map(|_| ui_tick_drag(&ui, slider)).collect();
        let per_move = |duration: Duration| duration.as_secs_f64() * 1e3 / UI_TICK_MOVES as f64;
        let spread = |mut values: Vec<f64>| {
            values.sort_by(f64::total_cmp);
            let middle = values.len() / 2;
            let median = if values.len().is_multiple_of(2) {
                (values[middle - 1] + values[middle]) / 2.0
            } else {
                values[middle]
            };
            let round = |value: f64| (value * 1e4).round() / 1e4;
            (
                round(median),
                round(values[0]),
                round(values[values.len() - 1]),
            )
        };
        let (wall, wall_min, wall_max) =
            spread(samples.iter().map(|(_, wall)| per_move(*wall)).collect());
        let mut record = serde_json::json!({
            "stage": "ui_tick",
            "input": input.to_string_lossy(),
            "unit": "move",
            "iterations": samples.len(),
            "cpu_ms": null,
            "wall_ms": wall,
            "wall_ms_min": wall_min,
            "wall_ms_max": wall_max,
            "load_avg": load,
            "gpu": null,
            "detail": { "moves_per_drag": UI_TICK_MOVES, "pixels": "none" },
        });
        let cpu: Option<Vec<f64>> = samples.iter().map(|(cpu, _)| cpu.map(per_move)).collect();
        if let Some(cpu) = cpu {
            let (cpu, cpu_min, cpu_max) = spread(cpu);
            record["cpu_ms"] = cpu.into();
            record["cpu_ms_min"] = cpu_min.into();
            record["cpu_ms_max"] = cpu_max.into();
        }
        eprintln!("  ui_tick {}: {record}", input.display());
        lines.push_str(&format!("{record}\n"));
    }
    match std::env::var_os("PWL_BENCH_OUT") {
        Some(path) => {
            use std::io::Write;
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .and_then(|mut file| file.write_all(lines.as_bytes()))
                .expect("bench output");
        }
        None => print!("{lines}"),
    }
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Presses at the middle of widget `id`, moves by `dx`, `dy` in four steps
/// and releases (#160); `during` sees the window before the release. It
/// never draws, so a GPU check can use it too.
fn drag_widget(
    ui: &mut Harness,
    id: &str,
    (dx, dy): (f32, f32),
    mut during: impl FnMut(&mut Harness),
) {
    let at = crate::control::widgets::find(&ui.app, id)
        .expect(id)
        .point(0.5, 0.5);
    ui.press(at.x, at.y);
    for step in 1..=4 {
        ui.wait(16);
        let t = step as f32 / 4.0;
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(at.x + dx * t, at.y + dy * t),
        });
        slint::platform::update_timers_and_animations();
    }
    during(ui);
    ui.release(at.x + dx, at.y + dy);
    ui.wait(1_000);
    slint::platform::update_timers_and_animations();
}

/// Double-clicks the middle of widget `id`, without drawing.
fn double_click_widget(ui: &mut Harness, id: &str) {
    let at = crate::control::widgets::find(&ui.app, id)
        .expect(id)
        .point(0.5, 0.5);
    ui.press(at.x, at.y);
    ui.wait(40);
    ui.release(at.x, at.y);
    ui.wait(80);
    ui.press(at.x, at.y);
    ui.wait(40);
    ui.release(at.x, at.y);
    ui.wait(1_000);
    slint::platform::update_timers_and_animations();
}

/// A pane's entry in `ui.inspect`'s `layout.panes` (#160), or null when the
/// view has none.
fn pane_json(ui: &Harness, pane: &str) -> serde_json::Value {
    layout::inspect(&ui.app)["panes"][pane].clone()
}

/// A pane's size as shown, in logical px.
fn pane_size(ui: &Harness, pane: &str) -> f64 {
    pane_json(ui, pane)["size"]
        .as_f64()
        .unwrap_or_else(|| panic!("no {pane} pane: {}", layout::inspect(&ui.app)))
}

/// #160: the splitters between the photo and the side panel and above the
/// filmstrip resize them live, with the arrow keys when focused and from a
/// screen reader; a double-click resets one. The window bounds them and
/// a larger one brings back what a smaller one clamped. Each view keeps its
/// own sizes, across a hidden pane and across launches (in
/// `<catalog>.layout`), and the filmstrip's thumbnails grow with it.
#[test]
fn splitters_resize_the_side_panel_and_filmstrip_per_view_and_are_remembered() {
    use crate::control::widgets;
    use i_slint_core::accessibility::AccessibilityAction;
    use i_slint_core::input::FocusReason;
    use i_slint_core::window::WindowInner;

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-splitters-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let layout_file = layout::Layout::path_for(&catalog);
    let launch = || {
        let paths = library::LibraryPaths {
            catalog: catalog.clone(),
            cache_dir: workspace.join("cache"),
        };
        let mut ui = Harness::start(&catalog);
        let library = Rc::new(RefCell::new(LibraryController::new(
            &ui.app,
            Some(paths),
            crate::ui_check::fake_mounts::fake_mounts(),
        )));
        library.borrow_mut().set_caps_lock_probe(|| false);
        browse::install_callbacks(&ui.app, &library, &ui.editor);
        library.borrow_mut().open_folder(&fixtures).expect("open");
        browse::show_grid(&ui.app, &library);
        wait_for_grid(&mut ui, &library, 3);
        (ui, library)
    };
    let shown = |ui: &Harness, id: &str| widgets::find(&ui.app, id).is_ok();
    let saved = || std::fs::read_to_string(&layout_file).unwrap_or_default();
    let rect = |ui: &Harness, id: &str| widgets::find(&ui.app, id).expect(id).rect();
    let pane_size_command = |ui: &mut Harness, params: serde_json::Value| {
        let result = ui.editor.commands.execute("view.pane_size", &params);
        ui.render();
        result
    };

    let (mut ui, library) = launch();
    // The grid's one pane is the Library sidebar (#228).
    assert!(shown(&ui, "splitter.sidebar"));
    assert!(!shown(&ui, "splitter.side"));
    assert!(!shown(&ui, "splitter.filmstrip"));
    assert!(ui.editor.commands.is_enabled("view.pane_size"));
    let panes = layout::inspect(&ui.app)["panes"].clone();
    assert_eq!(
        panes
            .as_object()
            .map(|panes| panes.keys().map(String::as_str).collect::<Vec<_>>()),
        Some(vec!["side"]),
        "{panes}"
    );
    assert_eq!(panes["side"]["size"], 280.0);

    ui.press_key(Key::Home);
    ui.key('d');
    ui.render();
    assert_eq!(layout::View::of(&ui.app), layout::View::Develop);
    for (id, label, size) in [
        ("splitter.side", "Develop Panel Width", 280.0),
        ("splitter.filmstrip", "Filmstrip Height", 80.0),
    ] {
        let widget = widgets::find(&ui.app, id).expect(id).to_json();
        assert_eq!(widget["role"], "slider", "{widget}");
        assert_eq!(widget["label"], label, "{widget}");
        assert_eq!(widget["value"], size, "{widget}");
        assert_eq!(widget["minimum"], size, "{widget}");
    }
    assert_eq!(
        pane_json(&ui, "side"),
        serde_json::json!({ "size": 280.0, "default": 280.0, "max": 448.0 }),
        "the side panel grows to 40 % of 1120 px"
    );
    assert_eq!(
        pane_json(&ui, "filmstrip"),
        serde_json::json!({ "size": 80.0, "default": 80.0, "max": 252.0, "thumbnail": 56.0 }),
        "the filmstrip grows to 35 % of the 720 px below the window's menu bar"
    );
    let (_, splitter_top, splitter_width, _) = rect(&ui, "splitter.filmstrip");
    let (_, filmstrip_top, ..) = rect(&ui, "filmstrip");
    assert!(
        splitter_top < filmstrip_top && splitter_width > 700.0,
        "across the top of the filmstrip"
    );
    let slider = rect(&ui, "slider.light.exposure");
    let texture = (
        ui.app.get_requested_texture_width(),
        ui.app.get_requested_texture_height(),
    );

    // Dragging the side panel's splitter left widens it live, and keeps
    // the width on release; only the sliders' tracks grow.
    drag_widget(&mut ui, "splitter.side", (-120.0, 0.0), |ui| {
        assert_eq!(pane_size(ui, "side"), 400.0, "live");
        assert!(!saved().contains("side_width"), "kept on release");
    });
    assert_eq!(pane_size(&ui, "side"), 400.0);
    assert!(saved().contains("develop.side_width=400"), "{}", saved());
    let wide = rect(&ui, "slider.light.exposure");
    assert_eq!(wide.0, slider.0 - 120.0, "the label keeps its width");
    assert_eq!(wide.2, slider.2 + 120.0, "the value keeps its width");
    assert_eq!(
        ui.app.get_requested_texture_width(),
        texture.0 - 120,
        "the photo refits"
    );

    // The filmstrip's splitter heightens it, and its thumbnails with it.
    drag_widget(&mut ui, "splitter.filmstrip", (0.0, -100.0), |_| {});
    assert_eq!(pane_size(&ui, "filmstrip"), 180.0);
    assert_eq!(pane_json(&ui, "filmstrip")["thumbnail"], 156.0);
    assert_eq!(ui.app.get_requested_texture_height(), texture.1 - 100);
    let tiles: Vec<f32> = strip_tiles(&ui.app).iter().map(|tile| tile.x).collect();
    assert!(tiles.len() >= 2, "{tiles:?}");
    assert_eq!(tiles[1] - tiles[0], 162.0, "thumbnails 156 px apart by 6");
    assert!(
        saved().contains("develop.filmstrip_height=180"),
        "{}",
        saved()
    );

    // Neither grows past its bound, nor shrinks below today's size.
    drag_widget(&mut ui, "splitter.side", (-1_000.0, 0.0), |_| {});
    assert_eq!(pane_size(&ui, "side"), 448.0);
    drag_widget(&mut ui, "splitter.filmstrip", (0.0, -1_000.0), |_| {});
    assert_eq!(pane_size(&ui, "filmstrip"), 252.0);
    drag_widget(&mut ui, "splitter.filmstrip", (0.0, 1_000.0), |_| {});
    assert_eq!(pane_size(&ui, "filmstrip"), 80.0);
    assert!(
        !saved().contains("filmstrip_height"),
        "the default is not kept"
    );

    // Focused, its arrow keys move it; a screen reader steps it too.
    let side = widgets::find(&ui.app, "splitter.side").expect("splitter");
    let scope = side.item().first_child().expect("its focus scope");
    WindowInner::from_pub(ui.app.window()).set_focus_item(&scope, true, FocusReason::Programmatic);
    ui.press_key(Key::RightArrow);
    ui.render();
    assert_eq!(pane_size(&ui, "side"), 438.0, "right narrows it");
    ui.press_key(Key::LeftArrow);
    ui.press_key(Key::LeftArrow);
    ui.render();
    assert_eq!(
        pane_size(&ui, "side"),
        448.0,
        "left widens it, up to its bound"
    );
    ui.press_key(Key::UpArrow);
    ui.render();
    assert_eq!(pane_size(&ui, "side"), 448.0, "not across");
    side.item()
        .accessible_action(&AccessibilityAction::Decrement);
    ui.render();
    assert_eq!(pane_size(&ui, "side"), 438.0);
    side.item()
        .accessible_action(&AccessibilityAction::Increment);
    ui.render();
    assert_eq!(pane_size(&ui, "side"), 448.0);
    ui.app.invoke_focus_current();

    // A double-click resets it.
    double_click_widget(&mut ui, "splitter.side");
    assert_eq!(pane_size(&ui, "side"), 280.0);
    assert!(!saved().contains("side_width"), "{}", saved());
    assert_eq!(rect(&ui, "slider.light.exposure"), slider);

    // `view.pane_size` sets and resets it, within the same bounds.
    pane_size_command(
        &mut ui,
        serde_json::json!({ "pane": "side", "size": 9_000 }),
    )
    .expect("pane size");
    assert_eq!(pane_size(&ui, "side"), 448.0);
    pane_size_command(&mut ui, serde_json::json!({ "pane": "side", "size": 1 }))
        .expect("pane size");
    assert_eq!(pane_size(&ui, "side"), 280.0);
    assert!(pane_size_command(&mut ui, serde_json::json!({ "pane": "photo" })).is_err());
    pane_size_command(&mut ui, serde_json::json!({ "pane": "side", "size": 420 }))
        .expect("pane size");
    pane_size_command(
        &mut ui,
        serde_json::json!({ "pane": "filmstrip", "size": 200 }),
    )
    .expect("pane size");

    // A smaller window clamps them; a larger one brings them back.
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(800.0, 500.0));
    ui.render();
    assert_eq!(pane_size(&ui, "side"), 320.0, "40 % of 800 px");
    assert_eq!(pane_size(&ui, "filmstrip"), 161.0, "35 % of 460 px");
    let (photo_width, photo_height) = (
        ui.app.get_requested_texture_width(),
        ui.app.get_requested_texture_height(),
    );
    assert!(
        photo_width >= 400 && photo_height >= 200,
        "{photo_width}x{photo_height}"
    );
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
    ui.render();
    assert_eq!(pane_size(&ui, "side"), 420.0);
    assert_eq!(pane_size(&ui, "filmstrip"), 200.0);

    // Tab hides the side panel and its splitter; showing it brings back
    // its width. Shift+Tab hides both splitters.
    ui.press_key(Key::Tab);
    ui.render();
    assert!(!shown(&ui, "splitter.side"));
    assert!(shown(&ui, "splitter.filmstrip"));
    assert_eq!(pane_size(&ui, "side"), 420.0, "kept while hidden");
    ui.press_key(Key::Tab);
    ui.render();
    assert!(shown(&ui, "splitter.side"));
    assert_eq!(rect(&ui, "slider.light.exposure").2, slider.2 + 140.0);
    ui.shortcut(&[Key::Shift], Key::Tab.into());
    ui.render();
    assert!(!shown(&ui, "splitter.side"));
    assert!(!shown(&ui, "splitter.filmstrip"));
    ui.shortcut(&[Key::Shift], Key::Tab.into());
    ui.render();
    assert_eq!(pane_size(&ui, "filmstrip"), 200.0);

    // Compare has its own filmstrip height, and no side panel.
    ui.key('c');
    ui.render();
    assert_eq!(layout::View::of(&ui.app), layout::View::Compare);
    assert!(!shown(&ui, "splitter.side"));
    assert_eq!(pane_json(&ui, "side"), serde_json::Value::Null);
    assert_eq!(pane_size(&ui, "filmstrip"), 80.0);
    drag_widget(&mut ui, "splitter.filmstrip", (0.0, -60.0), |_| {});
    assert_eq!(pane_size(&ui, "filmstrip"), 140.0);
    assert!(
        pane_size_command(&mut ui, serde_json::json!({ "pane": "side", "size": 300 })).is_err()
    );
    ui.key('d');
    ui.render();
    assert_eq!(pane_size(&ui, "filmstrip"), 200.0);
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let remembered = saved();
    for line in [
        "develop.side_width=420",
        "develop.filmstrip_height=200",
        "compare.filmstrip_height=140",
    ] {
        assert!(remembered.contains(line), "{line} in {remembered}");
    }

    // The next launch remembers them (on a thread of its own: Slint's
    // platform is set once per thread).
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let (mut ui, library) = launch();
                ui.press_key(Key::Home);
                ui.key('d');
                ui.render();
                assert_eq!(pane_size(&ui, "side"), 420.0);
                assert_eq!(pane_size(&ui, "filmstrip"), 200.0);
                assert_eq!(pane_json(&ui, "filmstrip")["thumbnail"], 176.0);
                ui.key('c');
                ui.render();
                assert_eq!(pane_size(&ui, "filmstrip"), 140.0);
                library.borrow_mut().shutdown();
            })
            .join()
            .expect("second launch");
    });
    let _ = std::fs::remove_dir_all(&workspace);
}

/// #160: a wider Develop panel gives the sliders, not their labels or
/// values, the room, so a pixel of drag moves a slider less; an
/// Alt/Option-drag still previews the sharpening mask (#127).
#[test]
fn a_wider_develop_panel_gives_finer_sliders_and_keeps_the_alt_drag_preview() {
    use crate::control::widgets;
    use crate::develop::detail_preview_name;

    let workspace =
        std::env::temp_dir().join(format!("desktop-wide-panel-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.render();

    // How far exposure moves for a 20 px drag on its track.
    let per_drag = |ui: &mut Harness| {
        let slider = widgets::find(&ui.app, "slider.light.exposure").expect("slider");
        let from = slider.point(0.5, 0.5);
        ui.press(from.x, from.y);
        let start = ui.live_exposure();
        ui.wait(16);
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(from.x + 20.0, from.y),
        });
        let moved = ui.live_exposure() - start;
        ui.release(from.x + 20.0, from.y);
        ui.wait(1_000);
        ui.render();
        (moved, slider.rect().2)
    };
    let (narrow, narrow_width) = per_drag(&mut ui);
    ui.editor
        .commands
        .execute(
            "view.pane_size",
            &serde_json::json!({ "pane": "side", "size": 448 }),
        )
        .expect("widen");
    ui.render();
    let (fine, wide_width) = per_drag(&mut ui);
    assert_eq!(wide_width, narrow_width + 168.0);
    assert!(narrow > 0.0 && fine > 0.0, "{narrow} {fine}");
    assert!(
        fine < narrow * 0.8,
        "finer: {fine} EV per 20 px, from {narrow}"
    );

    // Alt-drag on Masking previews the mask until release.
    let slider = scroll_panel_to(&mut ui, "slider.detail.sharpen_masking");
    let from = slider.point(0.5, 0.5);
    ui.dispatch(WindowEvent::KeyPressed {
        text: Key::Alt.into(),
    });
    ui.press(from.x, from.y);
    ui.wait(16);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(from.x + 20.0, from.y),
    });
    assert_eq!(
        detail_preview_name(ui.editor.develop.detail_preview()),
        "mask"
    );
    ui.release(from.x + 20.0, from.y);
    ui.dispatch(WindowEvent::KeyReleased {
        text: Key::Alt.into(),
    });
    assert_eq!(
        detail_preview_name(ui.editor.develop.detail_preview()),
        "off"
    );
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// #160: dragging a splitter refits the photo live, through the same path
/// as a window resize, without developing it again: no source, linear or
/// spatial stage runs, only the final pass. Needs a GPU adapter; passes
/// without one.
#[test]
fn dragging_a_splitter_refits_the_photo_without_developing_it_again() {
    let Some(compositor) = headless_compositor() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-splitter-refit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    ui.editor.develop.start_on(compositor);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    ui.press_key(Key::Home);
    ui.key('d');
    ui.render();
    pump_develop(&ui, "open");
    let settle = |ui: &Harness, stage: &str| {
        let deadline = Instant::now() + Duration::from_secs(300);
        loop {
            ui.editor.develop.pump();
            slint::platform::update_timers_and_animations();
            assert_eq!(*ui.editor.fatal_error.borrow(), None, "{stage}");
            if ui.editor.develop.render_report().settled {
                break;
            }
            assert!(Instant::now() < deadline, "{stage}: timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    let runs = |ui: &Harness| ui.editor.develop.render_report().stats.expect("stats").runs;
    settle(&ui, "opened");
    let before = runs(&ui);
    let texture = ui.app.get_requested_texture_width();

    let presented = |ui: &Harness| runs(ui).final_pass;
    drag_widget(&mut ui, "splitter.side", (-160.0, 0.0), |ui| {
        // Mid-drag the photo already refits to the narrower viewport.
        let composed = presented(ui);
        assert_eq!(ui.app.get_requested_texture_width(), texture - 160);
        settle(ui, "mid-drag");
        assert!(presented(ui) > composed, "a refit frame mid-drag");
    });
    settle(&ui, "side panel");
    drag_widget(&mut ui, "splitter.filmstrip", (0.0, -120.0), |ui| {
        ui.editor.develop.pump();
    });
    settle(&ui, "filmstrip");
    double_click_widget(&mut ui, "splitter.side");
    settle(&ui, "reset");
    let after = runs(&ui);
    assert_eq!(ui.app.get_requested_texture_width(), texture);
    assert_eq!(
        (after.source, after.linear, after.spatial),
        (before.source, before.linear, before.spatial),
        "refitting develops nothing again"
    );
    assert!(after.final_pass > before.final_pass, "it refits: {after:?}");
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// #191: the grid's Info panel (View ▸ Show Info Panel, I) starts hidden, shows
/// the current photo's metadata in sections (the Fujifilm recipe only for
/// Fujifilm files), takes its width from the grid and fits a 13" screen;
/// `ui.inspect`'s `info` reports what it shows, also while hidden.
#[test]
fn info_panel_shows_the_current_photos_metadata_and_fits_a_13_inch_screen() {
    use crate::control::widgets;

    let fixtures = three_fixtures();
    let workspace = std::env::temp_dir().join(format!("desktop-info-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let commands = Rc::clone(&ui.editor.commands);
    let shown = |ui: &Harness, id: &str| widgets::find(&ui.app, id).is_ok();
    let report = |library: &RefCell<LibraryController>| {
        library.borrow().info_report().expect("a current photo")
    };
    let value = |report: &serde_json::Value, title: &str, label: &str| -> Option<String> {
        report["sections"]
            .as_array()?
            .iter()
            .find(|section| section["title"] == title)?["rows"]
            .as_array()?
            .iter()
            .find(|row| row["label"] == label)
            .and_then(|row| row["value"].as_str().map(str::to_owned))
    };

    assert!(commands.is_enabled("view.info"));
    assert!(!ui.app.global::<LayoutState>().get_info(), "starts hidden");
    assert!(!shown(&ui, "info"));
    let grid_width = |ui: &Harness| widgets::find(&ui.app, "grid").expect("grid").rect().2;
    let full = grid_width(&ui);

    // The first photo (the GFX 50R) is current; its report is there while
    // the panel is hidden.
    ui.press_key(Key::Home);
    let gfx = report(&library);
    assert_eq!(gfx["shown"], false);
    assert_eq!(gfx["photo"], "fujifilm-gfx-50r-iso100-compressed.raf");
    let titles: Vec<&str> = gfx["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|section| section["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles,
        [
            "Camera & Lens",
            "Exposure",
            "Capture",
            "Fujifilm recipe",
            "IPTC",
            "File"
        ]
    );
    assert_eq!(
        value(&gfx, "Camera & Lens", "Serial").as_deref(),
        Some("84055959")
    );
    assert_eq!(
        value(&gfx, "Camera & Lens", "Lens").as_deref(),
        Some("GF45mmF2.8 R WR")
    );
    assert_eq!(
        value(&gfx, "Fujifilm recipe", "White balance").as_deref(),
        Some("Daylight")
    );
    assert_eq!(
        value(&gfx, "IPTC", "Creator").as_deref(),
        Some("DANIEL LAWRENCE LU")
    );
    assert_eq!(value(&gfx, "File", "Sidecar").as_deref(), Some("None"));
    assert_eq!(gfx["details"]["camera"]["serial_number"], "84055959");

    // I shows it beside the grid, which gives up the panel's width.
    ui.key('i');
    ui.render();
    assert!(ui.app.global::<LayoutState>().get_info());
    assert!(shown(&ui, "info") && shown(&ui, "info.rows"));
    assert_eq!(report(&library)["shown"], true);
    assert_eq!(layout::inspect(&ui.app)["info"], true);
    let panel = ui.app.global::<Metrics>().get_panel_width();
    let (x, _, width, _) = widgets::find(&ui.app, "info").expect("info").rect();
    assert!((width - panel).abs() < 1.0, "{width}");
    assert!(
        (x + width - WIDTH as f32).abs() < 1.0,
        "at the right edge: {x}"
    );
    assert!(
        (full - grid_width(&ui) - panel).abs() < 1.5,
        "the grid reflowed"
    );
    // On a 13" MacBook (1440x900 less the title bar) it spans the grid's
    // height inside the window, its rows scrolling. (The software
    // renderer's buffer stays the harness's size, so this reads the layout
    // without drawing it.)
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    let (x, y, width, height) = widgets::find(&ui.app, "info").expect("info").rect();
    assert!(
        (x + width - 1440.0).abs() < 1.0 && (y + height - 891.0).abs() < 1.0,
        "{x} {y} {width} {height}"
    );
    let (_, rows_top, _, rows_height) = widgets::find(&ui.app, "info.rows").expect("rows").rect();
    assert!(rows_top >= y && rows_top + rows_height <= 891.5);
    // Beside the Library sidebar (#228).
    assert!(grid_width(&ui) >= 1440.0 - 2.0 * panel - 1.5);
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
    ui.render();
    let rows = ui.app.global::<InfoState>().get_rows();
    assert_eq!(
        rows.iter().filter(|row| row.heading).count(),
        titles.len(),
        "one heading per section"
    );
    assert_eq!(
        ui.app.global::<InfoState>().get_photo(),
        "fujifilm-gfx-50r-iso100-compressed.raf"
    );
    ui.snapshot("info-1-gfx");

    // It follows the current photo: the K10D has no Fujifilm recipe.
    ui.press_key(Key::End);
    ui.render();
    let k10d = report(&library);
    assert_eq!(k10d["photo"], "pentax-k10d-iso100.pef");
    assert_eq!(value(&k10d, "Fujifilm recipe", "Film simulation"), None);
    assert_eq!(
        value(&k10d, "Camera & Lens", "Firmware").as_deref(),
        Some("K10D Ver 1.31")
    );
    assert_eq!(
        ui.app.global::<InfoState>().get_photo(),
        "pentax-k10d-iso100.pef"
    );
    ui.snapshot("info-2-k10d");

    // The View menu's command hides it again, and the grid takes the width
    // back.
    commands
        .execute("view.info", &serde_json::json!({ "shown": false }))
        .expect("hide");
    ui.render();
    assert!(!shown(&ui, "info"));
    assert!((grid_width(&ui) - full).abs() < 1.0);

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Types `text` into whatever has the keyboard focus, key by key.
fn type_text(ui: &Harness, text: &str) {
    for letter in text.chars() {
        ui.key(letter);
    }
}

/// Records what the sidecar hook is told, as #171's writer will be.
struct RecordingSidecars(Rc<RefCell<Vec<(PathBuf, photo_metadata::Descriptive)>>>);

impl library::describe::SidecarWriter for RecordingSidecars {
    fn descriptive_changed(
        &mut self,
        photos: &[(&Path, &photo_metadata::Descriptive)],
    ) -> Result<(), String> {
        let mut seen = self.0.borrow_mut();
        seen.extend(
            photos
                .iter()
                .map(|(path, descriptive)| (path.to_path_buf(), (*descriptive).clone())),
        );
        Ok(())
    }
}

/// #191 phase 2: the Info panel's Edit Metadata fields edit the catalog
/// (never the originals) for the selected photo, or every selected photo
/// with mixed values shown as such; typing never culls, and Cmd+Z while
/// typing undoes the text, not the Library; Return commits one undo step
/// and gives the keys back to the grid; keywords complete from the
/// catalog; the filter bar searches the file name, title, caption and
/// keywords and filters on keywords; the Loupe edits its own photo; and it
/// all fits a 13" screen.
#[test]
fn info_panel_edits_metadata_in_the_catalog_and_the_filter_bar_searches_it() {
    use crate::control::widgets;

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-describe-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let originals = |_: ()| -> Vec<(PathBuf, u64, std::time::SystemTime)> {
        let mut files: Vec<_> = std::fs::read_dir(&fixtures)
            .expect("fixtures")
            .filter_map(Result::ok)
            .map(|entry| {
                let meta = entry.metadata().expect("metadata");
                (entry.path(), meta.len(), meta.modified().expect("mtime"))
            })
            .collect();
        files.sort();
        files
    };
    let before_files = originals(());
    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let sidecars = Rc::new(RefCell::new(Vec::new()));
    library
        .borrow_mut()
        .set_sidecar_writer(Some(Box::new(RecordingSidecars(Rc::clone(&sidecars)))));
    let commands = Rc::clone(&ui.editor.commands);
    let app = ui.app.clone_strong();
    let info = app.global::<InfoState>();
    let field = |id: &str| -> InfoField {
        info.get_fields()
            .iter()
            .find(|field| field.id == id)
            .unwrap_or_else(|| panic!("no field {id}"))
    };
    let photo = |library: &RefCell<LibraryController>, name: &str| {
        library
            .borrow()
            .photos()
            .into_iter()
            .find(|photo| photo.file_name.contains(name))
            .cloned()
            .expect("photo")
    };
    let title_of = |library: &RefCell<LibraryController>, name: &str| {
        photo(library, name)
            .effective_descriptive()
            .and_then(|descriptive| descriptive.title.clone())
            .unwrap_or_default()
    };
    let keywords_of = |library: &RefCell<LibraryController>, name: &str| {
        photo(library, name)
            .effective_descriptive()
            .map(|descriptive| descriptive.keywords.clone())
            .unwrap_or_default()
    };
    let steps = |ui: &Harness| ui.app.global::<CullState>().get_undo_label().to_string();

    // Edit Metadata (Photo menu) opens the fields under the Info panel,
    // showing the panel; the GFX's own creator is there to edit.
    ui.press_key(Key::Home);
    assert!(commands.is_enabled("info.edit"));
    assert!(!info.get_editing());
    commands
        .execute("info.edit", &serde_json::json!({ "on": true }))
        .expect("edit");
    ui.render();
    assert!(info.get_editing() && info.get_editable());
    assert!(ui.app.global::<LayoutState>().get_info());
    assert!(widgets::find(&ui.app, "info.fields").is_ok());
    assert_eq!(field("creator").value, "DANIEL LAWRENCE LU");
    assert_eq!(field("title").value, "");
    assert_eq!(info.get_edit_note(), "");
    let report = library.borrow().info_report().expect("report");
    assert_eq!(report["edit"]["open"], true);
    assert_eq!(report["edit"]["photos"], 1);

    // Typing letters that are culling keys types them; nothing is culled.
    let culled = photo(&library, "gfx").culling;
    click_widget(&mut ui, "info.field.title");
    type_text(&ui, "Pux 15 harbour");
    ui.render();
    assert_eq!(photo(&library, "gfx").culling, culled, "typing never culls");
    assert_eq!(title_of(&library, "gfx"), "", "not stored before Return");
    // Cmd+Z while typing is the field's own undo, not the Library's.
    let undo_before = steps(&ui);
    ui.shortcut(&[Key::Control], 'z');
    ui.render();
    assert_eq!(steps(&ui), undo_before);
    assert_eq!(photo(&library, "gfx").culling, culled);
    // Select the field's text and type over it, then Return commits it as
    // one undo step and gives the keys back to the grid.
    ui.shortcut(&[Key::Control], 'a');
    type_text(&ui, "Harbour at dusk");
    ui.press_key(Key::Return);
    ui.render();
    assert_eq!(title_of(&library, "gfx"), "Harbour at dusk");
    assert_eq!(field("title").value, "Harbour at dusk");
    assert_eq!(steps(&ui), "Undo Edit Title");
    ui.key('3');
    ui.render();
    assert_eq!(
        photo(&library, "gfx").culling.rating,
        3,
        "the grid has the keys"
    );
    ui.snapshot("describe-1-title");

    // Esc drops what was typed.
    click_widget(&mut ui, "info.field.caption");
    type_text(&ui, "never stored");
    ui.press_key(Key::Escape);
    ui.render();
    let caption = photo(&library, "gfx")
        .effective_descriptive()
        .and_then(|descriptive| descriptive.caption.clone())
        .unwrap_or_default();
    assert_eq!(caption, "");

    // Keywords from the control channel, then the K10D's from the field,
    // completing one from the catalog with Tab.
    commands
        .execute(
            "info.set",
            &serde_json::json!({ "field": "keywords", "value": "harbour, night" }),
        )
        .expect("keywords");
    assert_eq!(keywords_of(&library, "gfx"), ["harbour", "night"]);
    ui.press_key(Key::End);
    ui.render();
    click_widget(&mut ui, "info.field.keywords");
    type_text(&ui, "ha");
    ui.render();
    assert_eq!(
        info.get_suggestions().iter().collect::<Vec<_>>(),
        ["harbour"]
    );
    assert!(widgets::find(&ui.app, "info.suggestions").is_ok());
    ui.press_key(Key::Tab);
    type_text(&ui, "boat");
    ui.snapshot("describe-2-keywords");
    ui.press_key(Key::Return);
    ui.render();
    // Keywords are kept in name order (#228 step 2).
    assert_eq!(keywords_of(&library, "k10d"), ["boat", "harbour"]);

    // All three: the title differs (Mixed), the keywords they share
    // (none) are the value and the rest are listed; a keyword typed there
    // is added to every photo, keeping each one's own.
    commands
        .execute("library.select_all", &serde_json::Value::Null)
        .expect("select all");
    ui.render();
    assert_eq!(info.get_edit_note(), "Applies to 3 selected photos");
    let title = field("title");
    assert!(title.mixed && title.value.is_empty() && title.placeholder == "Mixed");
    let keywords = field("keywords");
    assert!(keywords.mixed && keywords.value.is_empty());
    assert_eq!(keywords.hint, "On some: boat, harbour, night");
    ui.snapshot("describe-3-mixed");
    // Committing a mixed field empty changes nothing.
    click_widget(&mut ui, "info.field.title");
    ui.press_key(Key::Return);
    assert_eq!(title_of(&library, "gfx"), "Harbour at dusk");
    click_widget(&mut ui, "info.field.keywords");
    type_text(&ui, "Denmark");
    ui.press_key(Key::Return);
    ui.render();
    assert_eq!(
        keywords_of(&library, "gfx"),
        ["Denmark", "harbour", "night"]
    );
    assert_eq!(
        keywords_of(&library, "k10d"),
        ["boat", "Denmark", "harbour"]
    );
    assert_eq!(keywords_of(&library, "x-pro2"), ["Denmark"]);
    assert_eq!(steps(&ui), "Undo Edit Keywords (3 Photos)");
    assert_eq!(field("keywords").value, "Denmark");
    // A creator for all of them replaces each one's own.
    commands
        .execute(
            "info.set",
            &serde_json::json!({ "field": "creator", "value": "Thomas Kjær" }),
        )
        .expect("creator");
    assert_eq!(field("creator").value, "Thomas Kjær");
    assert!(!field("creator").mixed);

    // Undo and redo, as Edit ▸ Undo does.
    commands
        .execute("edit.undo", &serde_json::Value::Null)
        .expect("undo creator");
    assert_eq!(field("creator").value, "");
    assert!(field("creator").mixed);
    commands
        .execute("edit.undo", &serde_json::Value::Null)
        .expect("undo keywords");
    assert_eq!(keywords_of(&library, "x-pro2"), Vec::<String>::new());
    assert_eq!(keywords_of(&library, "gfx"), ["harbour", "night"]);
    commands
        .execute("edit.redo", &serde_json::Value::Null)
        .expect("redo keywords");
    assert_eq!(keywords_of(&library, "x-pro2"), ["Denmark"]);

    // The sidecar hook heard of every change, with the effective values.
    {
        let seen = sidecars.borrow();
        assert!(!seen.is_empty());
        let (path, last) = seen.last().expect("a change");
        assert!(path.is_file() && raw_loader::formats::is_raw_path(path));
        assert!(last.keywords.iter().any(|keyword| keyword == "Denmark"));
    }

    // The filter bar: the search field filters as you type on the title
    // (and file name, caption and keywords), suggesting keywords; Tab
    // filters on the first, and its chip stops it.
    click_widget(&mut ui, "filter.search");
    type_text(&ui, "dusk");
    ui.render();
    assert_eq!(library.borrow().filter().text, "dusk");
    assert_eq!(library.borrow().shown_count(), 1);
    assert_eq!(ui.app.global::<LibraryState>().get_filter().text, "dusk");
    ui.shortcut(&[Key::Control], 'a');
    type_text(&ui, "har");
    ui.render();
    assert_eq!(library.borrow().shown_count(), 2);
    assert!(widgets::find(&ui.app, "filter.suggestion.harbour").is_ok());
    ui.snapshot("describe-4-search");
    ui.press_key(Key::Tab);
    ui.render();
    let harbour = library.borrow().keyword_named("harbour").expect("harbour");
    assert_eq!(library.borrow().filter().keywords, [harbour]);
    assert_eq!(library.borrow().filter().text, "");
    assert_eq!(library.borrow().shown_count(), 2);
    click_widget(&mut ui, "filter.keyword.harbour");
    assert!(library.borrow().filter().keywords.is_empty());
    assert_eq!(library.borrow().shown_count(), 3);
    // With nothing typed, Esc gives the keys back to the grid.
    ui.press_key(Key::Escape);
    let undo_before = steps(&ui);
    ui.key('2');
    ui.render();
    assert_eq!(library.borrow().filter().text, "");
    assert_ne!(steps(&ui), undo_before, "2 rated in the grid");
    // The file name, from the control channel, and Esc clears the field.
    commands
        .execute("library.filter", &serde_json::json!({ "text": "K10D" }))
        .expect("search");
    ui.render();
    assert_eq!(library.borrow().shown_count(), 1);
    commands
        .execute(
            "library.filter",
            &serde_json::json!({ "text": "", "keyword": "Denmark", "on": true }),
        )
        .expect("keyword");
    assert_eq!(library.borrow().shown_count(), 3);
    commands
        .execute("library.filter", &serde_json::json!({ "clear": true }))
        .expect("clear");
    assert!(library.borrow().filter().keywords.is_empty());

    // On a 13" screen the panel, with the fields open, stays inside the
    // window, its fields starting near the top.
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    let (x, y, width, height) = widgets::find(&ui.app, "info").expect("info").rect();
    assert!(
        (x + width - 1440.0).abs() < 1.0 && (y + height - 891.0).abs() < 1.0,
        "{x} {y} {width} {height}"
    );
    let (_, top, _, _) = widgets::find(&ui.app, "info.fields")
        .expect("fields")
        .rect();
    assert!(top >= y && top < y + 120.0, "{top}");
    let (search_x, _, search_width, _) = widgets::find(&ui.app, "filter.search")
        .expect("search")
        .rect();
    assert!(search_x + search_width < 1440.0 - width);
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
    ui.render();

    // In the Loupe the fields edit the photo it shows, not the selection.
    ui.press_key(Key::Home);
    ui.key('e');
    ui.render();
    assert!(ui.app.global::<LoupeState>().get_active());
    assert_eq!(library.borrow().edit_targets().len(), 1);
    commands
        .execute(
            "info.set",
            &serde_json::json!({ "field": "city", "value": "København" }),
        )
        .expect("city");
    assert_eq!(field("city").value, "København");
    let city = |library: &RefCell<LibraryController>, name: &str| {
        photo(library, name)
            .effective_descriptive()
            .and_then(|descriptive| descriptive.location.city.clone())
            .unwrap_or_default()
    };
    assert_eq!(city(&library, "gfx"), "København");
    assert_eq!(city(&library, "k10d"), "");
    ui.snapshot("describe-5-loupe");
    ui.press_key(Key::Escape);
    ui.render();

    // A new Library reads the edits back from the catalog.
    library.borrow_mut().shutdown();
    drop(library);
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().open_folder(&fixtures).expect("reopen");
    let deadline = Instant::now() + Duration::from_secs(60);
    while !library.borrow().is_idle() || library.borrow().photos().len() < 3 {
        assert!(Instant::now() < deadline, "reopening timed out");
        library.borrow_mut().drain();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(title_of(&library, "gfx"), "Harbour at dusk");
    assert_eq!(keywords_of(&library, "x-pro2"), ["Denmark"]);
    assert_eq!(city(&library, "gfx"), "København");
    library.borrow_mut().shutdown();
    drop(library);
    drop(app);
    drop(ui);

    // The originals are untouched.
    assert_eq!(originals(()), before_files);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// A Library with the three fixtures in its grid, for the Loupe's checks.
fn loupe_library(
    name: &str,
) -> (
    Harness,
    Rc<RefCell<LibraryController>>,
    PathBuf,
    Vec<PhotoId>,
) {
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-loupe-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let ids = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.id.clone())
        .collect();
    (ui, library, workspace, ids)
}

/// The Loupe (#190) opens from every view and leaves to every view: E
/// from the grid, Develop, Compare and Survey, Space and Return from the
/// grid; Return, Esc and G back to the grid, D to Develop, C to Compare
/// and N to Survey. Space in the Loupe toggles the zoom, Fit and 100 % or
/// the last zoom used (#196).
#[test]
fn the_loupe_is_entered_and_left_from_every_view() {
    use crate::control::widgets;

    let (mut ui, library, workspace, ids) = loupe_library("views");
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let state = app.global::<LibraryState>();
    let loupe = app.global::<LoupeState>();
    let open = |ui: &Harness| ui.editor.edits.borrow().photo_id().cloned();
    let shown = |ui: &Harness, id: &str| widgets::find(&ui.app, id).is_ok();
    let view = |ui: &mut Harness| {
        ui.render();
        layout::View::of(&ui.app)
    };
    let in_loupe = |ui: &mut Harness| {
        assert_eq!(view(ui), layout::View::Loupe);
        assert!(crate::loupe::active(&ui.app));
        assert!(shown(ui, "info"), "the Info panel");
        assert!(!shown(ui, "slider.light.exposure"), "no develop controls");
        assert!(shown(ui, "develop.viewport"));
        assert!(shown(ui, "filmstrip"));
        assert!(shown(ui, "cull.status"), "the culling chip");
    };
    let in_grid = |ui: &mut Harness| {
        assert_eq!(view(ui), layout::View::Library);
        assert!(!ui.app.global::<LoupeState>().get_active());
        assert!(!shown(ui, "info"));
    };

    // From the grid: E, Space and Return open the selected photo; G, Esc
    // and Return return with it still selected.
    ui.press_key(Key::RightArrow);
    assert!(commands.is_enabled("view.loupe"));
    ui.key('e');
    in_loupe(&mut ui);
    assert_eq!(open(&ui), Some(ids[1].clone()));
    assert!(!commands.is_enabled("view.loupe"), "already showing");
    ui.key('g');
    in_grid(&mut ui);
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]));
    ui.press_key(Key::Space);
    in_loupe(&mut ui);
    // Space zooms instead (#196): Fit to 100 %, back to Fit, and after 1:2
    // and Fit, to 1:2. A stand-in photo gives the headless view a size.
    install_input(&ui.app, Rc::clone(&ui.editor.develop) as Rc<dyn InputHost>);
    ui.editor.develop.set_test_photo(develop::TestPhoto {
        stored: (6000, 4000),
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: None,
        lens: None,
        dynamic_range: None,
        chromatic: false,
    });
    let zoom = |ui: &Harness| ui.editor.develop.view_state().expect("view").zoom();
    let fitted = |ui: &Harness| ui.editor.develop.view_state().expect("view").is_fit();
    assert!(fitted(&ui));
    ui.press_key(Key::Space);
    in_loupe(&mut ui);
    assert_eq!(zoom(&ui), 1.0, "Space zooms to 100 %");
    ui.press_key(Key::Space);
    in_loupe(&mut ui);
    assert!(fitted(&ui), "and back to Fit");
    ui.shortcut(&[Key::Control], '2');
    assert_eq!(zoom(&ui), 0.5);
    ui.key('f');
    assert!(fitted(&ui));
    ui.press_key(Key::Space);
    assert_eq!(zoom(&ui), 0.5, "the last zoom used");
    ui.key('z');
    assert!(fitted(&ui), "Z toggles alike");
    ui.editor.develop.clear_test_photo();
    ui.press_key(Key::Return);
    in_grid(&mut ui);
    ui.press_key(Key::Space);
    in_loupe(&mut ui);
    ui.press_key(Key::Return);
    in_grid(&mut ui);
    ui.press_key(Key::Return);
    in_loupe(&mut ui);
    ui.press_key(Key::Return);
    in_grid(&mut ui);
    ui.key('e');
    in_loupe(&mut ui);
    ui.press_key(Key::Escape);
    in_grid(&mut ui);
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]));
    // The header's Loupe button does the same.
    let button = widgets::find(&ui.app, "mode.loupe").expect("Loupe button");
    ui.click(button.point(0.5, 0.5).x, button.point(0.5, 0.5).y);
    in_loupe(&mut ui);
    assert_eq!(
        widgets::find(&ui.app, "mode.loupe")
            .expect("button")
            .to_json()["checked"],
        true
    );

    // D opens Develop on the same photo; E comes back.
    ui.key('d');
    assert_eq!(view(&mut ui), layout::View::Develop);
    assert!(!loupe.get_active());
    assert!(shown(&ui, "slider.light.exposure"));
    assert!(!shown(&ui, "info"));
    assert!(!shown(&ui, "cull.status"), "Develop drops the culling chip");
    assert_eq!(open(&ui), Some(ids[1].clone()));
    ui.key('e');
    in_loupe(&mut ui);
    assert_eq!(open(&ui), Some(ids[1].clone()));

    // C compares the Loupe's photo with the next; E from Compare shows the
    // active side in the Loupe.
    ui.key('c');
    assert_eq!(view(&mut ui), layout::View::Compare);
    assert!(!loupe.get_active(), "Compare replaces the Loupe");
    assert_eq!(ui.editor.candidate(), Some(ids[2].clone()));
    ui.press_key(Key::Tab);
    assert_eq!(app.global::<CompareState>().get_active_pane(), 1);
    ui.key('e');
    in_loupe(&mut ui);
    assert!(ui.editor.candidate().is_none(), "the comparison ended");
    assert_eq!(open(&ui), Some(ids[2].clone()), "the active side");
    // View > Library Grid ends a comparison in the grid, as G and Esc do;
    // in the grid it is disabled.
    ui.key('c');
    assert_eq!(view(&mut ui), layout::View::Compare);
    assert!(commands.is_enabled("view.grid"));
    commands
        .execute("view.grid", &serde_json::Value::Null)
        .expect("grid");
    in_grid(&mut ui);
    assert!(ui.editor.candidate().is_none(), "the comparison ended");
    assert!(!commands.is_enabled("view.grid"), "already in the grid");
    commands
        .execute("library.select", &serde_json::json!({ "index": 2 }))
        .expect("select");
    ui.key('e');
    in_loupe(&mut ui);

    // N surveys the grid's selection; E shows its active photo.
    ui.key('n');
    ui.render();
    assert!(app.global::<SurveyState>().get_active());
    assert!(state.get_active());
    assert!(!loupe.get_active());
    ui.key('e');
    in_loupe(&mut ui);
    assert!(!app.global::<SurveyState>().get_active());
    assert_eq!(open(&ui), Some(ids[2].clone()));

    // Develop's tools and view modes close on the way in: the before look
    // and the clipping overlay.
    ui.key('d');
    ui.app.set_controls_enabled(true);
    ui.app.set_loading(false);
    ui.app.invoke_focus_current();
    ui.key('y');
    assert!(app.global::<SettingsSync>().get_showing_before());
    ui.key('j');
    assert!(!ui.editor.develop.clipping().is_off());
    ui.key('e');
    in_loupe(&mut ui);
    assert!(!app.global::<SettingsSync>().get_showing_before());
    assert!(ui.editor.develop.clipping().is_off());
    // So do the detail previews, the vignetting falloff and the vignette
    // mask (#189) among them; the Loupe cannot show one.
    for mode in ["falloff", "vignette", "mask"] {
        ui.key('d');
        ui.app.set_controls_enabled(true);
        ui.app.set_loading(false);
        ui.app.invoke_focus_current();
        commands
            .execute("view.detail_preview", &serde_json::json!({ "mode": mode }))
            .expect("detail preview");
        assert_eq!(
            crate::develop::detail_preview_name(ui.editor.develop.detail_preview()),
            mode
        );
        ui.key('e');
        in_loupe(&mut ui);
        assert_eq!(
            ui.editor.develop.detail_preview(),
            crate::develop::ViewPreview::Off
        );
        assert_eq!(
            app.global::<crate::DetailPreview>().get_mode().as_str(),
            "off"
        );
        assert!(
            commands
                .execute("view.detail_preview", &serde_json::json!({ "mode": mode }))
                .is_err(),
            "{mode} is not a Loupe view mode"
        );
    }
    // G goes to the grid, D from there to Develop as before.
    ui.key('g');
    in_grid(&mut ui);
    ui.key('d');
    assert_eq!(view(&mut ui), layout::View::Develop);
    ui.key('g');
    in_grid(&mut ui);

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Culling in the Loupe (#190): the keys cull the shown photo, its chip
/// follows, Auto Advance and Shift move on, Left and Right follow the
/// grid's filtered order with a stand-in at once, Cmd-Z undoes the
/// Library's step, and the develop keys do nothing. Develop keeps the
/// keys, with a toast instead of the chip.
#[test]
fn the_loupe_culls_and_steps_in_the_grids_order() {
    use crate::control::widgets;

    let (mut ui, library, workspace, ids) = loupe_library("culling");
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let cull = app.global::<CullState>();
    let open = |ui: &Harness| ui.editor.edits.borrow().photo_id().cloned();
    let flag_of = |index: usize| {
        library
            .borrow()
            .culling_of(&ids[index])
            .expect("culling")
            .flag
    };
    let rating_of = |index: usize| {
        library
            .borrow()
            .culling_of(&ids[index])
            .expect("culling")
            .rating
    };

    ui.press_key(Key::Home);
    ui.key('e');
    ui.render();
    assert!(crate::loupe::active(&app));
    assert_eq!(open(&ui), Some(ids[0].clone()));

    // The Info panel (#191) shows the Loupe's photo, in its sections.
    let names: Vec<String> = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.file_name.clone())
        .collect();
    let name = |index: usize| names[index].clone();
    let info_photo = |ui: &Harness| ui.app.global::<InfoState>().get_photo().to_string();
    assert_eq!(info_photo(&ui), name(0));
    let report = library.borrow().info_report().expect("info");
    assert_eq!(report["photo"], name(0).as_str());
    assert_eq!(report["shown"], true, "the side panel is the Info panel");
    let titles: Vec<&str> = report["sections"]
        .as_array()
        .expect("sections")
        .iter()
        .filter_map(|section| section["title"].as_str())
        .collect();
    for title in ["Camera & Lens", "Exposure", "File"] {
        assert!(titles.contains(&title), "{title} in {titles:?}");
    }
    assert!(widgets::unlabelled(&ui.app).is_empty());
    ui.snapshot("loupe-1-shown");

    // The keys cull the shown photo; the chip follows, no toast.
    ui.key('p');
    ui.key('2');
    ui.key('6');
    assert_eq!(flag_of(0), Flag::Picked);
    assert_eq!(rating_of(0), 2);
    let info = cull.get_develop();
    assert_eq!((info.flag, info.rating, info.label), (1, 2, 1));
    assert!(!cull.get_toast_visible(), "the Loupe shows the chip");
    ui.render();
    let chip = widgets::find(&ui.app, "cull.status").expect("chip");
    assert_eq!(chip.label.as_deref(), Some("Picked, 2 stars, Red label"));
    assert_eq!(open(&ui), Some(ids[0].clone()), "no advance");
    ui.snapshot("loupe-2-culled");

    // Cmd-Z undoes the Library's last step, as in the grid.
    assert_eq!(app.global::<CullState>().get_undo_label(), "Undo Red Label");
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(cull.get_develop().label, 0);
    ui.key('6');

    // Shift moves on; so does Auto Advance, staying in the Loupe.
    ui.shortcut(&[Key::Shift], 'X');
    assert_eq!(flag_of(0), Flag::Rejected);
    assert_eq!(open(&ui), Some(ids[1].clone()));
    assert!(crate::loupe::active(&app));
    commands
        .execute("cull.auto_advance", &serde_json::json!({ "on": true }))
        .expect("auto advance");
    ui.key('3');
    assert_eq!(rating_of(1), 3);
    assert_eq!(open(&ui), Some(ids[2].clone()));
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));
    commands
        .execute("cull.auto_advance", &serde_json::json!({ "on": false }))
        .expect("auto advance off");

    // The develop keys do nothing in the Loupe.
    for letter in ['r', 'q', 'w', 'j', 'y'] {
        ui.key(letter);
    }
    ui.render();
    assert!(!app.global::<CropState>().get_active());
    assert!(!app.global::<SpotState>().get_active());
    assert!(!app.global::<WhiteBalanceState>().get_picking());
    assert!(ui.editor.develop.clipping().is_off());
    assert!(!app.global::<SettingsSync>().get_showing_before());
    for command in [
        "crop.toggle",
        "develop.spot.toggle",
        "develop.set",
        "view.clipping",
        "view.before",
        "settings.paste",
        "settings.copy",
    ] {
        assert!(!commands.is_enabled(command), "{command} in the Loupe");
    }
    assert!(commands.is_enabled("view.zoom") && commands.is_enabled("nav.step"));

    // Left and Right follow the grid's filtered order: rejected photo 0
    // is filtered out, so Left stops at photo 1. Each step shows a
    // stand-in at once and prefetches on.
    commands
        .execute(
            "library.filter",
            &serde_json::json!({ "flag": "unflagged" }),
        )
        .expect("filter");
    ui.render();
    assert_eq!(grid_ids(&library), vec![ids[1].clone(), ids[2].clone()]);
    ui.press_key(Key::LeftArrow);
    assert_eq!(open(&ui), Some(ids[1].clone()));
    assert!(ui.app.get_standin_visible(), "a stand-in shows at once");
    ui.press_key(Key::LeftArrow);
    assert_eq!(open(&ui), Some(ids[1].clone()), "photo 0 is filtered out");
    ui.press_key(Key::RightArrow);
    assert_eq!(open(&ui), Some(ids[2].clone()));
    assert_eq!(info_photo(&ui), name(2), "Info follows the step");
    ui.press_key(Key::RightArrow);
    assert_eq!(open(&ui), Some(ids[2].clone()), "the end");
    commands
        .execute("library.filter", &serde_json::json!({ "clear": true }))
        .expect("clear");

    // Develop keeps the culling keys, without the chip: a toast says what
    // the key did and goes after Metrics.toast-duration.
    ui.key('d');
    ui.render();
    assert_eq!(layout::View::of(&app), layout::View::Develop);
    ui.key('4');
    assert_eq!(rating_of(2), 4);
    assert!(cull.get_toast_visible());
    assert_eq!(cull.get_toast(), "4 Stars");
    ui.render();
    assert!(widgets::find(&ui.app, "cull.status").is_err(), "no chip");
    let toast = widgets::find(&ui.app, "develop.cull_toast").expect("toast");
    let (x, y, width, height) = toast.rect();
    let (viewport_x, viewport_y, viewport_width, viewport_height) =
        widgets::find(&ui.app, "develop.viewport")
            .expect("viewport")
            .rect();
    assert!(x > viewport_x && x + width < viewport_x + viewport_width);
    assert!(y > viewport_y && y + height < viewport_y + viewport_height);
    ui.snapshot("loupe-3-develop-toast");
    let duration = app.global::<Metrics>().get_toast_duration();
    ui.wait(u64::try_from(duration).expect("duration") / 2);
    ui.render();
    ui.key('5');
    assert_eq!(cull.get_toast(), "5 Stars");
    ui.wait(u64::try_from(duration).expect("duration") / 2 + 50);
    ui.render();
    assert!(cull.get_toast_visible(), "a later toast restarts the time");
    ui.wait(u64::try_from(duration).expect("duration"));
    ui.render();
    assert!(!cull.get_toast_visible());
    assert!(widgets::find(&ui.app, "develop.cull_toast").is_err());
    // E brings the photo back into the Loupe, where the chip shows.
    ui.key('e');
    ui.render();
    let chip = widgets::find(&ui.app, "cull.status").expect("chip");
    assert_eq!(chip.label.as_deref(), Some("Unflagged, 5 stars"));

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Pumps Develop until the open photo settles, checking at every tick
/// that its stand-in stays until a complete frame replaces it (#196).
/// Returns how the hand-over went.
fn watch_handover(ui: &Harness, stage: &str) -> develop::Handover {
    assert!(ui.app.get_standin_visible(), "{stage}: a stand-in at once");
    assert!(ui.app.get_frame_held(), "{stage}: the frame waits under it");
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        ui.editor.develop.pump();
        slint::platform::update_timers_and_animations();
        assert_eq!(*ui.editor.fatal_error.borrow(), None, "{stage}");
        let report = ui.editor.develop.render_report();
        let handover = report.handover;
        match handover.shown {
            None => {
                assert!(ui.app.get_standin_visible(), "{stage}: the stand-in waits");
                assert!(ui.app.get_frame_held(), "{stage}: no frame shows yet");
            }
            Some(shown) => {
                assert!(handover.over_standin, "{stage}");
                assert!(
                    !develop::is_draft(&shown),
                    "{stage}: {shown:?} replaced the stand-in incomplete"
                );
                assert!(!ui.app.get_frame_held(), "{stage}: the frame shows");
            }
        }
        if report.settled {
            return handover;
        }
        assert!(Instant::now() < deadline, "{stage}: timed out");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// #196: stepping in the Loupe (or Develop) never shows a partial frame.
/// The stand-in stays until the photo's first complete frame, which then
/// fades in over it for `Metrics.photo-crossfade` (a cut under Reduce
/// Motion) before the stand-in goes. Cold steps onto photos whose Fit view
/// needs tiles at this viewport (the X-Pro2 at 1:2, the K10D at 1:1), whose
/// first frames are the binned draft and then a part of the tiles. Needs a
/// GPU adapter; passes without one.
#[test]
fn a_step_shows_the_stand_in_until_the_photo_is_complete() {
    let Some(compositor) = headless_compositor() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let (ui, library, workspace, ids) = loupe_library("handover");
    ui.editor.develop.start_on(compositor);
    // A large screen, where Fit needs the finer levels' tiles. Never
    // rendered from here on: the software renderer cannot draw the
    // viewport's GPU texture.
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(2560.0, 1600.0));
    let token = Duration::from_millis(
        u64::try_from(ui.app.global::<crate::Metrics>().get_photo_crossfade()).expect("ms"),
    );
    assert!(
        (Duration::from_millis(80)..=Duration::from_millis(200)).contains(&token),
        "{token:?}"
    );
    let fade = crate::motion::photo_crossfade(&ui.app);
    let open = |ui: &Harness| ui.editor.edits.borrow().photo_id().cloned();
    let faded = |ui: &Harness, stage: &str| {
        assert_eq!(
            ui.app.get_frame_fade(),
            i64::try_from(fade.as_millis()).expect("ms"),
            "{stage}"
        );
        if !fade.is_zero() {
            assert!(ui.app.get_standin_visible(), "{stage}: under the fade");
        }
        ui.wait(u64::try_from(fade.as_millis()).expect("ms") + 20);
        slint::platform::update_timers_and_animations();
        assert!(
            !ui.app.get_standin_visible(),
            "{stage}: gone after the fade"
        );
    };

    // The X-Pro2 opens in the Loupe; Right steps on to the K10D before
    // the X-Pro2 has a frame, so both are cold.
    ui.editor
        .commands
        .execute("library.select", &serde_json::json!({ "index": 1 }))
        .expect("select");
    ui.key('e');
    assert!(crate::loupe::active(&ui.app));
    assert_eq!(open(&ui), Some(ids[1].clone()));
    assert!(ui.app.get_standin_visible() && ui.app.get_frame_held());
    ui.press_key(Key::RightArrow);
    assert_eq!(open(&ui), Some(ids[2].clone()));
    let k10d = watch_handover(&ui, "K10D");
    let shown = k10d.shown.expect("shown");
    assert!(
        shown.visible_tiles > 0,
        "Fit needs tiles at this viewport: {shown:?}"
    );
    assert!(
        k10d.held > 0,
        "the binned draft and partly tiled frames waited: {k10d:?}"
    );
    faded(&ui, "K10D");

    // Back to the X-Pro2, wherever its decode has got to.
    ui.press_key(Key::LeftArrow);
    assert_eq!(open(&ui), Some(ids[1].clone()));
    watch_handover(&ui, "X-Pro2");
    faded(&ui, "X-Pro2");

    // Develop steps the same way.
    ui.key('d');
    assert!(!crate::loupe::active(&ui.app));
    ui.press_key(Key::LeftArrow);
    assert_eq!(open(&ui), Some(ids[0].clone()));
    watch_handover(&ui, "GFX 50R in Develop");
    faded(&ui, "GFX 50R in Develop");

    ui.editor.develop.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The Loupe on a 13" MacBook (1440x900 less the title bar): the photo,
/// the Info panel and the filmstrip fit, every info row shows, and the
/// Loupe keeps its own panels apart from Develop's (#106, #160).
#[test]
fn the_loupe_fits_a_13_inch_screen_and_keeps_its_own_panels() {
    use crate::control::widgets;

    let (mut ui, library, workspace, _) = loupe_library("fit");
    let app = ui.app.clone_strong();
    let layout_state = app.global::<LayoutState>();
    let shown = |ui: &Harness, id: &str| widgets::find(&ui.app, id).is_ok();
    let rect = |ui: &Harness, id: &str| widgets::find(&ui.app, id).expect(id).rect();

    ui.key('e');
    ui.render();
    assert_eq!(layout::View::of(&app), layout::View::Loupe);
    ui.snapshot("loupe-4-info-panel");
    let commands = Rc::clone(&ui.editor.commands);
    for theme in ["warm", "graphite"] {
        commands
            .execute("appearance.theme", &serde_json::json!({ "name": theme }))
            .expect("theme");
        ui.snapshot(&format!("loupe-5-{theme}"));
    }
    // The software renderer draws into a buffer of the harness size, so the
    // 13" layout is measured without drawing it.
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    let (panel_x, panel_y, panel_width, panel_height) = rect(&ui, "info");
    assert!(
        (panel_x + panel_width - 1440.0).abs() < 1.0,
        "at the right edge"
    );
    assert!(panel_y + panel_height <= 891.0 + 0.5);
    let panel_width_token = app.global::<Metrics>().get_panel_width();
    assert!(
        (panel_width - panel_width_token).abs() < 1.0,
        "{panel_width}"
    );
    let (viewport_x, _, viewport_width, viewport_height) = rect(&ui, "develop.viewport");
    assert!(viewport_x.abs() < 1.0);
    assert!(
        (viewport_x + viewport_width - panel_x).abs() < 1.0,
        "side by side"
    );
    assert!(
        viewport_height > 500.0,
        "the photo is large: {viewport_height}"
    );
    let (_, filmstrip_y, filmstrip_width, filmstrip_height) = rect(&ui, "filmstrip");
    assert!(filmstrip_y + filmstrip_height <= 891.0 + 0.5);
    assert!((filmstrip_width - viewport_width).abs() < 1.0);
    let rows = app.global::<InfoState>().get_rows().row_count();
    assert!(rows >= 5, "{rows} info rows");
    let (x, y, width, height) = rect(&ui, "info.rows");
    assert!(x >= panel_x && x + width <= panel_x + panel_width + 0.5);
    assert!(y + height <= panel_y + panel_height + 0.5, "the rows show");
    for id in ["mode.library", "mode.loupe", "mode.develop"] {
        let (x, _, width, _) = rect(&ui, id);
        assert!(x + width <= 1440.0, "{id}");
    }
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));

    // Tab hides the Info panel in the Loupe only; Develop keeps its panel.
    ui.press_key(Key::Tab);
    ui.render();
    assert!(!layout_state.get_side_panel());
    assert!(!shown(&ui, "info"));
    let (_, _, wide, _) = rect(&ui, "develop.viewport");
    assert!(
        (wide - WIDTH as f32).abs() < 1.0,
        "the photo takes the width"
    );
    ui.key('d');
    ui.render();
    assert!(layout_state.get_side_panel(), "Develop's own");
    assert!(shown(&ui, "slider.light.exposure"));
    ui.key('e');
    ui.render();
    assert!(!layout_state.get_side_panel(), "remembered for the Loupe");
    ui.press_key(Key::Tab);
    ui.render();
    assert!(shown(&ui, "info"));
    // Shift-I (View ▸ Show Info Panel; I in the grid, #317) toggles the
    // same panel, and the grid keeps its own Info panel's choice (hidden
    // by default).
    assert!(layout_state.get_info());
    assert!(commands.is_enabled("view.info"));
    ui.shortcut(&[Key::Shift], 'I');
    ui.render();
    assert!(!shown(&ui, "info"));
    assert!(!layout_state.get_side_panel() && !layout_state.get_info());
    ui.shortcut(&[Key::Shift], 'I');
    ui.render();
    assert!(shown(&ui, "info") && layout_state.get_side_panel());
    ui.key('g');
    ui.render();
    assert!(!layout_state.get_info(), "the grid's Info starts hidden");
    assert!(!shown(&ui, "info"));
    ui.key('i');
    ui.render();
    assert!(shown(&ui, "info"), "the grid's Info panel");
    ui.key('e');
    ui.render();
    assert!(shown(&ui, "info") && layout_state.get_side_panel());
    ui.key('g');
    ui.key('i');
    ui.key('e');
    ui.render();
    // Shift+Tab hides every panel, Shift+Tab brings them back.
    ui.shortcut(&[Key::Shift], Key::Tab.into());
    ui.render();
    assert!(!shown(&ui, "info") && !shown(&ui, "filmstrip"));
    assert!(!layout_state.get_header());
    ui.shortcut(&[Key::Shift], Key::Tab.into());
    ui.render();
    assert!(shown(&ui, "info") && shown(&ui, "filmstrip"));

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The catalog file's bytes and modification time.
fn file_state(path: &Path) -> (Vec<u8>, std::time::SystemTime) {
    let bytes = std::fs::read(path).expect("read");
    let modified = std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .expect("mtime");
    (bytes, modified)
}

/// Every file under `folder` (sorted) with its bytes and mtime.
fn tree_state(folder: &Path) -> Vec<(PathBuf, (Vec<u8>, std::time::SystemTime))> {
    let mut files = Vec::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory).expect("read_dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let state = file_state(&path);
                files.push((path, state));
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(!files.is_empty(), "{} is empty", folder.display());
    files
}

/// The Lightroom reference (#185) after the synthetic import: O in Develop
/// shows harbour's Lightroom preview beside our develop (extracted once,
/// oriented, in sRGB), forest says why it has none, harbour again comes
/// from our cache, and the Info panel reports each. Both panes fit a 13"
/// screen.
fn lightroom_reference_shows_beside_develop(
    ui: &mut Harness,
    library: &Rc<RefCell<LibraryController>>,
    harbour: &PhotoId,
) {
    use crate::control::widgets;
    use serde_json::json;

    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let report = || library.borrow().reference_report();
    let settle = |ui: &mut Harness| {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            library.borrow_mut().drain();
            ui.render();
            if report()["status"] != "loading" {
                return report();
            }
            assert!(Instant::now() < deadline, "the reference timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let info_value = |label: &str| {
        let info = library.borrow().info_report().expect("info");
        info["sections"]
            .as_array()
            .expect("sections")
            .iter()
            .find(|section| section["title"] == "Lightroom")
            .and_then(|section| {
                section["rows"]
                    .as_array()
                    .expect("rows")
                    .iter()
                    .find(|row| row["label"] == label)
                    .map(|row| row["value"].as_str().expect("value").to_owned())
            })
    };

    // In the grid: Info has a Lightroom section; nothing read yet.
    library
        .borrow_mut()
        .select_ids(std::slice::from_ref(harbour), harbour);
    library.borrow_mut().drain();
    assert_eq!(info_value("Catalog").as_deref(), Some("Synthetic.lrcat"));
    assert!(
        info_value("Path").is_some_and(|path| path.ends_with("2024/harbour.raf")),
        "{:?}",
        info_value("Path")
    );
    assert_eq!(
        info_value("Reference").as_deref(),
        Some("Available (O in Develop)")
    );

    // Off by default; only Develop has it.
    assert!(!commands.is_enabled("view.reference"));
    assert_eq!(report()["shown"], false);
    app.invoke_focus_current();
    ui.key('d');
    ui.app.set_controls_enabled(true);
    ui.app.set_loading(false);
    ui.app.global::<DevelopInput>().set_ready(true);
    ui.app.invoke_focus_current();
    assert!(commands.is_enabled("view.reference"));
    assert_eq!(report()["status"], "off");
    let full = widgets::find(&ui.app, "develop.viewport")
        .expect("viewport")
        .rect();
    assert!(widgets::find(&ui.app, "reference.pane").is_err());

    // O: extracted from Lightroom's preview, once.
    ui.key('o');
    let shown = settle(ui);
    assert_eq!(shown["status"], "shown", "{shown}");
    assert_eq!(shown["source"], "extracted", "{shown}");
    assert_eq!(shown["extracted"], 1);
    assert_eq!(
        (&shown["width"], &shown["height"]),
        (&json!(640), &json!(427))
    );
    assert_eq!(shown["color_profile"], "AdobeRGB", "{shown}");
    assert_eq!(shown["catalog"], "Synthetic.lrcat");
    assert_eq!(shown["chip"], "Lightroom · standard preview");
    assert!(app.global::<ReferenceState>().get_has_image());
    ui.render();
    let pane = widgets::find(&ui.app, "reference.pane")
        .expect("reference pane")
        .rect();
    let develop = widgets::find(&ui.app, "develop.viewport")
        .expect("viewport")
        .rect();
    assert_eq!(pane.0, full.0, "the reference is on the left");
    assert!(
        develop.0 > pane.0 + pane.2 - 0.5,
        "ours on the right: {develop:?}"
    );
    assert!((pane.2 - develop.2).abs() < 1.0, "{pane:?} {develop:?}");
    ui.snapshot("lightroom-reference");
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    for id in ["reference.pane", "develop.viewport"] {
        let (x, y, w, h) = widgets::find(&ui.app, id).expect(id).rect();
        assert!(
            x >= 0.0 && y >= 0.0 && x + w <= 1440.5 && y + h <= 891.5 && w > 300.0,
            "{id} at {x} {y} {w} {h} does not fit 1440x891"
        );
    }
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
    ui.render();

    // Forest: Lightroom never rendered it; the pane says so.
    commands
        .execute("nav.step", &json!({"delta": -1}))
        .expect("step");
    let none = settle(ui);
    assert_eq!(none["status"], "none", "{none}");
    assert_eq!(none["reason"], "not_rendered", "{none}");
    assert_eq!(
        none["message"],
        "No Lightroom reference: Lightroom never rendered a preview."
    );
    assert!(!app.global::<ReferenceState>().get_has_image());
    ui.snapshot("lightroom-reference-missing");
    assert_eq!(
        info_value("Reference").as_deref(),
        Some("None: Lightroom never rendered a preview")
    );

    // Harbour again: from our cache; Lightroom's files are not read.
    commands
        .execute("nav.step", &json!({"delta": 1}))
        .expect("step");
    let cached = settle(ui);
    assert_eq!(cached["source"], "cache", "{cached}");
    assert_eq!(
        (&cached["extracted"], &cached["from_cache"]),
        (&json!(1), &json!(1))
    );
    assert_eq!(cached["orientation"], shown["orientation"]);
    assert_eq!(
        info_value("Reference").as_deref(),
        Some("Cached, 640 × 427 (O in Develop)")
    );

    // Off again: one pane.
    commands
        .execute("view.reference", &json!({"shown": false}))
        .expect("off");
    ui.render();
    assert_eq!(report()["status"], "off");
    assert!(widgets::find(&ui.app, "reference.pane").is_err());
    let back = widgets::find(&ui.app, "develop.viewport")
        .expect("viewport")
        .rect();
    assert_eq!(back, full);
    browse::show_grid(&ui.app, library);
}

/// File > Import Lightroom Catalog… (#185) on the synthetic catalog: the
/// dry run reports before anything is written, a moved root folder is
/// pointed at its new place, the policy changes the counts, and the import
/// is one Library undo step that links each photo to its Lightroom image.
/// It brings Lightroom's keyword tree and collections (#228 step 4): the
/// dry run's COLLECTIONS AND KEYWORDS section, "Also import unused
/// keywords" and the details' disclosure; undo takes them out again. The
/// `.lrcat` and its lock file are never changed. The dialog fits the
/// harness window and a 13" screen.
#[test]
fn lightroom_import_reports_a_dry_run_and_imports_as_one_undo_step() {
    use crate::control::widgets;
    use lightroom_import::synthetic;
    use serde_json::{Value, json};
    use slint::Model;

    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace =
        std::env::temp_dir().join(format!("desktop-lightroom-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let fixture = synthetic::create(&workspace.join("lightroom")).expect("fixture");
    // Real originals behind the synthetic paths, so the grid shows them.
    for (raw, original) in [
        ("fujifilm-x-pro2-iso500-compressed.raf", "2024/harbour.raf"),
        ("fujifilm-gfx-50r-iso100-compressed.raf", "2024/beach.raf"),
        ("pentax-k10d-iso100.pef", "2024/forest.pef"),
    ] {
        std::fs::copy(fixtures.join(raw), fixture.root.join(original)).expect("original");
    }
    let lock = fixture.catalog.with_extension("lrcat.lock");
    std::fs::write(&lock, b"").expect("lock");
    let untouched = (file_state(&fixture.catalog), file_state(&lock));
    let previews = lightroom_import::previews_beside(&fixture.catalog);
    let previews_untouched = tree_state(&previews);

    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    let installed = install_library(&ui.app, &library, &ui.editor);
    let lightroom = Rc::clone(&installed.lightroom);
    let app = ui.app.clone_strong();
    let state = app.global::<LightroomState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let wait = |ui: &mut Harness| {
        let applied = lightroom.borrow_mut().wait();
        lightroom::finish(&lightroom, &library, applied);
        ui.render();
    };

    library
        .borrow_mut()
        .open_folder(&fixture.root.join("2024"))
        .expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let harbour = library
        .borrow()
        .photos()
        .iter()
        .find(|photo| photo.file_name == "harbour.raf")
        .map(|photo| photo.id.clone())
        .expect("harbour");
    let culling_of = |id: &PhotoId| library.borrow().culling_of(id).expect("culling");
    // One value of ours: harbour's rating, which the default policy keeps.
    library
        .borrow_mut()
        .select_ids(std::slice::from_ref(&harbour), &harbour);
    app.invoke_focus_current();
    ui.key('1');
    assert_eq!(culling_of(&harbour).rating, 1);

    // The dry run: nothing is written while it shows.
    assert!(state.get_available());
    run(
        "lightroom.open",
        json!({"path": fixture.catalog.display().to_string()}),
    )
    .expect("open the catalog");
    assert!(state.get_dialog_open());
    wait(&mut ui);
    assert!(state.get_has_report(), "{}", state.get_problem());
    assert_eq!(state.get_catalog_name(), "Synthetic.lrcat");
    assert_eq!(state.get_import_label(), "Import 3 Photos");
    assert_eq!(state.get_problem(), "");
    let count = |label: &str| {
        state
            .get_counts()
            .iter()
            .find(|count| count.label == label)
            .map(|count| count.value.to_string())
            .unwrap_or_else(|| panic!("no {label}"))
    };
    assert_eq!(count("In the catalog"), "7");
    assert_eq!(count("Found on disk"), "3");
    assert_eq!(count("Missing"), "2");
    assert_eq!(count("Virtual copies"), "1");
    assert_eq!(count("Other formats"), "1");
    // Lightroom has a preview of harbour and beach, not of forest.
    assert_eq!(count("Lightroom previews"), "2");
    let notes = || -> Vec<String> {
        state
            .get_notes()
            .iter()
            .map(|note| note.to_string())
            .collect()
    };
    assert!(
        notes()
            .iter()
            .any(|note| note.contains("no preview of 1 photo") && note.contains("forest.PEF")),
        "{:#?}",
        notes()
    );
    let rating = state
        .get_fields()
        .iter()
        .find(|field| field.label == "Rating")
        .expect("rating");
    assert_eq!(
        (
            rating.in_lightroom.as_str(),
            rating.conflicts.as_str(),
            rating.changes.as_str()
        ),
        ("2", "1", "1"),
        "harbour's rating is ours and stays"
    );
    let labels: Vec<(String, String)> = state
        .get_labels()
        .iter()
        .map(|label| (label.label.to_string(), label.value.to_string()))
        .collect();
    assert!(labels.contains(&("Good to Use".to_owned(), "Green".to_owned())));
    assert!(labels.contains(&("Client A".to_owned(), "not imported".to_owned())));
    assert_eq!(culling_of(&harbour).color_label, ColorLabel::None);

    // COLLECTIONS AND KEYWORDS (#228 step 4).
    let tree = |label: &str| {
        state
            .get_tree()
            .iter()
            .find(|count| count.label == label)
            .map(|count| (count.value.to_string(), count.detail.to_string()))
            .unwrap_or_else(|| panic!("no {label}: {:?}", state.get_tree()))
    };
    assert_eq!(tree("Keywords").0, "6");
    assert_eq!(tree("Unused keywords").0, "2");
    assert_eq!(tree("Collections").0, "4");
    assert_eq!(
        tree("Smart collections"),
        (
            "2".to_owned(),
            "1 imported, 1 skipped; listed in the details".to_owned()
        )
    );
    assert_eq!(state.get_unused_label(), "Also import unused keywords (2)");
    run("lightroom.unused", json!({"include": true})).expect("unused");
    assert!(state.get_include_unused());
    assert_eq!(tree("Keywords").0, "8");
    run("lightroom.unused", json!({"include": false})).expect("unused");
    assert_eq!(tree("Keywords").0, "6");
    let details: Vec<String> = state
        .get_details()
        .iter()
        .map(|detail| detail.to_string())
        .collect();
    assert!(
        details.iter().any(|detail| detail
            .contains("Trips \u{203a} Located: hasGPSData == true (GPS data is not kept here)")),
        "{details:#?}"
    );
    assert!(
        details.iter().any(|detail| detail.contains("A|B  →  A-B")),
        "{details:#?}"
    );

    let roots: Vec<LightroomRoot> = state.get_roots().iter().collect();
    assert_eq!(roots.len(), 2);
    let moved = roots
        .iter()
        .find(|root| root.recorded == fixture.moved_root.as_str())
        .expect("the moved root")
        .index;
    assert!(
        !roots
            .iter()
            .find(|root| root.index == moved)
            .expect("root")
            .found
    );

    // Every control is labelled; the report scrolls inside the window.
    ui.snapshot("lightroom-dry-run");
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");
    for id in [
        "lightroom.dialog".to_owned(),
        "lightroom.report".to_owned(),
        "lightroom.policy".to_owned(),
        "lightroom.close".to_owned(),
        "lightroom.import".to_owned(),
        "lightroom.unused".to_owned(),
        format!("lightroom.root.{moved}.choose"),
    ] {
        assert!(widgets::find(&ui.app, &id).is_ok(), "{id} is missing");
    }
    let inside = |ui: &Harness, width: f32, height: f32| {
        for id in [
            "lightroom.dialog",
            "lightroom.import",
            "lightroom.policy",
            "lightroom.unused",
        ] {
            let (x, y, w, h) = widgets::find(&ui.app, id).expect(id).rect();
            assert!(
                x >= 0.0 && y >= 0.0 && x + w <= width + 0.5 && y + h <= height + 0.5,
                "{id} at {x} {y} {w} {h} is outside {width}x{height}"
            );
        }
    };
    inside(&ui, WIDTH as f32, HEIGHT as f32);
    // On a 13" MacBook (1440x900 less the title bar).
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    inside(&ui, 1440.0, 891.0);
    // The details, open: the report scrolls, the buttons stay.
    state.set_details_open(true);
    inside(&ui, 1440.0, 891.0);
    // Tall enough to show the whole report (laid out, not rendered).
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 2400.0));
    for id in ["lightroom.details", "lightroom.details.list"] {
        assert!(widgets::find(&ui.app, id).is_ok(), "{id} is missing");
    }
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
    ui.render();
    // Scrolled down to the section, for the snapshot.
    let over = widgets::find(&ui.app, "lightroom.report")
        .expect("report")
        .point(0.5, 0.5);
    for _ in 0..20 {
        for (delay, event) in widgets::scroll(over, 0.0, -60.0) {
            ui.wait(delay.as_millis() as u64);
            ui.dispatch(event);
        }
        ui.wait(1_000);
        ui.render();
    }
    assert!(widgets::find(&ui.app, "lightroom.details.list").is_ok());
    ui.snapshot("lightroom-tree-details");
    state.set_details_open(false);
    for _ in 0..20 {
        for (delay, event) in widgets::scroll(over, 0.0, 60.0) {
            ui.wait(delay.as_millis() as u64);
            ui.dispatch(event);
        }
    }
    ui.wait(1_000);
    ui.render();

    // The moved root, pointed at its new folder: one more photo matches.
    run(
        "lightroom.remap",
        json!({"index": moved, "path": fixture.moved.display().to_string()}),
    )
    .expect("remap");
    assert!(state.get_busy());
    wait(&mut ui);
    assert_eq!(state.get_import_label(), "Import 4 Photos");
    assert_eq!(count("Missing"), "1");
    // old.raf's preview is listed, but its file is gone.
    assert_eq!(count("Lightroom previews"), "2");
    assert!(
        notes()
            .iter()
            .any(|note| note.contains("of 2 photos") && note.contains("old.raf")),
        "{:#?}",
        notes()
    );
    let remapped = state
        .get_roots()
        .iter()
        .find(|root| root.index == moved)
        .expect("root");
    assert_eq!(
        remapped.folder,
        fixture.moved.display().to_string().as_str()
    );
    assert!(remapped.found);
    assert!(widgets::find(&ui.app, &format!("lightroom.root.{moved}.reset")).is_ok());
    ui.snapshot("lightroom-remapped");

    // Policies change the counts, not the catalog.
    run("lightroom.policy", json!({"policy": "take-lightroom"})).expect("policy");
    assert_eq!(state.get_policy(), 1);
    let changes = |label: &str| {
        state
            .get_fields()
            .iter()
            .find(|field| field.label == label)
            .map(|field| field.changes.to_string())
            .expect("field")
    };
    assert_eq!(changes("Rating"), "3");
    run("lightroom.policy", json!({"policy": "fill-empty"})).expect("policy");
    assert_eq!(changes("Rating"), "2");
    assert!(run("lightroom.policy", json!({"policy": "newest"})).is_err());
    assert_eq!(culling_of(&harbour).color_label, ColorLabel::None);

    // Import: one undo step, the dialog closes, the grid shows it.
    run("lightroom.import", Value::Null).expect("import");
    assert!(state.get_importing());
    assert_eq!(
        run("lightroom.cancel", Value::Null),
        Err(commands::CommandError::Disabled("lightroom.cancel".into())),
        "an import cannot be closed half-way"
    );
    wait(&mut ui);
    assert!(!state.get_dialog_open());
    assert!(
        app.global::<LibraryState>()
            .get_status_label()
            .starts_with("Imported from Synthetic.lrcat: 4 photos changed"),
        "{}",
        app.global::<LibraryState>().get_status_label()
    );
    let imported = culling_of(&harbour);
    assert_eq!(
        (imported.flag, imported.rating, imported.color_label),
        (Flag::Picked, 1, ColorLabel::Red),
        "our rating stays; the flag and label fill in"
    );
    let photo = |id: &PhotoId| {
        library
            .borrow()
            .photos()
            .into_iter()
            .find(|photo| &photo.id == id)
            .cloned()
            .expect("photo")
    };
    let descriptive = photo(&harbour)
        .effective_descriptive()
        .cloned()
        .unwrap_or_default();
    assert_eq!(descriptive.title.as_deref(), Some("Harbour lights"));
    assert_eq!(descriptive.keywords, ["Copenhagen", "Holiday"]);
    let separate = || catalog_sqlite::Library::open(&catalog).expect("catalog");
    let collection_names = || -> Vec<String> {
        let mut names: Vec<String> = separate()
            .collections()
            .expect("collections")
            .into_iter()
            .map(|collection| collection.name)
            .collect();
        names.sort();
        names
    };
    assert!(
        collection_names().contains(&"Quick Collection (Lightroom)".to_owned()),
        "{:?}",
        collection_names()
    );
    assert!(collection_names().contains(&"Trips".to_owned()));
    assert!(
        separate()
            .keyword_tree()
            .expect("keywords")
            .find_path(&["Places", "Denmark", "Copenhagen"])
            .is_some()
    );

    let undone = library.borrow_mut().undo().expect("undo").expect("a step");
    assert_eq!(undone.label, "Import from Lightroom (4 Photos)");
    let restored = culling_of(&harbour);
    assert_eq!(
        (restored.flag, restored.rating, restored.color_label),
        (Flag::Unflagged, 1, ColorLabel::None)
    );
    assert_eq!(
        photo(&harbour)
            .effective_descriptive()
            .and_then(|d| d.title.clone()),
        None
    );
    assert!(!collection_names().contains(&"Trips".to_owned()));
    assert!(separate().keyword_tree().expect("keywords").is_empty());
    library.borrow_mut().redo().expect("redo").expect("a step");
    assert_eq!(culling_of(&harbour).color_label, ColorLabel::Red);
    assert!(collection_names().contains(&"Trips".to_owned()));

    lightroom_reference_shows_beside_develop(&mut ui, &library, &harbour);
    assert_eq!(
        tree_state(&previews),
        previews_untouched,
        "Lightroom's previews are never changed"
    );

    // The phase-2 hook: the photo knows its Lightroom image.
    let links = catalog_sqlite::Library::open(&catalog)
        .expect("catalog")
        .lightroom_links(&harbour)
        .expect("links");
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].image.image_id, 1);
    assert_eq!(
        links[0].image.image_uuid,
        "00000000-0000-4000-8000-000000000001"
    );
    let collections: Vec<String> = links[0]
        .image
        .collections
        .iter()
        .map(|collection| collection.path.join(" › "))
        .collect();
    assert_eq!(collections, ["Trips › Copenhagen", "Quick Collection"]);

    assert_eq!(
        (file_state(&fixture.catalog), file_state(&lock)),
        untouched,
        "the Lightroom catalog and its lock file are never changed"
    );
    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Library > Apply Lightroom Collections and Keywords… (#228 step 4) on
/// photos imported before: links in the first form and flat keywords. The
/// dry run reads the links and the `.lrcat` (read only) and writes nothing;
/// Apply nests the flat keywords under their Lightroom paths and adds the
/// photos to Lightroom's collections as one Library undo step; a second
/// run finds nothing to do. The dialog fits a 13" screen.
#[test]
fn lightroom_backfill_dry_runs_applies_and_undoes_as_one_step() {
    use crate::control::widgets;
    use catalog_sqlite::KeywordTarget;
    use lightroom_import::synthetic;
    use serde_json::{Value, json};
    use slint::Model;

    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace =
        std::env::temp_dir().join(format!("desktop-backfill-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let fixture = synthetic::create(&workspace.join("lightroom")).expect("fixture");
    for (raw, original) in [
        ("fujifilm-x-pro2-iso500-compressed.raf", "2024/harbour.raf"),
        ("fujifilm-gfx-50r-iso100-compressed.raf", "2024/beach.raf"),
        ("pentax-k10d-iso100.pef", "2024/forest.pef"),
    ] {
        std::fs::copy(fixtures.join(raw), fixture.root.join(original)).expect("original");
    }
    let untouched = file_state(&fixture.catalog);

    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    let installed = install_library(&ui.app, &library, &ui.editor);
    let lightroom = Rc::clone(&installed.lightroom);
    let app = ui.app.clone_strong();
    let state = app.global::<LightroomState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let wait = |ui: &mut Harness| {
        let finished = lightroom.borrow_mut().wait();
        lightroom::finish(&lightroom, &library, finished);
        ui.render();
    };
    library
        .borrow_mut()
        .open_folder(&fixture.root.join("2024"))
        .expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let id_of = |name: &str| {
        library
            .borrow()
            .photos()
            .iter()
            .find(|photo| photo.file_name == name)
            .map(|photo| photo.id.clone())
            .expect(name)
    };
    let (harbour, beach) = (id_of("harbour.raf"), id_of("beach.raf"));

    // What an import before #228 step 4 left: flat keywords, and links
    // holding the paths as strings.
    let separate = || catalog_sqlite::Library::open(&catalog).expect("catalog");
    let flat: Vec<KeywordTarget> = ["Places", "Denmark", "Copenhagen", "Holiday"]
        .iter()
        .map(|name| KeywordTarget::Path(vec![(*name).to_owned()]))
        .collect();
    separate()
        .assign_keywords(std::slice::from_ref(&harbour), &flat, &[])
        .expect("flat keywords");
    let raw = rusqlite::Connection::open(&catalog).expect("raw");
    let lrcat = fixture.catalog.display().to_string();
    raw.execute(
        "INSERT INTO lightroom_imports (id, catalog_path, policy, summary_json, imported_unix_ms)
         VALUES (1, ?1, 'fill-empty', '{}', 1)",
        [&lrcat],
    )
    .expect("import");
    for (photo, image, keywords, collections) in [
        (
            &harbour,
            1,
            r#"["Places|Denmark|Copenhagen","Holiday"]"#,
            r#"["Quick Collection","Trips/Copenhagen"]"#,
        ),
        (&beach, 2, r#"["Holiday"]"#, r#"["Trips/Archive/S/H"]"#),
    ] {
        raw.execute(
            "INSERT INTO lightroom_links (photo_id, catalog_path, import_id, image_id,
                 image_uuid, lightroom_path, keyword_paths_json, collections_json)
             VALUES (?1, ?2, 1, ?3, 'uuid', 'path', ?4, ?5)",
            rusqlite::params![photo.as_str(), lrcat, image, keywords, collections],
        )
        .expect("link");
    }
    drop(raw);

    // The dry run.
    run("lightroom.backfill", json!({})).expect("dry run");
    assert!(state.get_dialog_open() && state.get_backfill());
    wait(&mut ui);
    assert!(state.get_has_report(), "{}", state.get_problem());
    assert_eq!(state.get_problem(), "");
    assert_eq!(state.get_catalog_name(), "Synthetic.lrcat");
    assert_eq!(state.get_import_label(), "Apply to 2 Photos");
    let row = |rows: slint::ModelRc<LightroomCount>, label: &str| {
        rows.iter()
            .find(|count| count.label == label)
            .map(|count| count.value.to_string())
            .unwrap_or_else(|| panic!("no {label}"))
    };
    assert_eq!(row(state.get_counts(), "Linked photos"), "2");
    assert_eq!(row(state.get_counts(), "Will change"), "2");
    assert_eq!(row(state.get_counts(), "Not added back"), "1");
    assert_eq!(row(state.get_tree(), "New keywords"), "2");
    assert_eq!(row(state.get_tree(), "New collections"), "3");
    assert_eq!(row(state.get_tree(), "Added to collections"), "3");
    assert_eq!(row(state.get_tree(), "Flat keywords tidied"), "2");
    let notes: Vec<String> = state
        .get_notes()
        .iter()
        .map(|note| note.to_string())
        .collect();
    assert!(
        notes
            .iter()
            .any(|note| note.starts_with("Synthetic.lrcat was read")),
        "{notes:#?}"
    );
    assert!(
        separate()
            .keyword_tree()
            .expect("keywords")
            .find_path(&["Denmark"])
            .is_some(),
        "the dry run writes nothing"
    );
    ui.snapshot("lightroom-backfill");
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");
    assert!(widgets::find(&ui.app, "lightroom.policy").is_err());
    assert_eq!(
        run("lightroom.policy", json!({"policy": "take-lightroom"})),
        Err(commands::CommandError::Disabled("lightroom.policy".into()))
    );
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    for id in ["lightroom.dialog", "lightroom.import", "lightroom.close"] {
        let (x, y, w, h) = widgets::find(&ui.app, id).expect(id).rect();
        assert!(
            x >= 0.0 && y >= 0.0 && x + w <= 1440.5 && y + h <= 891.5,
            "{id} at {x} {y} {w} {h} does not fit 1440x891"
        );
    }
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
    ui.render();

    // Apply: one undo step.
    run("lightroom.backfill", json!({"apply": true})).expect("apply");
    wait(&mut ui);
    assert!(!state.get_dialog_open());
    let status = app.global::<LibraryState>().get_status_label().to_string();
    assert!(
        status.starts_with("Applied Lightroom collections and keywords: 2 photos changed"),
        "{status}"
    );
    let keywords = separate().keyword_tree().expect("keywords");
    assert!(
        keywords
            .find_path(&["Places", "Denmark", "Copenhagen"])
            .is_some()
    );
    assert!(keywords.find_path(&["Denmark"]).is_none());
    let collections: Vec<String> = separate()
        .collections()
        .expect("collections")
        .into_iter()
        .map(|collection| collection.name)
        .collect();
    assert!(collections.contains(&"Quick Collection (Lightroom)".to_owned()));
    assert!(collections.contains(&"S/H".to_owned()));

    let undone = library.borrow_mut().undo().expect("undo").expect("a step");
    assert_eq!(
        undone.label,
        "Apply Lightroom Collections and Keywords (2 Photos)"
    );
    assert!(
        separate()
            .keyword_tree()
            .expect("keywords")
            .find_path(&["Denmark"])
            .is_some()
    );
    library.borrow_mut().redo().expect("redo").expect("a step");
    assert!(
        separate()
            .keyword_tree()
            .expect("keywords")
            .find_path(&["Denmark"])
            .is_none()
    );

    // Again: nothing to do.
    run("lightroom.backfill", json!({})).expect("again");
    wait(&mut ui);
    assert!(state.get_problem().starts_with("Nothing to apply"));
    assert!(run("lightroom.backfill", json!({"apply": true})).is_err());
    run("lightroom.cancel", Value::Null).expect("close");
    assert!(!state.get_dialog_open());

    assert_eq!(
        file_state(&fixture.catalog),
        untouched,
        "the Lightroom catalog is never changed"
    );
    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Collections (#228): the Library sidebar in the grid (Tab), B and
/// Shift-B in the grid, the Loupe, Develop, Compare and Survey with ● on
/// the photos in the target collection, New Collection… (Cmd-N) making the
/// target, a collection as the source with Delete taking photos out of it
/// (never off the disk), Add to Collection…, the Info panel's Collections
/// row, undo, and the 13" fit with the sidebar and Info shown.
#[test]
fn collections_sidebar_target_keys_removal_picker_and_undo() {
    use crate::control::widgets;
    use serde_json::{Value, json};
    use slint::Model;

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-collections-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let files: Vec<PathBuf> = std::fs::read_dir(&fixtures)
        .expect("fixtures")
        .map(|entry| entry.expect("entry").path())
        .collect();

    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    let sidebar = app.global::<CollectionState>();
    let compare = app.global::<CompareState>();
    let cull = app.global::<CullState>();
    let commands = Rc::clone(&ui.editor.commands);
    let ids = grid_ids(&library);
    let report = || library.borrow().inspect_collections();
    let row = |key: &str| -> Value {
        report()["sidebar"]["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .find(|row| row["key"] == key)
            .cloned()
            .unwrap_or(Value::Null)
    };
    let count = |key: &str| row(key)["count"].as_str().unwrap_or_default().to_owned();
    let named = |name: &str| -> Value {
        fn find(list: &Value, name: &str) -> Option<Value> {
            list.as_array()?.iter().find_map(|collection| {
                (collection["name"] == name)
                    .then(|| collection.clone())
                    .or_else(|| find(&collection["children"], name))
            })
        }
        find(&report()["collections"], name).unwrap_or(Value::Null)
    };
    let in_target = |index: usize| library.borrow().in_target(&ids[index]);
    let open = |ui: &Harness| ui.editor.edits.borrow().photo_id().cloned();
    let develop = |ui: &Harness| {
        // Never rendered on a GPU, so nothing opens: enable the controls.
        ui.app.set_controls_enabled(true);
        ui.app.set_loading(false);
        ui.app.invoke_focus_current();
    };
    let grid = |ui: &mut Harness| {
        commands.execute("view.grid", &json!({})).expect("grid");
        ui.render();
        assert!(state.get_active());
    };

    // The sidebar shows in the grid with CATALOG and COLLECTIONS; the
    // opened folder is the source, the Quick Collection the target.
    assert!(state.get_sidebar_shown());
    for id in [
        "sidebar",
        "sidebar.section.catalog",
        "sidebar.all",
        "sidebar.quick",
        "sidebar.section.collections",
    ] {
        widgets::find(&app, id).unwrap_or_else(|error| panic!("{error}"));
    }
    let problems = widgets::unlabelled(&app);
    assert!(problems.is_empty(), "{problems:#?}");
    assert_eq!(report()["source"]["kind"], "folder");
    assert_eq!(report()["target_collection"]["name"], "Quick Collection");
    assert_eq!(sidebar.get_target_name(), "Quick Collection");
    assert_eq!(row("quick")["target"], true);
    assert_eq!(count("all"), "3");
    ui.snapshot("collections-1-sidebar");

    // B puts the selected photo in the Quick Collection and shows ●; B
    // again takes it out. Shift-B puts it in and moves on.
    ui.press_key(Key::Home);
    ui.key('b');
    assert!(in_target(0));
    assert!(tile_at(&app, 0).in_target);
    assert_eq!(count("quick"), "1");
    ui.key('b');
    assert!(!in_target(0));
    assert!(!tile_at(&app, 0).in_target);
    ui.shortcut(&[Key::Shift], 'B');
    assert!(in_target(0));
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]), "moved on");
    assert!(!in_target(1));
    // One undo step each.
    ui.shortcut(&[Key::Control], 'z');
    assert!(!in_target(0));
    ui.shortcut(&[Key::Control, Key::Shift], 'z');
    assert!(in_target(0));

    // Tab hides the sidebar and brings it back, in the grid only.
    ui.press_key(Key::Tab);
    assert!(!state.get_sidebar_shown());
    ui.press_key(Key::Tab);
    assert!(state.get_sidebar_shown());
    // Its splitter widens it to the right, and the width is kept.
    assert_eq!(pane_size(&ui, "side"), 280.0);
    drag_widget(&mut ui, "splitter.sidebar", (60.0, 0.0), |ui| {
        assert_eq!(pane_size(ui, "side"), 340.0, "live");
    });
    assert_eq!(pane_size(&ui, "side"), 340.0);
    assert_eq!(ui.app.get_library_sidebar_width(), 340.0);
    let (_, _, width, _) = widgets::find(&app, "sidebar").expect("sidebar").rect();
    assert_eq!(width, 340.0);

    // New Collection… (Cmd-N) with the selection, as the target.
    ui.press_key(Key::Home);
    ui.shortcut(&[Key::Shift], Key::RightArrow.into());
    assert_eq!(library.borrow().selection_ids().len(), 2);
    ui.shortcut(&[Key::Control], 'n');
    ui.render();
    assert_eq!(sidebar.get_dialog(), "collection");
    assert_eq!(report()["collection_dialog"], "collection");
    assert_eq!(sidebar.get_selection_count(), 2);
    widgets::find(&app, "collection.dialog.name").expect("name field");
    ui.snapshot("collections-2-new");
    sidebar.set_dialog_name("Book".into());
    sidebar.set_add_selection(true);
    sidebar.set_set_target(true);
    sidebar.invoke_dialog_confirm();
    ui.render();
    assert_eq!(sidebar.get_dialog(), "");
    assert_eq!(report()["target_collection"]["name"], "Book");
    assert_eq!(sidebar.get_target_name(), "Book");
    let book = report()["target_collection"]["id"].as_i64().expect("id");
    let book_key = format!("collection.{book}");
    assert_eq!(row(&book_key)["target"], true);
    assert_eq!(count(&book_key), "2");
    assert!(in_target(0) && in_target(1) && !in_target(2));

    // B in the Loupe: the photo shown, with ● on its chip and a toast;
    // Shift-B moves on.
    ui.press_key(Key::End);
    ui.key('e');
    ui.render();
    assert_eq!(layout::View::of(&app), layout::View::Loupe);
    assert_eq!(open(&ui), Some(ids[2].clone()));
    assert!(!cull.get_develop().in_target);
    ui.key('b');
    assert!(in_target(2));
    assert!(cull.get_develop().in_target);
    ui.key('b');
    assert!(!in_target(2));
    ui.press_key(Key::LeftArrow);
    assert_eq!(open(&ui), Some(ids[1].clone()));
    assert!(in_target(1));
    ui.shortcut(&[Key::Shift], 'B');
    assert!(!in_target(1));
    assert_eq!(open(&ui), Some(ids[2].clone()), "Shift-B moves on");
    ui.shortcut(&[Key::Control], 'z');
    assert!(in_target(1), "one undo step");

    // B in Develop.
    grid(&mut ui);
    ui.press_key(Key::End);
    ui.key('d');
    develop(&ui);
    assert_eq!(layout::View::of(&app), layout::View::Develop);
    assert_eq!(open(&ui), Some(ids[2].clone()));
    let was = in_target(2);
    ui.key('b');
    assert_ne!(in_target(2), was);
    ui.key('b');
    assert_eq!(in_target(2), was);

    // B in Compare: the select (the left side).
    grid(&mut ui);
    ui.press_key(Key::Home);
    ui.shortcut(&[Key::Shift], Key::RightArrow.into());
    ui.key('c');
    ui.render();
    assert!(compare.get_active());
    let select = open(&ui).expect("select");
    let index = ids.iter().position(|id| *id == select).expect("shown");
    let was = in_target(index);
    ui.key('b');
    assert_ne!(in_target(index), was);
    ui.key('b');
    assert_eq!(in_target(index), was);

    // B in Survey: the active photo, ● on its tile.
    grid(&mut ui);
    ui.press_key(Key::Home);
    ui.shortcut(&[Key::Shift], Key::End.into());
    ui.key('n');
    ui.render();
    assert!(library.borrow().surveying());
    let active = library.borrow().survey_active().expect("active");
    let index = ids.iter().position(|id| *id == active).expect("shown");
    let was = in_target(index);
    ui.key('b');
    assert_ne!(in_target(index), was);
    assert_eq!(survey_tile(&library, index)["in_target"], !was);
    ui.key('b');
    assert_eq!(in_target(index), was);
    grid(&mut ui);
    assert!(!library.borrow().surveying());

    // A click on the collection makes it the source: its two photos.
    assert!(in_target(0) && in_target(1) && !in_target(2));
    click_id(&mut ui, &format!("sidebar.{book_key}"));
    wait_for_grid(&mut ui, &library, 2);
    assert_eq!(report()["source"]["kind"], "collection");
    assert_eq!(report()["source"]["name"], "Book");
    assert_eq!(report()["source"]["photos"], 2);
    assert_eq!(row(&book_key)["current"], true);
    assert_eq!(grid_ids(&library), ids[..2]);
    ui.snapshot("collections-3-source");

    // Delete takes the selected photo out of it: one undo step, the file
    // stays.
    ui.press_key(Key::Home);
    assert!(commands.is_enabled("library.collection.remove"));
    ui.press_key(Key::Delete);
    library.borrow_mut().drain();
    ui.render();
    assert_eq!(grid_ids(&library), ids[1..2]);
    assert_eq!(count(&book_key), "1");
    assert!(files.iter().all(|file| file.exists()), "never off the disk");
    ui.shortcut(&[Key::Control], 'z');
    library.borrow_mut().drain();
    ui.render();
    assert_eq!(grid_ids(&library), ids[..2]);
    ui.press_key(Key::End);
    ui.press_key(Key::Backspace);
    library.borrow_mut().drain();
    assert_eq!(grid_ids(&library), ids[..1]);
    ui.shortcut(&[Key::Control], 'z');
    library.borrow_mut().drain();
    assert_eq!(grid_ids(&library), ids[..2]);

    // In All Photos Delete is Remove Photo… (#316): it asks, and Esc
    // keeps the photo.
    click_id(&mut ui, "sidebar.all");
    wait_for_grid(&mut ui, &library, 3);
    assert_eq!(report()["source"]["kind"], "all");
    assert!(!commands.is_enabled("library.collection.remove"));
    ui.press_key(Key::Home);
    ui.press_key(Key::Delete);
    ui.render();
    let removal = library.borrow().inspect_removal();
    assert_eq!(removal["open"], true, "{removal}");
    assert_eq!(removal["dialog"]["title"], "Remove 1 Photo");
    ui.press_key(Key::Escape);
    ui.render();
    assert_eq!(library.borrow().inspect_removal()["open"], false);
    assert_eq!(grid_ids(&library).len(), 3);
    assert_eq!(count(&book_key), "2");

    // The folder opened keeps its row under FOLDERS after another source
    // is chosen (#227), and a click shows it again.
    let raw = report()["sidebar"]["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["kind"] == "folder" && row["name"] == "raw")
        .map(|row| row["key"].as_str().expect("key").to_owned())
        .expect("the opened folder's row");
    assert_eq!(count(&raw), "3");
    assert!(row("folder").is_null(), "CATALOG no longer lists it");
    click_id(&mut ui, &format!("sidebar.{raw}"));
    wait_for_grid(&mut ui, &library, 3);
    assert_eq!(report()["source"]["kind"], "folder");
    assert_eq!(row(&raw)["current"], true);
    click_id(&mut ui, "sidebar.all");
    wait_for_grid(&mut ui, &library, 3);
    assert_eq!(report()["source"]["kind"], "all");

    // Add to Collection…: type to filter, choose. Then the Info panel's
    // Collections row lists it, and × takes the photo out.
    commands
        .execute(
            "library.collection.new",
            &json!({ "name": "Trips", "kind": "set" }),
        )
        .expect("set");
    let trips = named("Trips")["id"].as_i64().expect("Trips");
    commands
        .execute(
            "library.collection.new",
            &json!({ "name": "Rome", "parent": trips }),
        )
        .expect("collection in a set");
    assert_eq!(report()["target_collection"]["name"], "Book", "kept");
    ui.press_key(Key::End);
    commands
        .execute("library.collection.pick", &json!({}))
        .expect("picker");
    ui.render();
    assert_eq!(sidebar.get_dialog(), "pick");
    // Typed into the focused filter field.
    for character in "rom".chars() {
        ui.key(character);
    }
    ui.render();
    let picked = sidebar.get_picker_rows();
    assert_eq!(picked.row_count(), 1);
    assert_eq!(picked.row_data(0).expect("row").path, "Trips");
    ui.snapshot("collections-4-picker");
    sidebar.invoke_picker_choose(0);
    assert_eq!(sidebar.get_dialog(), "");
    assert_eq!(named("Rome")["photos"], 1, "{}", report()["collections"]);
    ui.key('i');
    ui.render();
    let chips: Vec<String> = sidebar
        .get_info_collections()
        .iter()
        .map(|chip| chip.name.to_string())
        .collect();
    assert_eq!(chips, ["Rome"]);
    widgets::find(&app, "info.collections").expect("Info's Collections row");
    let rome_id = sidebar.get_info_collections().row_data(0).expect("chip").id;
    sidebar.invoke_remove_from(rome_id);
    assert_eq!(sidebar.get_info_collections().row_count(), 0);
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(sidebar.get_info_collections().row_count(), 1);

    // A set as the source shows its collections' photos.
    commands
        .execute(
            "library.source",
            &json!({ "kind": "collection", "id": trips }),
        )
        .expect("set source");
    wait_for_grid(&mut ui, &library, 1);
    assert_eq!(report()["source"]["kind"], "set");
    assert!(!commands.is_enabled("library.collection.remove"));

    // On a 13" MacBook the sidebar's rows and the Info panel's
    // Collections row show, beside a grid.
    commands
        .execute(
            "library.sidebar",
            &json!({ "section": format!("collection.{trips}"), "expanded": true }),
        )
        .expect("open Trips");
    // (The software renderer's buffer stays the harness's size, so this
    // reads the layout without drawing it.)
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    let rect = |id: &str| {
        widgets::find(&app, id)
            .unwrap_or_else(|error| panic!("{error}"))
            .rect()
    };
    for id in [
        "sidebar.all".to_owned(),
        "sidebar.quick".to_owned(),
        format!("sidebar.{book_key}"),
        format!("sidebar.collection.{trips}"),
        "info.collections".to_owned(),
    ] {
        let (x, y, width, height) = rect(&id);
        assert!(
            x >= 0.0 && y >= 0.0 && x + width <= 1440.0 && y + height <= 891.0,
            "{id} at {:?}",
            (x, y, width, height)
        );
    }
    let (sidebar_x, _, sidebar_width, _) = rect("sidebar");
    let (info_x, ..) = rect("info.collections");
    assert!(
        info_x - (sidebar_x + sidebar_width) >= 600.0,
        "room for the grid"
    );
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Smart collections (#228 step 5): one made by command shows in
/// COLLECTIONS with its gear and a count kept current off the UI thread
/// as photos are rated; as the source, the grid follows its rules. New
/// Smart Collection… opens the editor with a live count, Edit Rules…
/// changes them as one undo step, it takes no photos, and the editor fits
/// 13".
#[test]
fn smart_collections_counts_editor_and_undo() {
    use crate::control::widgets;
    use serde_json::{Value, json};

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-smart-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let smart = app.global::<SmartState>();
    let commands = Rc::clone(&ui.editor.commands);
    let ids = grid_ids(&library);
    let report = || library.borrow().inspect_collections();
    let row = |key: &str| -> Value {
        report()["sidebar"]["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .find(|row| row["key"] == key)
            .cloned()
            .unwrap_or(Value::Null)
    };
    let count = |key: &str| row(key)["count"].as_str().unwrap_or_default().to_owned();
    let run = |name: &str, params: Value| commands.execute(name, &params);
    // Until the counter has answered and `check` holds.
    let settle = |ui: &mut Harness, what: &str, check: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            library.borrow_mut().drain();
            ui.render();
            if library.borrow().smart_counts_settled() && check() {
                return;
            }
            assert!(Instant::now() < deadline, "{what} timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let rated = |stars: i64| json!({ "match": "all", "rules": [{ "field": "rating", "op": "gte", "value": stars }] });

    // One rated photo; a smart collection of the rated ones counts it.
    ui.press_key(Key::Home);
    run("cull.rate", json!({ "stars": 3 })).expect("rate");
    run(
        "library.collection.new",
        json!({ "name": "Rated", "kind": "smart", "rules": rated(2) }),
    )
    .expect("smart");
    let id = report()["collections"]
        .as_array()
        .expect("collections")
        .iter()
        .find(|collection| collection["name"] == "Rated")
        .and_then(|collection| collection["id"].as_i64())
        .expect("Rated");
    let key = format!("collection.{id}");
    assert_eq!(row(&key)["kind"], "smart");
    assert_eq!(row(&key)["target"], false, "never the target");
    settle(&mut ui, "the first count", &|| count(&key) == "1");
    widgets::find(&app, &format!("sidebar.smart.{key}")).expect("its gear");
    assert_eq!(
        app.global::<CullState>().get_undo_label(),
        "Undo New smart collection Rated"
    );
    ui.snapshot("smart-1-sidebar");

    // Rating another photo counts it too, off the UI thread.
    ui.press_key(Key::RightArrow);
    run("cull.rate", json!({ "stars": 2 })).expect("rate");
    settle(&mut ui, "the recount", &|| count(&key) == "2");

    // As the source, the grid shows what the rules match, and follows
    // them: a photo rated down leaves it.
    run("library.source", json!({ "kind": "collection", "id": id })).expect("source");
    wait_for_grid(&mut ui, &library, 2);
    assert_eq!(report()["source"]["kind"], "smart");
    assert_eq!(grid_ids(&library), vec![ids[0].clone(), ids[1].clone()]);
    ui.press_key(Key::Home);
    run("cull.rate", json!({ "stars": 1 })).expect("rate down");
    settle(&mut ui, "the grid", &|| {
        count(&key) == "1" && grid_ids(&library) == vec![ids[1].clone()]
    });
    // It takes no photos.
    let error = run("library.collection.add", json!({ "collection": id }))
        .expect_err("a smart collection takes no photos")
        .to_string();
    assert!(error.contains("smart"), "{error}");

    // Edit Rules… by command: one undo step. A folder may be given by its
    // path.
    let error = run(
        "library.collection.rules",
        json!({ "collection": id, "rules": { "match": "all", "rules": [
            { "field": "folder", "op": "in", "value": "/no/such/folder" },
        ] } }),
    )
    .expect_err("not a catalogued folder")
    .to_string();
    assert!(error.contains("no/such/folder"), "{error}");
    let here = fixtures.to_str().expect("UTF-8");
    run(
        "library.collection.rules",
        json!({ "collection": id, "rules": { "match": "all", "rules": [
            { "field": "folder", "op": "in", "value": here },
            { "field": "rating", "op": "gte", "value": 1 },
        ] } }),
    )
    .expect("rules");
    settle(&mut ui, "the new rules", &|| count(&key) == "2");
    let stored = catalog_sqlite::Library::open(&catalog)
        .expect("catalog")
        .smart_rules(catalog_sqlite::CollectionId::from_catalog(id))
        .expect("rules")
        .to_value();
    assert!(
        stored["rules"][0]["value"]["volume"].is_i64(),
        "stored as volume and path: {stored}"
    );
    assert_eq!(
        app.global::<CullState>().get_undo_label(),
        "Undo Edit rules of Rated"
    );
    library.borrow_mut().undo().expect("undo").expect("a step");
    settle(&mut ui, "undone", &|| count(&key) == "1");
    library.borrow_mut().redo().expect("redo").expect("a step");
    settle(&mut ui, "redone", &|| count(&key) == "2");

    // New Smart Collection…: the editor counts as the rules change.
    run("library.collection.new", json!({ "kind": "smart" })).expect("editor");
    ui.render();
    assert!(smart.get_open());
    assert!(library.borrow().smart_editor_open());
    for id in [
        "smart.dialog",
        "smart.dialog.name",
        "smart.dialog.match",
        "smart.rule.0.field",
        "smart.rule.0.op",
        "smart.rule.0.value",
        "smart.dialog.add_rule",
        "smart.dialog.count",
        "smart.dialog.confirm",
    ] {
        widgets::find(&app, id).unwrap_or_else(|error| panic!("{error}"));
    }
    let problems = widgets::unlabelled(&app);
    assert!(problems.is_empty(), "{problems:#?}");
    let editor = || report()["smart_editor"].clone();
    assert_eq!(editor()["rows"][0]["field"], "rating");
    assert_eq!(editor()["rows"][0]["op"], "gte");
    settle(&mut ui, "the editor's count", &|| {
        smart.get_count() == "2 photos match"
    });
    smart.invoke_set_value(0, "2".into());
    settle(&mut ui, "the live count", &|| {
        smart.get_count() == "1 photo match"
    });
    // A second rule, a group of any, and a flag: still counted.
    smart.invoke_add_rule(0);
    assert_eq!(editor()["rows"].as_array().expect("rows").len(), 2);
    smart.invoke_set_field(1, "flag".into());
    assert_eq!(editor()["rows"][1]["op"], "is");
    assert_eq!(editor()["rows"][1]["value"], "picked");
    settle(&mut ui, "no picks", &|| {
        smart.get_count() == "0 photos match"
    });
    smart.invoke_set_op(1, "is_not".into());
    settle(&mut ui, "unpicked", &|| {
        smart.get_count() == "1 photo match"
    });
    smart.invoke_add_group();
    assert_eq!(editor()["rows"][2]["kind"], "group");
    assert_eq!(editor()["rows"][2]["match"], "any");
    smart.invoke_remove_row(2);
    assert_eq!(editor()["rows"].as_array().expect("rows").len(), 2);
    // A value that does not read says so, and saving waits for it.
    smart.invoke_set_field(0, "iso".into());
    smart.invoke_set_value(0, "lots".into());
    ui.render();
    assert!(!editor()["error"].as_str().unwrap_or_default().is_empty());
    smart.set_name("Unpicked".into());
    smart.invoke_confirm();
    assert!(smart.get_open(), "kept open with the error");
    smart.invoke_set_value(0, "100".into());
    settle(&mut ui, "ISO", &|| smart.get_count().ends_with("match"));
    ui.snapshot("smart-2-editor");

    // The 13" fit.
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    for id in [
        "smart.dialog",
        "smart.dialog.count",
        "smart.dialog.cancel",
        "smart.dialog.confirm",
    ] {
        let (x, y, w, h) = widgets::find(&app, id).expect(id).rect();
        assert!(
            x >= 0.0 && y >= 0.0 && x + w <= 1440.5 && y + h <= 891.5,
            "{id} at {x} {y} {w} {h} does not fit 1440x891"
        );
    }
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
    ui.render();

    smart.invoke_confirm();
    ui.render();
    assert!(!smart.get_open());
    assert!(!library.borrow().smart_editor_open());
    let unpicked = report()["collections"]
        .as_array()
        .expect("collections")
        .iter()
        .find(|collection| collection["name"] == "Unpicked")
        .and_then(|collection| collection["id"].as_i64())
        .expect("Unpicked");
    let rules = catalog_sqlite::Library::open(&catalog)
        .expect("catalog")
        .smart_rules(catalog_sqlite::CollectionId::from_catalog(unpicked))
        .expect("rules")
        .to_value();
    assert_eq!(rules["rules"][0]["field"], "iso");
    assert_eq!(rules["rules"][1]["field"], "flag");
    assert_eq!(rules["rules"][1]["op"], "is_not");

    // Edit Rules… opens with its rules; Cancel leaves them.
    run("library.collection.rules", json!({ "collection": id })).expect("edit");
    ui.render();
    assert_eq!(editor()["editing"], id);
    assert_eq!(editor()["rows"][0]["field"], "folder");
    let shown = editor()["rows"][0]["value"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(shown.ends_with("fixtures/raw"), "{shown}");
    assert_eq!(editor()["rows"][1]["value"], "1");
    smart.invoke_cancel();
    ui.render();
    assert!(!smart.get_open());

    // Deleting it says its photos stay.
    run(
        "library.collection.delete",
        json!({ "collection": id, "confirm": true }),
    )
    .expect("delete");
    ui.render();
    assert!(
        app.global::<CollectionState>()
            .get_dialog_note()
            .contains("photos they match stay"),
        "{}",
        app.global::<CollectionState>().get_dialog_note()
    );

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The keyword tree (#228 step 2): Add Keywords… (Cmd-K) with `>` paths
/// and pasted `|` paths, the KEYWORDS section's counts and checkboxes, a
/// keyword as the source (its subtree), the Info field, rename, move,
/// merge, delete and purge as undo steps, Danish-aware names, the
/// sidebar's filter and the 13" fit.
#[test]
fn keyword_tree_sidebar_dialogs_and_undo() {
    use crate::control::widgets;
    use serde_json::{Value, json};

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-keywords-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let sidebar = app.global::<CollectionState>();
    let keywords = app.global::<KeywordState>();
    let commands = Rc::clone(&ui.editor.commands);
    let ids = grid_ids(&library);
    let rows = || -> Vec<Value> {
        library.borrow().inspect_collections()["sidebar"]["rows"]
            .as_array()
            .expect("rows")
            .clone()
    };
    let row = |key: &str| -> Value {
        rows()
            .into_iter()
            .find(|row| row["key"] == key)
            .unwrap_or(Value::Null)
    };
    let index_of = |key: &str| -> i32 {
        let index = rows()
            .iter()
            .position(|row| row["key"] == key)
            .unwrap_or_else(|| panic!("no row {key}"));
        i32::try_from(index).expect("index")
    };
    let count = |key: &str| row(key)["count"].as_str().unwrap_or_default().to_owned();
    let id = |path: &str| -> i64 {
        library
            .borrow()
            .keyword_named(path)
            .unwrap_or_else(|error| panic!("{error}"))
            .value()
    };
    let key = |path: &str| format!("keyword.{}", id(path));
    let paths_of =
        |index: usize| -> Vec<String> { library.borrow().info_keyword_paths(&ids[index]) };
    let source = || library.borrow().inspect_collections()["source"].clone();
    let steps = |ui: &Harness| ui.app.global::<CullState>().get_undo_label().to_string();
    let shown_keywords = || -> Vec<String> {
        rows()
            .iter()
            .filter(|row| row["kind"] == "keyword")
            .map(|row| row["name"].as_str().unwrap_or_default().to_owned())
            .collect()
    };

    // KEYWORDS is there, empty, with nothing to check.
    widgets::find(&app, "sidebar.section.keywords").expect("KEYWORDS");
    assert_eq!(row("section.keywords")["expanded"], true);
    assert!(shown_keywords().is_empty());

    // Cmd-K on the first photo: a typed `>` path makes every level, and
    // the levels open so it shows.
    ui.press_key(Key::Home);
    ui.shortcut(&[Key::Control], 'k');
    ui.render();
    assert_eq!(keywords.get_dialog(), "add");
    assert_eq!(keywords.get_dialog_note(), "To this photo");
    widgets::find(&app, "keyword.add.field").expect("the field");
    type_text(&ui, "Places > Denmark > Copenhagen");
    ui.render();
    ui.snapshot("keywords-1-add");
    ui.press_key(Key::Return);
    ui.render();
    assert_eq!(keywords.get_dialog(), "");
    assert_eq!(paths_of(0), ["Places › Denmark › Copenhagen"]);
    assert_eq!(shown_keywords(), ["Places", "Denmark", "Copenhagen"]);
    assert_eq!(row(&key("Copenhagen"))["depth"], 3);
    // The second photo: completion by name offers the existing level.
    ui.press_key(Key::RightArrow);
    ui.shortcut(&[Key::Control], 'k');
    ui.render();
    type_text(&ui, "Den");
    ui.render();
    assert_eq!(
        keywords.get_suggestions().iter().collect::<Vec<_>>(),
        ["Denmark"]
    );
    ui.press_key(Key::Tab);
    ui.render();
    assert_eq!(keywords.get_add_text(), "Denmark, ");
    keywords.set_add_text("Places > Denmark > Aarhus".into());
    keywords.invoke_dialog_confirm();
    assert_eq!(paths_of(1), ["Places › Denmark › Aarhus"]);
    // A pasted Lightroom-style `|` path, from the control channel.
    ui.press_key(Key::End);
    commands
        .execute(
            "library.keyword.assign",
            &json!({ "keywords": "People|Thomas, to print" }),
        )
        .expect("assign");
    assert_eq!(paths_of(2), ["People › Thomas", "to print"]);
    assert_eq!(steps(&ui), "Undo Add Keywords");

    // Counts include the levels below, each photo once.
    assert_eq!(count(&key("Places")), "2");
    assert_eq!(count(&key("Denmark")), "2");
    assert_eq!(count(&key("Copenhagen")), "1");
    assert_eq!(count(&key("People")), "1");

    // A click on Denmark shows the photos with it or a keyword below it.
    let denmark = key("Denmark");
    click_id(&mut ui, &format!("sidebar.{denmark}"));
    wait_for_grid(&mut ui, &library, 2);
    assert_eq!(source()["kind"], "keyword");
    assert_eq!(source()["name"], "Denmark");
    assert_eq!(row(&denmark)["current"], true);
    assert_eq!(grid_ids(&library), ids[..2]);
    ui.snapshot("keywords-2-denmark");
    // And from the control channel.
    commands
        .execute(
            "library.source",
            &json!({ "kind": "keyword", "id": id("Copenhagen") }),
        )
        .expect("keyword source");
    wait_for_grid(&mut ui, &library, 1);
    commands
        .execute("library.source", &json!({ "kind": "all" }))
        .expect("all");
    wait_for_grid(&mut ui, &library, 3);
    // The filter bar's keyword chip matches the subtree too.
    commands
        .execute(
            "library.filter",
            &json!({ "keyword": "Places", "on": true }),
        )
        .expect("keyword filter");
    assert_eq!(library.borrow().shown_count(), 2);
    commands
        .execute("library.filter", &json!({ "clear": true }))
        .expect("clear");
    assert_eq!(library.borrow().shown_count(), 3);

    // The checkboxes show the selection's: all, some or none (a keyword
    // below counts).
    ui.press_key(Key::Home);
    ui.render();
    assert_eq!(row(&key("Copenhagen"))["check"], "all");
    assert_eq!(row(&denmark)["check"], "all");
    assert_eq!(row(&key("Aarhus"))["check"], "none");
    widgets::find(&app, &format!("sidebar.check.{denmark}")).expect("checkbox");
    ui.shortcut(&[Key::Shift], Key::RightArrow.into());
    ui.render();
    assert_eq!(row(&key("Copenhagen"))["check"], "some");
    assert_eq!(row(&denmark)["check"], "all");
    // Ticking Aarhus gives it to both; one undo step.
    let aarhus = key("Aarhus");
    click_id(&mut ui, &format!("sidebar.check.{aarhus}"));
    ui.render();
    assert_eq!(row(&aarhus)["check"], "all");
    assert_eq!(count(&aarhus), "2");
    // Only the photo without it changed.
    assert_eq!(steps(&ui), "Undo Assign Aarhus");
    // Unticking Denmark takes it and the keywords below off both.
    keywords.invoke_check(index_of(&denmark));
    assert_eq!(row(&denmark)["check"], "none");
    assert!(paths_of(0).is_empty() && paths_of(1).is_empty());
    assert_eq!(count(&denmark), "0");
    assert_eq!(row(&denmark)["dimmed"], true);
    ui.shortcut(&[Key::Control], 'z');
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(paths_of(0), ["Places › Denmark › Copenhagen"]);
    assert_eq!(paths_of(1), ["Places › Denmark › Aarhus"]);

    // The Info field: names, a `>` path, and a name in two places asks
    // for its path.
    ui.press_key(Key::Home);
    commands
        .execute(
            "info.set",
            &json!({ "field": "keywords", "value": "Copenhagen, People > Georgia" }),
        )
        .expect("info.set");
    assert_eq!(
        paths_of(0),
        ["Places › Denmark › Copenhagen", "People › Georgia"]
    );
    commands
        .execute(
            "library.keyword.new",
            &json!({ "path": "Places > Georgia" }),
        )
        .expect("Places > Georgia");
    // A name listed on the photo is that keyword.
    commands
        .execute(
            "info.set",
            &json!({ "field": "keywords", "value": "Copenhagen, Georgia" }),
        )
        .expect("the listed Georgia");
    assert_eq!(
        paths_of(0),
        ["Places › Denmark › Copenhagen", "People › Georgia"]
    );
    ui.press_key(Key::RightArrow);
    let error = commands
        .execute(
            "info.set",
            &json!({ "field": "keywords", "value": "Aarhus, Georgia" }),
        )
        .expect_err("Georgia is in two places");
    assert!(error.to_string().contains("type its path"), "{error}");
    assert_eq!(paths_of(1), ["Places › Denmark › Aarhus"]);
    ui.press_key(Key::Home);
    let report = library.borrow().info_report().expect("info");
    assert_eq!(
        report["keywords"],
        json!(["Places › Denmark › Copenhagen", "People › Georgia"])
    );

    // Names are unique among siblings ignoring case, æøå included.
    commands
        .execute("library.keyword.new", &json!({ "path": "Places > Ærø" }))
        .expect("Ærø");
    let taken = commands
        .execute("library.keyword.new", &json!({ "path": "Places > ærø" }))
        .expect_err("the same name");
    assert!(taken.to_string().contains("already"), "{taken}");

    // Rename… from the context menu: one undo step, and the photos follow.
    let copenhagen = key("Copenhagen");
    sidebar.invoke_row_action(index_of(&copenhagen), "rename-keyword".into());
    ui.render();
    assert_eq!(keywords.get_dialog(), "rename");
    assert_eq!(keywords.get_name(), "Copenhagen");
    ui.snapshot("keywords-3-rename");
    keywords.set_name("København".into());
    keywords.invoke_dialog_confirm();
    assert_eq!(keywords.get_dialog(), "");
    assert_eq!(paths_of(0)[0], "Places › Denmark › København");
    assert_eq!(steps(&ui), "Undo Rename Copenhagen to København");
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(paths_of(0)[0], "Places › Denmark › Copenhagen");

    // Move to…: the list leaves out the keyword and those below it; Top
    // Level first.
    sidebar.invoke_row_action(index_of(&denmark), "move-keyword".into());
    ui.render();
    assert_eq!(keywords.get_dialog(), "move");
    let picks = library.borrow().inspect_keywords()["dialog"]["picks"].clone();
    assert_eq!(picks[0], "Top Level");
    assert!(
        !picks
            .as_array()
            .expect("picks")
            .iter()
            .any(|pick| pick == "Copenhagen")
    );
    keywords.invoke_pick_filter("peop".into());
    ui.render();
    assert_eq!(
        library.borrow().inspect_keywords()["dialog"]["picks"],
        json!(["People"])
    );
    keywords.invoke_pick_choose(0);
    assert_eq!(keywords.get_dialog(), "");
    assert_eq!(paths_of(0)[0], "People › Denmark › Copenhagen");
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(paths_of(0)[0], "Places › Denmark › Copenhagen");

    // Edit Keyword…: synonyms and the export flags, kept; 🔒 when it is
    // left out of exports.
    commands
        .execute(
            "library.keyword.edit",
            &json!({ "keyword": id("to print"), "export": false, "synonyms": "print, ud" }),
        )
        .expect("edit");
    assert_eq!(row(&key("to print"))["locked"], true);
    commands
        .execute(
            "library.keyword.edit",
            &json!({ "keyword": id("to print") }),
        )
        .expect("dialog");
    ui.render();
    assert_eq!(keywords.get_dialog(), "edit");
    assert_eq!(keywords.get_synonyms(), "print, ud");
    assert!(!keywords.get_export() && keywords.get_export_parents());
    widgets::find(&app, "keyword.dialog.export").expect("Include on export");
    ui.snapshot("keywords-4-edit");
    ui.press_key(Key::Escape);
    ui.render();
    assert_eq!(keywords.get_dialog(), "");

    // Merge Into…: Kbh's photos go to Copenhagen, and its name becomes a
    // synonym.
    ui.press_key(Key::End);
    commands
        .execute(
            "library.keyword.assign",
            &json!({ "keywords": "Places > Denmark > Kbh" }),
        )
        .expect("Kbh");
    commands
        .execute(
            "library.keyword.merge",
            &json!({ "keyword": id("Kbh"), "into": id("Copenhagen") }),
        )
        .expect("merge");
    assert!(paths_of(2).contains(&"Places › Denmark › Copenhagen".to_owned()));
    assert!(library.borrow().keyword_named("Kbh").is_err());
    assert_eq!(count(&copenhagen), "2");
    let tree = library.borrow().inspect_keywords()["tree"].clone();
    let found = tree.to_string();
    assert!(found.contains("\"Kbh\""), "a synonym: {found}");
    // The search field finds it by the synonym.
    commands
        .execute("library.filter", &json!({ "text": "kbh" }))
        .expect("search");
    assert!(
        app.global::<LibraryState>()
            .get_keyword_suggestions()
            .iter()
            .any(|label| label == "Copenhagen")
    );
    commands
        .execute("library.filter", &json!({ "clear": true }))
        .expect("clear");
    ui.shortcut(&[Key::Control], 'z');
    assert!(library.borrow().keyword_named("Kbh").is_ok());

    // Delete… asks with the counts; with Denmark shown, All Photos shows
    // after. Undo puts it all back.
    click_id(&mut ui, &format!("sidebar.{denmark}"));
    wait_for_grid(&mut ui, &library, 3);
    sidebar.invoke_row_action(index_of(&denmark), "delete-keyword".into());
    ui.render();
    assert_eq!(keywords.get_dialog(), "delete");
    assert!(
        keywords.get_dialog_note().contains("3 keywords below it"),
        "{}",
        keywords.get_dialog_note()
    );
    keywords.invoke_dialog_confirm();
    library.borrow_mut().drain();
    assert!(library.borrow().keyword_named("Denmark").is_err());
    assert_eq!(source()["kind"], "all");
    assert!(paths_of(0).iter().all(|path| !path.contains("Denmark")));
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(paths_of(1), ["Places › Denmark › Aarhus"]);

    // Purge Unused Keywords: the keywords no photo has.
    commands
        .execute("library.keyword.new", &json!({ "path": "Unused" }))
        .expect("unused");
    assert_eq!(row(&key("Unused"))["dimmed"], true);
    commands
        .execute("library.keyword.purge", &json!({}))
        .expect("purge");
    assert!(library.borrow().keyword_named("Unused").is_err());
    assert!(library.borrow().keyword_named("Places > Georgia").is_err());
    assert!(library.borrow().keyword_named("Places").is_ok());
    ui.shortcut(&[Key::Control], 'z');
    assert!(library.borrow().keyword_named("Unused").is_ok());

    // The sidebar's filter: matches and the levels above them.
    sidebar.invoke_row_action(index_of("section.keywords"), "filter-keywords".into());
    ui.render();
    widgets::find(&app, "sidebar.keywords.filter").expect("filter field");
    type_text(&ui, "aar");
    ui.render();
    assert_eq!(shown_keywords(), ["Places", "Denmark", "Aarhus"]);
    ui.snapshot("keywords-5-filter");
    commands
        .execute("library.keyword.filter", &json!({ "shown": false }))
        .expect("hide");
    assert!(shown_keywords().len() > 3);

    // On a 13" MacBook the keyword rows fit beside the grid.
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    // (Laid out, not drawn: the software buffer keeps the harness's size.)
    for id in [
        "sidebar.section.keywords".to_owned(),
        format!("sidebar.{denmark}"),
        format!("sidebar.check.{denmark}"),
    ] {
        let (x, y, width, height) = widgets::find(&app, &id)
            .unwrap_or_else(|error| panic!("{error}"))
            .rect();
        assert!(
            x >= 0.0 && y >= 0.0 && x + width <= 1440.0 && y + height <= 891.0,
            "{id} at {:?}",
            (x, y, width, height)
        );
    }
    let problems = widgets::unlabelled(&app);
    assert!(problems.is_empty(), "{problems:#?}");
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Before/after screenshots for the UI rollout (#264): the Library,
/// Develop, the crop panel, the Export and Copy Settings dialogs and the
/// Photo menu, in Graphite and Warm, at 13" (1440x891) and
/// 27" (2560x1440), both at 2x as on a Retina screen. Drawn by the software
/// renderer, so Develop's viewport is empty (no GPU). Run with
/// `PHOTO_WORKFLOW_UI_SNAPSHOT=/path/prefix cargo test --release -p
/// photo-workflow-desktop -- --ignored ui_rollout_screenshots`.
#[test]
#[ignore = "writes screenshots for a pull request"]
fn ui_rollout_screenshots() {
    use i_slint_core::window::WindowInner;
    use serde_json::{Value, json};

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-rollout-shots-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    let installed = install_library(&ui.app, &library, &ui.editor);
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| {
        commands
            .execute(id, &params)
            .unwrap_or_else(|error| panic!("{id}: {error:?}"));
    };
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let resize = |ui: &mut Harness, (width, height): (u32, u32)| {
        ui.dispatch(WindowEvent::ScaleFactorChanged { scale_factor: 2.0 });
        let size = (width * 2, height * 2);
        ui.window.set_size(PhysicalSize::new(size.0, size.1));
        ui.size = size;
        ui.pixels = vec![PremultipliedRgbaColor::default(); (size.0 * size.1) as usize];
        ui.render();
    };
    let larger = commands.contains("appearance.larger_text");
    for theme in ["graphite", "warm"] {
        run("appearance.theme", json!({ "name": theme }));
        for (screen, size) in [("13", (1440, 891)), ("27", (2560, 1440))] {
            resize(&mut ui, size);
            let shot = |ui: &mut Harness, what: &str| {
                ui.render();
                ui.snapshot(&format!("{theme}-{screen}-{what}"));
            };
            let _ = commands.execute("view.grid", &Value::Null);
            ui.press_key(Key::Home);
            shot(&mut ui, "1-library");
            run("view.develop", Value::Null);
            // A stand-in photo, so the crop tool opens (no GPU here).
            ui.editor.develop.set_test_photo(develop::TestPhoto {
                stored: IMAGE,
                orientation: develop_pyramid::Orientation::NORMAL,
                default_crop: None,
                lens: None,
                dynamic_range: None,
                chromatic: false,
            });
            ui.editor.sync_ui(&ui.app);
            app.set_controls_enabled(true);
            shot(&mut ui, "2-develop");
            run("crop.toggle", Value::Null);
            shot(&mut ui, "3-crop");
            run("crop.cancel", Value::Null);
            run("export.open", Value::Null);
            shot(&mut ui, "4-export");
            app.global::<ExportState>().invoke_close_dialog();
            run("settings.copy", Value::Null);
            shot(&mut ui, "5-copy-settings");
            app.global::<SettingsSync>().invoke_cancel();
            menu_item(&mut ui, "Photo", "Copy Settings…");
            shot(&mut ui, "6-settings");
            WindowInner::from_pub(ui.app.window()).close_all_popups();
            if larger {
                run("appearance.larger_text", json!({ "enabled": true }));
                shot(&mut ui, "7-develop-larger");
                run("crop.toggle", Value::Null);
                shot(&mut ui, "8-crop-larger");
                run("crop.cancel", Value::Null);
                run("appearance.larger_text", json!({ "enabled": false }));
            }
        }
    }
    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
