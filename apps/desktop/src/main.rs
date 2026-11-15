mod develop;
#[cfg(feature = "diagnostics-overlay")]
mod diagnostics;
mod edits;
mod launch;
mod state;
#[cfg(test)]
mod ui_check;

use std::cell::RefCell;
use std::error::Error;
use std::path::PathBuf;
use std::rc::Rc;

use develop::DevelopController;
use edits::{Change, EditController};
use image_domain::{Dimensions, ImageId};
use slint::{ComponentHandle, Model, VecModel};
use state::AppState;

slint::include_modules!();

const OPEN_IMAGE_ID: ImageId = ImageId::new(1);
const USAGE: &str = "usage: photo-workflow-desktop [--catalog CATALOG_PATH] [RAW_PATH]";
const HELP: &str = "\
Usage: photo-workflow-desktop [--catalog CATALOG_PATH] [RAW_PATH]

Open a supported PEF or RAF file in the zoomable Develop view: a binned
draft appears first, then regional 1:2 and 1:1 tiles as you zoom.
When RAW_PATH is omitted, a source-checkout run opens the reviewed Pentax
K10D PEF fixture; the macOS app bundle opens without a photo and logs to
~/Library/Logs/Photo Workflow Lab/.

Develop settings and their undo history are saved per photo in a SQLite edit
catalog. CATALOG_PATH defaults to the platform data directory (on macOS
~/Library/Application Support/Photo Workflow Lab/catalog.sqlite3).

Click the photo to zoom to 100 % at that pixel and click again for Fit; drag
to pan (dragging never zooms). Z toggles the same zoom at the pointer, F or 0
fits, 2 is 1:2 and 1 is 100 %; the Fit / 1:2 / 100% buttons do the same. The
mouse wheel and trackpad pinch zoom around the pointer.

Drag a slider to preview; releasing it records one undo step. Double-click a
slider or its label to reset it. Undo and redo with Cmd-Z and Shift-Cmd-Z
(Ctrl on other platforms) or the Edit menu.";

#[derive(Debug, PartialEq, Eq)]
struct LaunchOptions {
    raw_path: Option<PathBuf>,
    catalog_path: Option<PathBuf>,
}

