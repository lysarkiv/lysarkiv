//! Shared headless window, fixtures and input helpers.

use super::*;

pub(super) fn test_library(
    ui: &Harness,
    paths: library::LibraryPaths,
) -> Rc<RefCell<LibraryController>> {
    test_library_with_mounts(ui, Some(paths), super::fake_mounts::fake_mounts())
}

pub(super) fn test_library_with_mounts(
    ui: &Harness,
    paths: Option<library::LibraryPaths>,
    mounts: Arc<dyn library_index::MountSource>,
) -> Rc<RefCell<LibraryController>> {
    Rc::new(RefCell::new(LibraryController::new(&ui.app, paths, mounts)))
}

pub(super) const WIDTH: u32 = 1120;

pub(super) const HEIGHT: u32 = 760;

/// The widget `id` in Settings (#423), scrolled into view if it is below
/// or above the part of Settings that shows.
pub(super) fn settings_widget(id: &str) -> crate::control::widgets::Widget {
    use crate::control::widgets;
    // As the event loop would before a click: Settings takes focus on the
    // turn after it opens.
    slint::platform::update_timers_and_animations();
    crate::preferences::with_settings(|app| {
        let window = app.window();
        let size = window.size().to_logical(window.scale_factor());
        // Below the top bar, over the sections.
        let (top, over) = (
            60.0,
            LogicalPosition::new(size.width / 2.0, size.height / 2.0),
        );
        let scroll = |dy: f32| {
            for (_, event) in widgets::scroll(over, 0.0, dy) {
                window.dispatch_event(event);
            }
        };
        // Clipped widgets aren't listed: sweep down, then up, until it is.
        let mut found = None;
        for step in 0..40 {
            window.take_snapshot().expect("render Settings");
            if let Ok(widget) = widgets::find(app, id) {
                found = Some(widget);
                break;
            }
            scroll(if step < 20 {
                -size.height / 2.0
            } else {
                size.height / 2.0
            });
        }
        let mut widget = found.unwrap_or_else(|| panic!("no widget `{id}` in Settings"));
        let mut last = None;
        for _ in 0..20 {
            let (_, y, _, height) = widget.rect();
            // In view, or as far as Settings scrolls.
            if (y >= top && y + height <= size.height) || last == Some(y) {
                return widget;
            }
            last = Some(y);
            scroll(size.height / 2.0 - (y + height / 2.0));
            window.take_snapshot().expect("render Settings");
            widget = widgets::find(app, id).expect("setting");
        }
        panic!("{id} never scrolled into view");
    })
    .expect("Settings is open")
}

// DevelopMetrics.slider-track-height, in pixels.
pub(super) const TRACK_HEIGHT: u32 = 2;

// The GFX 50R fixture's developed size.
pub(super) const IMAGE: (u32, u32) = (8256, 6192);

// The middle of a filmstrip thumbnail, from the bottom of the window.
pub(super) const FILMSTRIP_TILE_FROM_BOTTOM: f32 = 33.0;

/// A software window plus a manual clock, so click timing (and therefore
/// double-click detection) is deterministic.
struct HeadlessPlatform {
    window: Rc<MinimalSoftwareWindow>,
    clock: Rc<Cell<Duration>>,
    created: Cell<bool>,
    /// The clipboard's text (#385): a check never touches the user's.
    clipboard: RefCell<Option<String>>,
}

impl Platform for HeadlessPlatform {
    fn set_clipboard_text(&self, text: &str, clipboard: slint::platform::Clipboard) {
        if clipboard == slint::platform::Clipboard::DefaultClipboard {
            *self.clipboard.borrow_mut() = Some(text.to_owned());
        }
    }

    fn clipboard_text(&self, clipboard: slint::platform::Clipboard) -> Option<String> {
        (clipboard == slint::platform::Clipboard::DefaultClipboard)
            .then(|| self.clipboard.borrow().clone())
            .flatten()
    }

    fn new_event_loop_proxy(&self) -> Option<Box<dyn slint::platform::EventLoopProxy>> {
        super::event_queue::proxy()
    }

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

pub(super) struct Harness {
    pub(super) window: Rc<MinimalSoftwareWindow>,
    clock: Rc<Cell<Duration>>,
    pub(super) app: AppWindow,
    pub(super) editor: Rc<Editor>,
    pub(super) pixels: Vec<PremultipliedRgbaColor>,
    /// The window in physical pixels: `WIDTH` by `HEIGHT` until
    /// [`Self::set_scale`].
    pub(super) size: (u32, u32),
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
    pub(super) fn new(catalog: &Path, source: &Path) -> Self {
        let mut harness = Self::start(catalog);
        harness.open(source);
        harness
    }

