//! Headless end-to-end check of the develop panel: real `AppWindow`, real
//! edit controller and catalog, synthetic pointer and key events through a
//! software-rendered window. No GPU, preview worker, or OS automation is
//! involved, so this runs anywhere `cargo test` does.
//!
//! Set `PHOTO_WORKFLOW_UI_SNAPSHOT=/path/prefix` to also write BMP snapshots
//! of the window after each stage.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use develop_settings::DevelopSettings;
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize, VecModel};

use super::*;

const WIDTH: u32 = 1120;
const HEIGHT: u32 = 760;
// Palette.border, the slider track colour.
const TRACK: (u8, u8, u8) = (0x30, 0x31, 0x2c);

/// A software window plus a manual clock, so click timing (and therefore
/// double-click detection) is deterministic.
struct HeadlessPlatform {
    window: Rc<MinimalSoftwareWindow>,
    clock: Rc<Cell<Duration>>,
}

impl Platform for HeadlessPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.window.clone())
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
    snapshot_prefix: Option<PathBuf>,
}

impl Harness {
    fn new(catalog: &Path, source: &Path) -> Self {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let clock = Rc::new(Cell::new(Duration::from_secs(1)));
        slint::platform::set_platform(Box::new(HeadlessPlatform {
            window: window.clone(),
            clock: clock.clone(),
        }))
        .expect("headless platform");
        window.set_size(PhysicalSize::new(WIDTH, HEIGHT));
        let app = AppWindow::new().expect("window");
        let edits = EditController::open(catalog, source);
        assert!(edits.is_persistent(), "{:?}", edits.warning());
        let state = Rc::new(RefCell::new(AppState::with_edits(
            OPEN_IMAGE_ID,
            edits.edit_parameters().expect("parameters"),
        )));
        let editor = Rc::new(Editor {
            app: app.as_weak(),
            edits: RefCell::new(edits),
            controls: Rc::new(VecModel::default()),
            state,
            service: Rc::new(RefCell::new(None)),
            fatal_error: Rc::new(RefCell::new(None)),
        });
        app.set_controls(editor.controls.clone().into());
        app.set_controls_enabled(true);
        app.set_loading(false);
        app.set_status_label("Headless develop panel check".into());
        editor.sync_ui(&app);
        install_edit_callbacks(&app, &editor);
        app.show().expect("show");
        let mut harness = Self {
            window,
            clock,
            app,
            editor,
            pixels: vec![PremultipliedRgbaColor::default(); (WIDTH * HEIGHT) as usize],
            snapshot_prefix: std::env::var_os("PHOTO_WORKFLOW_UI_SNAPSHOT").map(PathBuf::from),
        };
        harness.render();
        harness
    }

    fn render(&mut self) {
        slint::platform::update_timers_and_animations();
        self.window.request_redraw();
        let pixels = &mut self.pixels;
        self.window.draw_if_needed(|renderer| {
            renderer.render(pixels, WIDTH as usize);
        });
    }

    fn pixel(&self, x: u32, y: u32) -> (u8, u8, u8) {
        let pixel = self.pixels[(y * WIDTH + x) as usize];
        (pixel.red, pixel.green, pixel.blue)
    }

    /// Finds the slider track: a 4px-tall run of the track colour inside the
    /// develop panel, sampled left of the default tick.
    fn slider_row(&self) -> (f32, f32) {
        let panel_left = WIDTH - 260;
        let (from, to) = (panel_left + 30, panel_left + 100);
        for y in 0..HEIGHT - 4 {
            let is_track = |y: u32| (from..to).all(|x| self.pixel(x, y) == TRACK);
            if (y..y + 4).all(is_track) {
                return (from as f32, y as f32 + 2.0);
            }
        }
        panic!("slider track not found in the develop panel");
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
        write_bmp(&path, &self.pixels).expect("snapshot");
    }
}

fn write_bmp(path: &Path, pixels: &[PremultipliedRgbaColor]) -> std::io::Result<()> {
    let row = (WIDTH * 3).next_multiple_of(4);
    let size = 54 + row * HEIGHT;
    let mut bytes = Vec::with_capacity(size as usize);
    bytes.extend_from_slice(b"BM");
    bytes.extend_from_slice(&size.to_le_bytes());
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(&54u32.to_le_bytes());
    bytes.extend_from_slice(&40u32.to_le_bytes());
    bytes.extend_from_slice(&(WIDTH as i32).to_le_bytes());
    bytes.extend_from_slice(&(HEIGHT as i32).to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&24u16.to_le_bytes());
    bytes.extend_from_slice(&[0; 24]);
    for y in (0..HEIGHT).rev() {
        let start = bytes.len();
        for x in 0..WIDTH {
            let pixel = pixels[(y * WIDTH + x) as usize];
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
