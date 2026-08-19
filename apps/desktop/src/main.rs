#[cfg(feature = "diagnostics-overlay")]
mod diagnostics;
mod state;

use std::cell::RefCell;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

#[cfg(feature = "diagnostics-overlay")]
use diagnostics::DiagnosticsController;
use image_domain::{Dimensions, ImageId};
use preview_service::{PreviewEvent, PreviewService};
use slint::ComponentHandle;
use state::AppState;

slint::include_modules!();

const OPEN_IMAGE_ID: ImageId = ImageId::new(1);
const HELP: &str = "\
Usage: photo-workflow-desktop [RAW_PATH]

Open a supported PEF or RAF file through the durable off-thread preview path.
When RAW_PATH is omitted, the reviewed Pentax K10D PEF fixture is used.";

fn main() {
    if let Err(error) = run() {
        eprintln!("photo-workflow error: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let Some(path) = raw_path(std::env::args_os().skip(1))? else {
        println!("{HELP}");
        return Ok(());
    };
    slint_render_bridge::select_wgpu_backend()?;
    let app = AppWindow::new()?;
    app.set_file_label(path.display().to_string().into());
    app.set_diagnostics_available(cfg!(feature = "diagnostics-overlay"));

    let state = Rc::new(RefCell::new(AppState::new(OPEN_IMAGE_ID)?));
    let service = Rc::new(RefCell::new(None::<PreviewService>));
    let retired_services = Rc::new(RefCell::new(Vec::<PreviewService>::new()));
    let fatal_error = Rc::new(RefCell::new(None::<String>));
    #[cfg(feature = "diagnostics-overlay")]
    let diagnostics = Rc::new(RefCell::new(DiagnosticsController::default()));

    install_exposure_callback(&app, &state, &service, &fatal_error);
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

fn install_exposure_callback(
    app: &AppWindow,
    state: &Rc<RefCell<AppState>>,
    service: &Rc<RefCell<Option<PreviewService>>>,
    fatal_error: &Rc<RefCell<Option<String>>>,
) {
    let app_weak = app.as_weak();
    let state = Rc::clone(state);
    let service = Rc::clone(service);
    let fatal_error = Rc::clone(fatal_error);
    app.on_exposure_changed(move |value| {
        let Some(app) = app_weak.upgrade() else {
            return;
        };
        let request = output_dimensions(&app)
            .and_then(|dimensions| state.borrow_mut().change_exposure(value, dimensions));
        match request {
            Ok(Some(request)) => match submit_request(&service, request) {
                Ok(()) => {
                    app.set_status_label(
                        format!("Rendering {:.1} EV", request.edits().exposure.stops()).into(),
                    );
                    app.set_availability_status(AvailabilityStatus::Available);
                }
                Err(error) => set_unavailable(&app_weak, &fatal_error, error),
            },
            Ok(None) => {}
            Err(error) => set_unavailable(&app_weak, &fatal_error, error.to_string()),
        }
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
                            format!("Rendering {:.1} EV", request.edits().exposure.stops()).into(),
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
                            format!(
                                "{} | {:.1} EV",
                                frame.identity,
                                state.borrow().exposure().stops()
                            )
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

fn raw_path(
    arguments: impl Iterator<Item = std::ffi::OsString>,
) -> Result<Option<PathBuf>, Box<dyn Error>> {
    let arguments: Vec<_> = arguments.collect();
    match arguments.as_slice() {
        [] => Ok(Some(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/raw/pentax-k10d-iso100.pef"),
        )),
        [argument] if argument == "-h" || argument == "--help" => Ok(None),
        [path] => Ok(Some(PathBuf::from(path))),
        _ => Err("usage: photo-workflow-desktop [RAW_PATH]".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_accepts_default_pef_and_explicit_pef_or_raf_paths() {
        let default = raw_path(std::iter::empty())
            .expect("default")
            .expect("path");
        assert!(default.ends_with("fixtures/raw/pentax-k10d-iso100.pef"));
        assert_eq!(
            raw_path([std::ffi::OsString::from("photo.pef")].into_iter()).expect("PEF argument"),
            Some(PathBuf::from("photo.pef"))
        );
        assert_eq!(
            raw_path([std::ffi::OsString::from("photo.raf")].into_iter()).expect("RAF argument"),
            Some(PathBuf::from("photo.raf"))
        );
        assert!(
            raw_path(
                [
                    std::ffi::OsString::from("one.pef"),
                    std::ffi::OsString::from("two.pef")
                ]
                .into_iter()
            )
            .is_err()
        );
    }

    #[test]
    fn cli_help_is_a_successful_non_launching_action() {
        for argument in ["-h", "--help"] {
            assert_eq!(
                raw_path([std::ffi::OsString::from(argument)].into_iter()).expect("help"),
                None
            );
        }
        assert!(HELP.contains("PEF or RAF"));
    }

    #[cfg(not(feature = "diagnostics-overlay"))]
    #[test]
    fn diagnostics_overlay_is_disabled_by_default() {
        const { assert!(!cfg!(feature = "diagnostics-overlay")) };
    }
}
