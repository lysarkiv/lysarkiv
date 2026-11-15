#[cfg(feature = "diagnostics-overlay")]
mod diagnostics;
mod edits;
mod launch;
mod state;
#[cfg(test)]
mod ui_check;

use std::cell::RefCell;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

#[cfg(feature = "diagnostics-overlay")]
use diagnostics::DiagnosticsController;
use edits::{Change, EditController};
use image_domain::{Dimensions, ImageId};
use preview_service::{PreviewEvent, PreviewService};
use slint::{ComponentHandle, Model, VecModel};
use state::AppState;

slint::include_modules!();

const OPEN_IMAGE_ID: ImageId = ImageId::new(1);
const USAGE: &str = "usage: photo-workflow-desktop [--catalog CATALOG_PATH] [RAW_PATH]";
const HELP: &str = "\
Usage: photo-workflow-desktop [--catalog CATALOG_PATH] [RAW_PATH]

Open a supported PEF or RAF file through the durable off-thread preview path.
When RAW_PATH is omitted, a source-checkout run opens the reviewed Pentax
K10D PEF fixture; the macOS app bundle opens without a photo and logs to
~/Library/Logs/Photo Workflow Lab/.

Develop settings and their undo history are saved per photo in a SQLite edit
catalog. CATALOG_PATH defaults to the platform data directory (on macOS
~/Library/Application Support/Photo Workflow Lab/catalog.sqlite3).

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
    let service = Rc::new(RefCell::new(None::<PreviewService>));
    let retired_services = Rc::new(RefCell::new(Vec::<PreviewService>::new()));
    let fatal_error = Rc::new(RefCell::new(None::<String>));
    #[cfg(feature = "diagnostics-overlay")]
    let diagnostics = Rc::new(RefCell::new(DiagnosticsController::default()));

    let editor = Rc::new(Editor {
        app: app.as_weak(),
        edits: RefCell::new(edits),
        controls: Rc::new(VecModel::default()),
        state: Rc::clone(&state),
        service: Rc::clone(&service),
        fatal_error: Rc::clone(&fatal_error),
    });
    app.set_controls(editor.controls.clone().into());
    editor.sync_ui(&app);
    install_edit_callbacks(&app, &editor);
    install_rendering_notifier(
        &app,
        &path,
        &state,
        &service,
        &retired_services,
        &fatal_error,
        #[cfg(feature = "diagnostics-overlay")]
        &diagnostics,
    )?;

    let timer = slint::Timer::default();
    {
        let app = app.as_weak();
        let state = Rc::clone(&state);
        let service = Rc::clone(&service);
        let retired_services = Rc::clone(&retired_services);
        let fatal_error = Rc::clone(&fatal_error);
        let editor = Rc::clone(&editor);
        #[cfg(feature = "diagnostics-overlay")]
        let diagnostics = Rc::clone(&diagnostics);
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(16),
            move || {
                drain_events(
                    &app,
                    &state,
                    &service,
                    &retired_services,
                    &fatal_error,
                    &editor,
                    #[cfg(feature = "diagnostics-overlay")]
                    &diagnostics,
                )
            },
        );
    }

    app.run()?;
    timer.stop();
    if let Some(service) = service.borrow_mut().take() {
        service.shutdown()?;
    }
    for service in retired_services.borrow_mut().drain(..) {
        service.shutdown()?;
    }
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
/// revisioned preview path.
struct Editor {
    app: slint::Weak<AppWindow>,
    edits: RefCell<EditController>,
    controls: Rc<VecModel<ControlRow>>,
    state: Rc<RefCell<AppState>>,
    service: Rc<RefCell<Option<PreviewService>>>,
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
            Ok(Some(request)) => match submit_request(&self.service, request) {
                Ok(()) => {
                    app.set_status_label(
                        format!("Rendering {}", self.edits.borrow().summary()).into(),
                    );
                    app.set_availability_status(AvailabilityStatus::Available);
                }
                Err(error) => set_unavailable(&self.app, &self.fatal_error, error),
            },
            Ok(None) => {}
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

fn install_rendering_notifier(
    app: &AppWindow,
    path: &Path,
    state: &Rc<RefCell<AppState>>,
    service: &Rc<RefCell<Option<PreviewService>>>,
    retired_services: &Rc<RefCell<Vec<PreviewService>>>,
    fatal_error: &Rc<RefCell<Option<String>>>,
    #[cfg(feature = "diagnostics-overlay")] diagnostics: &Rc<RefCell<DiagnosticsController>>,
) -> Result<(), slint::SetRenderingNotifierError> {
    let app_weak = app.as_weak();
    let path = path.to_path_buf();
    let state = Rc::clone(state);
    let service = Rc::clone(service);
    let retired_services = Rc::clone(retired_services);
    let fatal_error = Rc::clone(fatal_error);
    #[cfg(feature = "diagnostics-overlay")]
    let diagnostics = Rc::clone(diagnostics);
    app.window().set_rendering_notifier(
        move |rendering_state, graphics_api| match rendering_state {
            slint::RenderingState::RenderingSetup => {
                let result = slint_render_bridge::shared_wgpu_context(graphics_api)
                    .map_err(|error| error.to_string())
                    .and_then(|context| {
                        PreviewService::start(
                            path.clone(),
                            OPEN_IMAGE_ID,
                            context.device,
                            context.queue,
                        )
                        .map_err(|error| error.to_string())
                    });
                match result {
                    Ok(created) => {
                        #[cfg(feature = "diagnostics-overlay")]
                        diagnostics.borrow_mut().reset();
                        if let Some(mut previous) = service.borrow_mut().replace(created) {
                            previous.request_shutdown();
                            retired_services.borrow_mut().push(previous);
                        }
                        if let Some(app) = app_weak.upgrade() {
                            app.set_status_label("Decoding and developing RAW".into());
                        }
                    }
                    Err(error) => set_unavailable(&app_weak, &fatal_error, error),
                }
            }
            slint::RenderingState::BeforeRendering => {
                let Some(app) = app_weak.upgrade() else {
                    return;
                };
                let request = output_dimensions(&app)
                    .and_then(|dimensions| state.borrow_mut().resize(dimensions));
                match request {
                    Ok(Some(request)) => {
                        if let Err(error) = submit_request(&service, request) {
                            set_unavailable(&app_weak, &fatal_error, error.to_string());
                        }
                    }
                    Ok(None) => {}
                    Err(error) => set_unavailable(&app_weak, &fatal_error, error.to_string()),
                }
            }
            slint::RenderingState::RenderingTeardown => {
                if let Some(app) = app_weak.upgrade() {
                    app.set_viewport_texture(slint::Image::default());
                }
                if let Some(mut created) = service.borrow_mut().take() {
                    created.request_shutdown();
                    retired_services.borrow_mut().push(created);
                }
            }
            _ => {}
        },
    )
}

fn drain_events(
    app_weak: &slint::Weak<AppWindow>,
    state: &RefCell<AppState>,
    service: &RefCell<Option<PreviewService>>,
    retired_services: &RefCell<Vec<PreviewService>>,
    fatal_error: &RefCell<Option<String>>,
    editor: &Editor,
    #[cfg(feature = "diagnostics-overlay")] diagnostics: &RefCell<DiagnosticsController>,
) {
    #[cfg(feature = "diagnostics-overlay")]
    {
        let app = app_weak.upgrade();
        let service = service.borrow();
        if let (Some(app), Some(service)) = (app.as_ref(), service.as_ref())
            && let Err(error) = diagnostics
                .borrow_mut()
                .refresh_if_changed(app, Some(service))
        {
            set_unavailable(app_weak, fatal_error, error.to_string());
            return;
        }
    }
    loop {
        let event = {
            let borrowed = service.borrow();
            let Some(created) = borrowed.as_ref() else {
                return;
            };
            match created.try_next_event() {
                Ok(event) => event,
                Err(error) => {
                    drop(borrowed);
                    if let Some(mut stopped) = service.borrow_mut().take() {
                        stopped.request_shutdown();
                        retired_services.borrow_mut().push(stopped);
                    }
                    if fatal_error.borrow().is_none() {
                        set_unavailable(app_weak, fatal_error, error.to_string());
                    }
                    return;
                }
            }
        };
        let Some(event) = event else {
            return;
        };
        let Some(app) = app_weak.upgrade() else {
            return;
        };
        match event {
            PreviewEvent::SourceReady {
                image_id,
                metadata,
                dimensions,
                ..
            } => {
                if image_id != OPEN_IMAGE_ID {
                    set_unavailable(
                        app_weak,
                        fatal_error,
                        format!("worker loaded unexpected {image_id}"),
                    );
                    continue;
                }
                app.set_metadata_label(
                    format!(
                        "{} {} | {}x{}",
                        metadata.make,
                        metadata.model,
                        dimensions.width(),
                        dimensions.height()
                    )
                    .into(),
                );
                app.set_controls_enabled(true);
                let request = output_dimensions(&app)
                    .and_then(|output| state.borrow_mut().source_ready(dimensions, output));
                match request {
                    Ok(request) => match submit_request(service, request) {
                        Ok(()) => app.set_status_label(
                            format!("Rendering {}", editor.edits.borrow().summary()).into(),
                        ),
                        Err(error) => set_unavailable(app_weak, fatal_error, error),
                    },
                    Err(error) => set_unavailable(app_weak, fatal_error, error.to_string()),
                }
            }
            PreviewEvent::FrameReady {
                frame,
                #[cfg(feature = "diagnostics-overlay")]
                request_submitted_at,
                ..
            } => match state.borrow().admit(frame.identity) {
                Ok(()) => match slint_render_bridge::import_texture(frame.texture) {
                    Ok(image) => {
                        #[cfg(feature = "diagnostics-overlay")]
                        diagnostics
                            .borrow_mut()
                            .record_accepted(request_submitted_at);
                        app.set_viewport_texture(image);
                        app.set_loading(false);
                        app.set_availability_status(AvailabilityStatus::Available);
                        app.set_status_label(
                            format!("{} | {}", frame.identity, editor.edits.borrow().summary())
                                .into(),
                        );
                        app.window().request_redraw();
                    }
                    Err(error) => set_unavailable(app_weak, fatal_error, error.to_string()),
                },
                Err(reason) => {
                    #[cfg(feature = "diagnostics-overlay")]
                    diagnostics.borrow_mut().record_ui_rejection();
                    eprintln!("rejected stale {}: {reason}", frame.identity);
                }
            },
            PreviewEvent::Rejected { identity, reason } => {
                eprintln!("worker skipped stale {identity}: {reason:?}");
            }
            PreviewEvent::Failed { identity, error } => {
                if let Some(mut stopped) = service.borrow_mut().take() {
                    stopped.request_shutdown();
                    retired_services.borrow_mut().push(stopped);
                }
                let message = if identity.is_some() && identity != state.borrow().current_identity()
                {
                    format!("preview worker stopped after obsolete {identity:?} failed: {error}")
                } else {
                    error.to_string()
                };
                set_unavailable(app_weak, fatal_error, message);
                return;
            }
        }
    }
}

fn submit_request(
    service: &RefCell<Option<PreviewService>>,
    request: image_domain::FrameRequest,
) -> Result<(), String> {
    let borrowed = service.borrow();
    let created = borrowed
        .as_ref()
        .ok_or_else(|| "preview service is not initialized".to_string())?;
    created.request(request).map_err(|error| error.to_string())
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