    /// Opens `source` in the develop panel.
    pub(super) fn open(&mut self, source: &Path) {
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
    pub(super) fn start(catalog: &Path) -> Self {
        crate::assert_test_mode();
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
            clipboard: RefCell::new(None),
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

    pub(super) fn render(&mut self) {
        super::event_queue::drain();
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
    pub(super) fn set_scale(&mut self, scale: f32) {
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
    pub(super) fn resize(&mut self, width: u32, height: u32) {
        self.app
            .window()
            .set_size(slint::LogicalSize::new(width as f32, height as f32));
        self.size = (width, height);
        self.pixels = vec![PremultipliedRgbaColor::default(); (width * height) as usize];
        self.render();
    }

    /// The colour at physical pixel `x`, `y`.
    pub(super) fn pixel(&self, x: u32, y: u32) -> (u8, u8, u8) {
        let pixel = self.pixels[(y * self.size.0 + x) as usize];
        (pixel.red, pixel.green, pixel.blue)
    }

    /// A point on the Exposure slider's track, left of its default mark:
    /// the run of `Palette.slider-track` inside the slider's widget
    /// rectangle, so the pixels and the accessibility tree agree.
    pub(super) fn slider_row(&self) -> (f32, f32) {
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

    pub(super) fn wait(&self, milliseconds: u64) {
        self.clock
            .set(self.clock.get() + Duration::from_millis(milliseconds));
    }

    pub(super) fn dispatch(&self, event: WindowEvent) {
        self.app.window().dispatch_event(event);
    }

    pub(super) fn press(&self, x: f32, y: f32) {
        self.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x, y),
        });
        self.dispatch(WindowEvent::PointerPressed {
            position: LogicalPosition::new(x, y),
            button: PointerEventButton::Left,
        });
    }

    pub(super) fn release(&self, x: f32, y: f32) {
        self.dispatch(WindowEvent::PointerReleased {
            position: LogicalPosition::new(x, y),
            button: PointerEventButton::Left,
        });
    }

    pub(super) fn click(&self, x: f32, y: f32) {
        self.press(x, y);
        self.wait(40);
        self.release(x, y);
        // Keep successive clicks apart so none of them is a double-click.
        self.wait(1_000);
    }

    pub(super) fn press_key(&self, key: Key) {
        self.dispatch(WindowEvent::KeyPressed { text: key.into() });
        self.dispatch(WindowEvent::KeyReleased { text: key.into() });
    }

    pub(super) fn key(&self, letter: char) {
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
    pub(super) fn active_zoom_button(&self) -> Option<(u32, u32, u32, u32)> {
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

    pub(super) fn shortcut(&self, keys: &[Key], letter: char) {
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

    pub(super) fn exposure(&self) -> f32 {
        self.editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .light
            .exposure_ev
    }

    pub(super) fn live_exposure(&self) -> f32 {
        self.editor
            .edits
            .borrow()
            .document()
            .live()
            .adjustments
            .light
            .exposure_ev
    }

    pub(super) fn steps(&self) -> (usize, usize) {
        let edits = self.editor.edits.borrow();
        let history = edits.document().history();
        (history.cursor(), history.len())
    }

    pub(super) fn snapshot(&mut self, stage: &str) {
        // Let widget state animations settle on the manual clock.
        self.wait(500);
        self.render();
        let Some(prefix) = &self.snapshot_prefix else {
            return;
        };
        let path = PathBuf::from(format!("{}-{stage}.bmp", prefix.display()));
        write_bmp(&path, &self.pixels, self.size).expect("snapshot");
    }

    /// Renders the window without the Develop photo's GPU texture, which
    /// the software renderer cannot draw: queued work and timers run
    /// first, as they may show a new frame.
    pub(super) fn render_without_photo(&mut self) {
        super::event_queue::drain();
        slint::platform::update_timers_and_animations();
        self.app.set_viewport_texture(slint::Image::default());
        self.render();
    }

    /// Like [`Self::snapshot`], with the Develop photo, which the software
    /// renderer cannot draw, pasted in at `origin` (physical pixels):
    /// `frame` is its width, height and RGBA8 rows.
    pub(super) fn snapshot_with_photo(
        &mut self,
        stage: &str,
        origin: (u32, u32),
        (width, height, rgba8): &(u32, u32, Vec<u8>),
    ) {
        self.wait(500);
        self.render_without_photo();
        let Some(prefix) = &self.snapshot_prefix else {
            return;
        };
        for y in 0..*height {
            for x in 0..*width {
                let (to_x, to_y) = (origin.0 + x, origin.1 + y);
                if to_x >= self.size.0 || to_y >= self.size.1 {
                    continue;
                }
                let from = ((y * width + x) * 4) as usize;
                let pixel = &mut self.pixels[(to_y * self.size.0 + to_x) as usize];
                pixel.red = rgba8[from];
                pixel.green = rgba8[from + 1];
                pixel.blue = rgba8[from + 2];
                pixel.alpha = 255;
            }
        }
        let path = PathBuf::from(format!("{}-{stage}.bmp", prefix.display()));
        write_bmp(&path, &self.pixels, self.size).expect("snapshot");
    }
}

/// Stands in for the GPU-backed Develop view: the real [`ViewState`]
/// geometry behind the real input routing, publishing the zoom bar after
/// every change exactly as the controller does.
pub(super) struct ViewHost {
    pub(super) app: slint::Weak<AppWindow>,
    pub(super) input: RefCell<ViewInput>,
    pub(super) view: RefCell<Recorder>,
}

/// A [`ViewState`] that remembers the last zoom anchor and glide it was
/// given.
pub(super) struct Recorder {
    pub(super) state: ViewState,
    pub(super) anchor: Option<(f64, f64)>,
    pub(super) motion: Option<Duration>,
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
    pub(super) fn state(&self) -> ViewState {
        self.view.borrow().state
    }

    pub(super) fn take_anchor(&self) -> (f64, f64) {
        self.view.borrow_mut().anchor.take().expect("a zoom anchor")
    }

    pub(super) fn take_motion(&self) -> Option<Duration> {
        self.view.borrow_mut().motion.take()
    }
}

pub(super) fn close(a: (f64, f64), b: (f64, f64), tolerance: f64) -> bool {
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

/// Scrolls the develop panel until the widget `id` is in view: the
/// Transform and Lens rows sit below the fold of the check's window. A
/// slider under a collapsed heading (Sharpening starts collapsed, #264) is
/// expanded first, as a click on its heading would.
pub(super) fn scroll_panel_to(ui: &mut Harness, id: &str) -> crate::control::widgets::Widget {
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
    // It scrolls down only: start from the top when the widget is not in
    // view, as it may be above (the panel's length varies, #382).
    ui.render();
    if widgets::find(&ui.app, id).is_err() {
        scroll_panel_home(ui);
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
pub(super) fn scroll_panel_home(ui: &mut Harness) {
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

/// Whether the widget `id` reports itself checked to a screen reader,
/// which for a std `Button` is its own `checked`.
pub(super) fn widget_checked(ui: &Harness, id: &str) -> bool {
    use crate::control::widgets;
    widgets::find(&ui.app, id).expect("widget").to_json()["checked"] == true
}

/// Clicks the widget `id` at its centre, as a person would.
pub(super) fn click_widget(ui: &mut Harness, id: &str) {
    use crate::control::widgets;
    let at = widgets::find(&ui.app, id).expect("widget").point(0.5, 0.5);
    ui.click(at.x, at.y);
    ui.render();
}

/// A crop view harness on a GFX 50R stand-in whose file carries a barrel
/// lens profile (#92), its checkbox live, with the Photo menu's resets.
pub(super) fn lens_crop_harness(name: &str) -> (Harness, PathBuf, Rc<RefCell<LibraryController>>) {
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
    let library =
        super::test_library_with_mounts(&ui, None, crate::ui_check::fake_mounts::fake_mounts());
    settings_sync::install(&ui.app, &library, &ui.editor);
    ui.editor.sync_ui(&ui.app);
    assert!(ui.app.global::<LensState>().get_available());
    (ui, workspace, library)
}

/// A Develop window with the crop tool's input on the real controller: a
/// stand-in GFX 50R photo (no GPU) whose view zooms and pans (#142).
pub(super) fn crop_view_harness(name: &str) -> (Harness, PathBuf, (f32, f32)) {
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

pub(super) fn ready_tiles(app: &AppWindow) -> Vec<LibraryTile> {
    app.global::<LibraryState>()
        .get_tiles()
        .iter()
        .filter(|tile| tile.shown && tile.has_image && tile.state == TileState::Ready)
        .collect()
}

pub(super) fn selected_tile(app: &AppWindow) -> Option<i32> {
    app.global::<LibraryState>()
        .get_tiles()
        .iter()
        .find(|tile| tile.shown && tile.current)
        .map(|tile| tile.index)
}

pub(super) fn tile_at(app: &AppWindow, index: i32) -> LibraryTile {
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
pub(super) fn three_fixtures() -> PathBuf {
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
pub(super) fn place_fixture(source: &Path, dest: &Path) -> std::io::Result<()> {
    match std::fs::hard_link(source, dest) {
        Ok(()) => return Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            if super::library_grid_checks::same_file(source, dest)? {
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

pub(super) fn wait_for_grid(ui: &mut Harness, library: &RefCell<LibraryController>, count: usize) {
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

pub(super) fn culling(flag: Flag, rating: u8, color_label: ColorLabel) -> Culling {
    Culling {
        flag,
        rating,
        color_label,
        reviewed: true,
    }
}

/// Grid tile `index`'s size and RGBA pixels (empty without an image).
pub(super) fn tile_pixels(app: &AppWindow, index: i32) -> ((u32, u32), Vec<u8>) {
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
pub(super) fn wait_for(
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

/// Waits until grid tile `index` shows a thumbnail (of `size`, when given)
/// and returns its size.
pub(super) fn wait_for_thumbnail(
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

pub(super) fn grid_ids(library: &RefCell<LibraryController>) -> Vec<PhotoId> {
    library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.id.clone())
        .collect()
}

pub(super) fn strip_tiles(app: &AppWindow) -> Vec<FilmstripTile> {
    let mut tiles: Vec<FilmstripTile> = app
        .global::<FilmstripState>()
        .get_tiles()
        .iter()
        .filter(|tile| tile.shown)
        .collect();
    tiles.sort_by_key(|tile| tile.index);
    tiles
}

/// The survey's tile `index` as `ui.inspect` reports it.
pub(super) fn survey_tile(library: &RefCell<LibraryController>, index: usize) -> serde_json::Value {
    library.borrow().survey_report().expect("surveying")["tiles"][index].clone()
}

/// Clicks the widget `id` as `ui.click` does.
pub(super) fn click_id(ui: &mut Harness, id: &str) {
    use crate::control::widgets;
    let widget = widgets::find(&ui.app, id).expect("widget");
    for (delay, event) in widgets::click(widget.point(0.5, 0.5), PointerEventButton::Left) {
        ui.wait(delay.as_millis() as u64);
        ui.dispatch(event);
    }
    ui.render();
}

/// A compositor on a headless GPU adapter, if there is one.
pub(super) fn headless_compositor() -> Option<Arc<viewport_renderer::TiledCompositor>> {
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

/// Runs the renderer and the pump timer until the open photo is open and
/// composed.
pub(super) fn pump_develop(ui: &Harness, stage: &str) {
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
pub(super) fn pump_zoom(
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
pub(super) fn zoom_progress(view: &ViewState, from: &ViewState, to: &ViewState) -> f64 {
    (view.zoom() / from.zoom()).ln() / (to.zoom() / from.zoom()).ln()
}

/// Opens `menu` in the menu bar Slint draws when there is no native one
/// and returns where its item `title` is and whether it shows a check
/// mark. The menu stays open.
pub(super) fn menu_item(ui: &mut Harness, menu: &str, title: &str) -> (LogicalPosition, bool) {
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
pub(super) fn submenu_item(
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
pub(super) fn popup_item(ui: &Harness, title: &str) -> Option<(LogicalPosition, bool)> {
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

/// Presses at the middle of widget `id`, moves by `dx`, `dy` in four steps
/// and releases (#160); `during` sees the window before the release. It
/// never draws, so a GPU check can use it too.
pub(super) fn drag_widget(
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

/// A pane's size as shown, in logical px.
pub(super) fn pane_size(ui: &Harness, pane: &str) -> f64 {
    super::layout_checks::pane_json(ui, pane)["size"]
        .as_f64()
        .unwrap_or_else(|| panic!("no {pane} pane: {}", layout::inspect(&ui.app)))
}

/// Types `text` into whatever has the keyboard focus, key by key.
pub(super) fn type_text(ui: &Harness, text: &str) {
    for letter in text.chars() {
        ui.key(letter);
    }
}