fn main() {
    if launch::running_from_app_bundle() {
        launch::start_bundle_log();
    }
    if let Err(error) = run() {
        eprintln!("photo-workflow error: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let Some(options) = launch_options(std::env::args_os().skip(1))? else {
        println!("{HELP}");
        return Ok(());
    };
    let Some(path) = options
        .raw_path
        .or_else(|| launch::default_raw_path(launch::running_from_app_bundle()))
    else {
        return run_without_photo();
    };
    let edits = match options.catalog_path.or_else(edits::default_catalog_path) {
        Some(catalog_path) => {
            let controller = EditController::open(&catalog_path, &path);
            if controller.is_persistent() {
                eprintln!("edit catalog: {}", catalog_path.display());
            }
            controller
        }
        None => EditController::unsaved("edits will not be saved: no catalog location"),
    };
    if let Some(warning) = edits.warning() {
        eprintln!("photo-workflow warning: {warning}");
    }

    slint_render_bridge::select_wgpu_backend()?;
    let app = AppWindow::new()?;
    app.set_file_label(path.display().to_string().into());
    app.set_diagnostics_available(cfg!(feature = "diagnostics-overlay"));

    let state = Rc::new(RefCell::new(AppState::with_edits(
        OPEN_IMAGE_ID,
        edits.edit_parameters()?,
    )));
    let fatal_error = Rc::new(RefCell::new(None::<String>));
    let develop = DevelopController::new(
        &app,
        path,
        Rc::clone(&state),
        Rc::clone(&fatal_error),
        edits.edit_parameters()?,
        edits.summary(),
    );

    let editor = Rc::new(Editor {
        app: app.as_weak(),
        edits: RefCell::new(edits),
        controls: Rc::new(VecModel::default()),
        state: Rc::clone(&state),
        develop: Rc::clone(&develop),
        fatal_error: Rc::clone(&fatal_error),
    });
    app.set_controls(editor.controls.clone().into());
    editor.sync_ui(&app);
    install_edit_callbacks(&app, &editor);
    let timer = develop.install(&app)?;

    app.run()?;
    timer.stop();
    develop.shutdown();
    if let Some(error) = fatal_error.borrow_mut().take() {
        return Err(error.into());
    }
    Ok(())
}

/// Opens the window with nothing to develop, as a Finder launch does until the
/// Library can open a folder. No preview worker or edit catalog is started.
fn run_without_photo() -> Result<(), Box<dyn Error>> {
    eprintln!("no photo to open: pass a PEF or RAF path");
    slint_render_bridge::select_wgpu_backend()?;
    let app = AppWindow::new()?;
    app.set_file_label("No photo open".into());
    app.set_status_label("Open a PEF or RAF from the command line to develop it".into());
    app.set_loading(false);
    app.set_controls_enabled(false);
    app.set_diagnostics_available(false);
    app.run()?;
    Ok(())
}

/// Owns the edit controller and connects its changes to the UI and the
/// revisioned Develop view.
struct Editor {
    app: slint::Weak<AppWindow>,
    edits: RefCell<EditController>,
    controls: Rc<VecModel<ControlRow>>,
    state: Rc<RefCell<AppState>>,
    develop: Rc<DevelopController>,
    fatal_error: Rc<RefCell<Option<String>>>,
}

impl Editor {
    fn apply(&self, change: Result<Change, develop_settings::SettingsError>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let change = match change {
            Ok(change) => change,
            Err(error) => {
                eprintln!("photo-workflow warning: {error}");
                app.set_status_label(error.to_string().into());
                return;
            }
        };
        self.sync_ui(&app);
        if !change.needs_render() {
            return;
        }
        let parameters = match self.edits.borrow().edit_parameters() {
            Ok(parameters) => parameters,
            Err(error) => {
                set_unavailable(&self.app, &self.fatal_error, error.to_string());
                return;
            }
        };
        let request = output_dimensions(&app)
            .and_then(|dimensions| self.state.borrow_mut().change_edits(parameters, dimensions));
        match request {
            Ok(request) => {
                let summary = self.edits.borrow().summary();
                if request.is_some() {
                    app.set_status_label(format!("Rendering {summary}").into());
                    app.set_availability_status(AvailabilityStatus::Available);
                }
                self.develop.set_edits(parameters, summary);
            }
            Err(error) => set_unavailable(&self.app, &self.fatal_error, error.to_string()),
        }
    }

    fn sync_ui(&self, app: &AppWindow) {
        let edits = self.edits.borrow();
        let views = edits.controls();
        for (index, view) in views.iter().enumerate() {
            let row = ControlRow {
                id: view.id.into(),
                label: view.label.into(),
                section: view.section.to_uppercase().into(),
                minimum: view.minimum,
                maximum: view.maximum,
                step: view.step,
                default_value: view.default,
                value: view.value,
                display: view.display.clone().into(),
                is_default: view.is_default,
            };
            if index >= self.controls.row_count() {
                self.controls.push(row);
            } else if self.controls.row_data(index).as_ref() != Some(&row) {
                self.controls.set_row_data(index, row);
            }
        }
        let history = edits.document().history();
        app.set_can_undo(history.can_undo());
        app.set_can_redo(history.can_redo());
        app.set_undo_label(menu_label("Undo", edits.undo_label()).into());
        app.set_redo_label(menu_label("Redo", edits.redo_label()).into());
        let mut label = format!("History {}/{}", history.cursor(), history.len());
        if let Some(next) = edits.undo_label() {
            label.push_str(&format!(" | last: {next}"));
        }
        if let Some(warning) = edits.warning() {
            label.push_str(&format!("\n{warning}"));
        }
        app.set_history_label(label.into());
    }
}

fn menu_label(verb: &str, step: Option<&str>) -> String {
    match step {
        Some(step) => format!("{verb} {step}"),
        None => verb.to_owned(),
    }
}

fn install_edit_callbacks(app: &AppWindow, editor: &Rc<Editor>) {
    let handler = Rc::clone(editor);
    app.on_control_changed(move |id, value| {
        let change = handler.edits.borrow_mut().preview(&id, value);
        handler.apply(change);
    });
    let handler = Rc::clone(editor);
    app.on_control_released(move |id| {
        let change = handler.edits.borrow_mut().release(&id);
        handler.apply(change);
    });
    let handler = Rc::clone(editor);
    app.on_control_reset(move |id| {
        let change = handler.edits.borrow_mut().reset(&id);
        handler.apply(change);
    });
    let handler = Rc::clone(editor);
    app.on_undo(move || {
        let change = handler.edits.borrow_mut().undo();
        handler.apply(Ok(change));
    });
    let handler = Rc::clone(editor);
    app.on_redo(move || {
        let change = handler.edits.borrow_mut().redo();
        handler.apply(Ok(change));
    });
}

fn output_dimensions(app: &AppWindow) -> Result<Dimensions, state::StateError> {
    let width = app.get_requested_texture_width().max(0) as u32;
    let height = app.get_requested_texture_height().max(0) as u32;
    Dimensions::new(width, height).map_err(state::StateError::Domain)
}

fn set_unavailable(
    app_weak: &slint::Weak<AppWindow>,
    fatal_error: &RefCell<Option<String>>,
    message: String,
) {
    eprintln!("photo-workflow error: {message}");
    *fatal_error.borrow_mut() = Some(message.clone());
    if let Some(app) = app_weak.upgrade() {
        app.set_loading(false);
        app.set_availability_status(AvailabilityStatus::Unavailable);
        app.set_controls_enabled(false);
        app.set_status_label(message.into());
    }
}

fn launch_options(
    arguments: impl Iterator<Item = std::ffi::OsString>,
) -> Result<Option<LaunchOptions>, Box<dyn Error>> {
    let mut raw_path = None;
    let mut catalog_path = None;
    let mut arguments = arguments;
    while let Some(argument) = arguments.next() {
        if argument == "-h" || argument == "--help" {
            return Ok(None);
        }
        // Older macOS passes a process serial number to Finder-launched apps.
        if argument
            .to_str()
            .is_some_and(|text| text.starts_with("-psn_"))
        {
            continue;
        }
        if argument == "--catalog" {
            let Some(value) = arguments.next() else {
                return Err(USAGE.into());
            };
            if catalog_path.replace(PathBuf::from(value)).is_some() {
                return Err(USAGE.into());
            }
        } else if let Some(value) = argument
            .to_str()
            .and_then(|text| text.strip_prefix("--catalog="))
        {
            if catalog_path.replace(PathBuf::from(value)).is_some() {
                return Err(USAGE.into());
            }
        } else if argument.to_str().is_some_and(|text| text.starts_with("--"))
            || raw_path.replace(PathBuf::from(argument)).is_some()
        {
            return Err(USAGE.into());
        }
    }
    Ok(Some(LaunchOptions {
        raw_path,
        catalog_path,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(arguments: &[&str]) -> Result<Option<LaunchOptions>, Box<dyn Error>> {
        launch_options(arguments.iter().map(std::ffi::OsString::from))
    }

    #[test]
    fn cli_accepts_no_path_or_one_explicit_pef_or_raf_path() {
        let default = options(&[]).expect("default").expect("options");
        assert_eq!(default.raw_path, None);
        assert_eq!(default.catalog_path, None);
        assert_eq!(
            options(&["-psn_0_12345"]).expect("finder launch"),
            Some(default)
        );
        for name in ["photo.pef", "photo.raf"] {
            assert_eq!(
                options(&[name]).expect("argument"),
                Some(LaunchOptions {
                    raw_path: Some(PathBuf::from(name)),
                    catalog_path: None,
                })
            );
        }
        assert!(options(&["one.pef", "two.pef"]).is_err());
    }

    #[test]
    fn cli_accepts_a_catalog_path_in_either_form_and_position() {
        let expected = Some(LaunchOptions {
            raw_path: Some(PathBuf::from("photo.pef")),
            catalog_path: Some(PathBuf::from("/tmp/edits.sqlite3")),
        });
        assert_eq!(
            options(&["--catalog", "/tmp/edits.sqlite3", "photo.pef"]).expect("before"),
            expected
        );
        assert_eq!(
            options(&["photo.pef", "--catalog=/tmp/edits.sqlite3"]).expect("after"),
            expected
        );
        let default_raw = options(&["--catalog", "c.sqlite3"])
            .expect("catalog only")
            .expect("options");
        assert_eq!(default_raw.raw_path, None);
        assert!(options(&["--catalog"]).is_err());
        assert!(options(&["--catalog", "a", "--catalog", "b"]).is_err());
        assert!(options(&["--unknown"]).is_err());
    }

    #[test]
    fn cli_help_is_a_successful_non_launching_action() {
        for argument in ["-h", "--help"] {
            assert!(options(&[argument]).expect("help").is_none());
            assert!(
                options(&["--catalog", "c", argument])
                    .expect("help")
                    .is_none()
            );
        }
        assert!(HELP.contains("PEF or RAF"));
        assert!(HELP.contains("--catalog"));
        assert!(HELP.contains("Cmd-Z"));
    }

    #[cfg(not(feature = "diagnostics-overlay"))]
    #[test]
    fn diagnostics_overlay_is_disabled_by_default() {
        const { assert!(!cfg!(feature = "diagnostics-overlay")) };
    }
}
