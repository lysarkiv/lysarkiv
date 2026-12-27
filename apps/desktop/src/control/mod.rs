//! The opt-in loopback control channel (#30): lets an agent or a script
//! drive the real app and see what it shows, without OS-level screen
//! capture or synthetic input.
//!
//! `--control DIR` (or `PHOTO_WORKFLOW_CONTROL=DIR`) starts it; it is off
//! otherwise, and an app bundle never starts it. It listens on an
//! OS-chosen port on 127.0.0.1 only and writes the port and a random token
//! to `DIR/control.json` (readable by the user only); every request must
//! carry the token. Give each worktree or agent its own `DIR` and they
//! never collide. Screenshots are saved in `DIR` too.
//!
//! Requests are JSON lines (see [`server`]) and run on the UI thread.
//! Methods that wait (settling, screenshots, pointer gestures) are driven by
//! a timer, so the UI thread is never blocked for longer than one offscreen
//! frame, and every request answers within its `timeout_ms`.
//!
//! The window is not always drawn: macOS never asks an occluded window, one
//! on another Space or one behind a locked screen for a frame, which is the
//! usual case when an agent launches the app. Slint then renders nothing,
//! and the develop renderer (created on the first frame) never starts. The
//! channel renders such frames offscreen with Slint's
//! [`slint::Window::take_snapshot`], which draws the whole UI (the develop
//! viewport included, whose wgpu texture is the renderer's real output) into
//! a texture and reads it back in-process. `ui.inspect` reports whether the
//! system shows the window. While the channel is open the app also opts
//! out of App Nap, which would otherwise throttle a hidden app's UI thread
//! until requests time out.

pub mod inspect;
mod methods;
mod server;
pub mod widgets;

use std::cell::{Cell, RefCell};
use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::io::{BufWriter, Read, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use image_domain::FrameIdentity;
use serde_json::{Map, Value, json};
use slint::{ComponentHandle, Rgba8Pixel, SharedPixelBuffer};

use crate::library::LibraryController;
use crate::window_chrome;
use crate::{
    AppWindow, AvailabilityStatus, CompareState, Editor, ExportState, LibraryState, LightroomState,
};
use server::{Outcome, Request};
use widgets::Gesture;

pub use methods::METHODS;

/// `PHOTO_WORKFLOW_CONTROL=DIR` starts the channel like `--control DIR`.
pub const VARIABLE: &str = "PHOTO_WORKFLOW_CONTROL";
const INFO_FILE: &str = "control.json";
/// How often waiting requests are advanced.
const TICK: Duration = Duration::from_millis(16);
/// How long the app must stay settled before the settling frame.
const QUIET: Duration = Duration::from_millis(100);
/// How long the window gets to draw its first frame before the channel
/// starts the renderer offscreen.
const FIRST_FRAME_GRACE: Duration = Duration::from_millis(500);

/// The control directory asked for by `--control DIR` (`flag`) or
/// [`VARIABLE`]; `None` leaves the channel off. An app bundle never starts
/// it: the variable is ignored there and the flag refused.
pub fn requested_dir(
    flag: Option<PathBuf>,
    variable: Option<OsString>,
    bundled: bool,
) -> Result<Option<PathBuf>, String> {
    if bundled {
        return match flag {
            Some(_) => Err("the control channel is not available in the app bundle".into()),
            None => Ok(None),
        };
    }
    Ok(flag.or_else(|| {
        variable
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    }))
}

thread_local! {
    static HOST: RefCell<Option<Rc<Host>>> = const { RefCell::new(None) };
}

/// The running channel. Dropping it stops answering (waiting requests fail)
/// and removes `control.json`.
pub struct Control {
    info: PathBuf,
    _awake: Option<window_chrome::KeepResponsive>,
}

impl Drop for Control {
    fn drop(&mut self) {
        HOST.with(|slot| slot.borrow_mut().take());
        let _ = fs::remove_file(&self.info);
    }
}

/// Starts the channel for `app`, keeping its files in `dir`.
pub fn start(
    app: &AppWindow,
    editor: &Rc<Editor>,
    library: &Rc<RefCell<LibraryController>>,
    dir: &Path,
) -> Result<Control, Box<dyn Error>> {
    fs::create_dir_all(dir)?;
    let dir = dir.canonicalize()?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    let token = token();
    let info = dir.join(INFO_FILE);
    let contents = json!({
        "port": port,
        "token": token,
        "pid": std::process::id(),
        "dir": dir,
    });
    write_private(&info, &serde_json::to_vec_pretty(&contents)?)?;
    let host = Rc::new_cyclic(|this| Host {
        this: this.clone(),
        app: app.as_weak(),
        editor: Rc::clone(editor),
        library: Rc::clone(library),
        dir,
        jobs: RefCell::new(Vec::new()),
        timer: slint::Timer::default(),
        captures: Cell::new(Captures::default()),
        screenshots: Cell::new(0),
        started: Instant::now(),
    });
    HOST.with(|slot| *slot.borrow_mut() = Some(Rc::clone(&host)));
    // A hidden app is otherwise napped and its UI thread throttled.
    let control = Control {
        info,
        _awake: window_chrome::keep_responsive("photo-workflow control channel"),
    };
    server::spawn(
        listener,
        token,
        Arc::new(|request: Request| {
            // After the event loop ends the request is dropped, and its
            // connection answers that the app is closing.
            let _ = slint::invoke_from_event_loop(move || dispatch(request));
        }),
    )?;
    host.start_renderer_if_undrawn();
    eprintln!(
        "control: listening on 127.0.0.1:{port} (see {})",
        control.info.display()
    );
    Ok(control)
}

fn dispatch(request: Request) {
    match HOST.with(|slot| slot.borrow().clone()) {
        Some(host) => host.handle(request),
        None => {
            let _ = request
                .reply
                .send(Err("the control channel has stopped".into()));
        }
    }
}

/// 128 random bits, hex-encoded.
fn token() -> String {
    let mut bytes = [0u8; 16];
    let random = fs::File::open("/dev/urandom").and_then(|mut file| file.read_exact(&mut bytes));
    if random.is_err() {
        use std::hash::{BuildHasher, Hasher};
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        for chunk in bytes.chunks_mut(8) {
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_u128(nanos);
            chunk.copy_from_slice(&hasher.finish().to_le_bytes());
        }
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Writes `contents` to `path`, readable by the user only.
fn write_private(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(contents)
}

/// `ui.inspect`'s lens profile corrections (#92): whether the file has a
/// distortion profile (null while it opens), whether the photo's setting
/// is on, whether the profile is applied (the setting, the file and
/// process 7), and why the checkbox is disabled. `corner_percent` is the
/// profile's correction at the frame's corner and `scale` its fill scale,
/// both null when not applied. `chromatic` is the lateral chromatic
/// aberration profile (#167): whether the file has one (null while it
/// opens) and whether the open source applies it (the setting, the file
/// and process 12). `defringe` is Lens ▸ Defringe (#173).
pub fn lens_report(editor: &crate::Editor) -> Value {
    let edits = editor.edits.borrow();
    let profiles = editor.develop.lens_profiles();
    let source = editor.develop.lens();
    let applied = edits.geometry().lens(source.as_ref()).copied();
    let reason = crate::edits::lens_profile_unavailable(profiles, edits.process_version());
    json!({
        "has_profile": profiles.map(|profiles| profiles.distortion),
        "enabled": edits.profile_corrections(),
        "applied": applied.is_some(),
        "available": reason.is_none(),
        "reason": reason,
        "corner_percent": applied.map(|lens| lens.displacement(1.0) * 100.0),
        "scale": applied.map(|lens| lens.scale()),
        "chromatic": {
            "has_profile": profiles.map(|profiles| profiles.chromatic),
            "applied": editor.develop.corrects_chromatic_aberration(),
        },
        // Lens ▸ Vignetting (#189): whether the photo's process applies it
        // (10), and the gain it adds at the frame's corners, in EV.
        "vignetting": {
            "available": edits.process_version().has_lens_vignetting(),
            "corner_ev": edits.edit_parameters().ok().map(|parameters| {
                let lens = parameters.lens_vignetting;
                if edits.process_version().has_lens_vignetting() && lens.is_active() {
                    lens.amount / 100.0 * image_domain::LensVignetting::CORNER_STOPS
                } else {
                    0.0
                }
            }),
        },
        "defringe": defringe_report(&edits),
    })
}

/// `ui.inspect`'s Lens ▸ Defringe (#173): whether the photo's process has
/// the spatial stage it runs in (6), whether it removes anything, the six
/// controls, the window radius at full size in pixels and the Lens
/// group's summary.
fn defringe_report(edits: &crate::edits::EditController) -> Value {
    let available = image_domain::SpatialLook::for_process(edits.process_version()).is_some();
    let controls = edits
        .edit_parameters()
        .map(|parameters| parameters.defringe)
        .unwrap_or(image_domain::DefringeControls::OFF);
    let kernel = controls.kernel(1.0);
    json!({
        "available": available,
        "applied": available && controls.is_active(),
        "purple": {
            "amount": controls.purple_amount,
            "hue_min": controls.purple_hue_min,
            "hue_max": controls.purple_hue_max,
        },
        "green": {
            "amount": controls.green_amount,
            "hue_min": controls.green_hue_min,
            "hue_max": controls.green_hue_max,
        },
        "radius": kernel.reach(),
        "summary": edits.defringe_summary(),
    })
}

/// `ui.inspect`'s as-shot dynamic range (#174): the RAF's DR setting
/// (null while the photo opens, or for files without one), the baseline
/// exposure the setting implies, whether the photo's process applies it,
/// and the Light section's note. `applied_ev` is what the open source
/// actually adds; 0 for DR 100 %, other files and processes before 8.
pub fn dynamic_range_report(editor: &crate::Editor) -> Value {
    let edits = editor.edits.borrow();
    let dynamic_range = editor.develop.dynamic_range();
    let applied = editor.develop.baseline_exposure();
    let note = crate::edits::dynamic_range_note(dynamic_range, edits.process_version());
    let setting = dynamic_range.map(|dynamic_range| match dynamic_range.mode {
        raw_loader::DynamicRangeMode::Auto => "auto".to_owned(),
        raw_loader::DynamicRangeMode::Manual => "manual".to_owned(),
        raw_loader::DynamicRangeMode::Other(value) => format!("other:{value}"),
    });
    json!({
        "setting": setting,
        "development_percent": dynamic_range.and_then(|dynamic_range| dynamic_range.development),
        "auto_percent": dynamic_range.and_then(|dynamic_range| dynamic_range.auto),
        "percent": dynamic_range.and_then(|dynamic_range| dynamic_range.percent()),
        "baseline_ev": note.as_ref().map_or(0.0, |note| note.baseline_ev),
        "applied": applied.is_some(),
        "applied_ev": applied.map_or(0.0, |baseline| baseline.ev()),
        "note": note.as_ref().map(|note| note.text.clone()),
        "description": note.as_ref().map(|note| note.description.clone()),
    })
}

/// Offscreen frames the channel rendered.
#[derive(Clone, Copy, Debug, Default)]
struct Captures {
    count: u64,
    last: Duration,
    total: Duration,
}

/// A request that answers later.
struct Job {
    kind: JobKind,
    reply: mpsc::Sender<Outcome>,
    started: Instant,
    deadline: Instant,
}

enum JobKind {
    /// Window events still to dispatch, the next one at `next_at`.
    Gesture {
        events: Gesture,
        next_at: Instant,
        result: Value,
    },
    /// Waiting for the app to settle, then answering.
    Settle {
        then: AfterSettle,
        quiet_since: Option<Instant>,
    },
}

enum AfterSettle {
    Inspect,
    Screenshot(PathBuf),
}

enum Answer {
    Now(Value),
    Later(JobKind),
}

/// Whether the app has settled, and what it still waits for.
struct Settling {
    error: Option<String>,
    renderer_started: bool,
    presented: Option<FrameIdentity>,
    waiting: Vec<String>,
}

impl Settling {
    fn settled(&self) -> bool {
        self.waiting.is_empty()
    }
}

/// The channel's UI-thread side.
struct Host {
    this: Weak<Host>,
    app: slint::Weak<AppWindow>,
    editor: Rc<Editor>,
    library: Rc<RefCell<LibraryController>>,
    dir: PathBuf,
    jobs: RefCell<Vec<Job>>,
    timer: slint::Timer,
    captures: Cell<Captures>,
    screenshots: Cell<u32>,
    started: Instant,
}

impl Host {
    fn handle(&self, request: Request) {
        let Request {
            method,
            params,
            timeout,
            reply,
        } = request;
        let Some(app) = self.app.upgrade() else {
            let _ = reply.send(Err("the window is gone".into()));
            return;
        };
        match self.answer(&app, &method, &params) {
            Ok(Answer::Now(result)) => {
                let _ = reply.send(Ok(result));
            }
            Ok(Answer::Later(kind)) => {
                let started = Instant::now();
                self.jobs.borrow_mut().push(Job {
                    kind,
                    reply,
                    started,
                    deadline: started + timeout,
                });
                self.run_jobs();
            }
            Err(error) => {
                let _ = reply.send(Err(error));
            }
        }
    }

    fn answer(&self, app: &AppWindow, method: &str, params: &Value) -> Result<Answer, String> {
        let text = |name: &str| params.get(name).and_then(Value::as_str);
        let fraction = |name: &str| {
            params
                .get(name)
                .and_then(Value::as_f64)
                .map_or(0.5, |value| value as f32)
        };
        match method {
            "control.methods" => {
                let methods: Map<String, Value> = METHODS
                    .iter()
                    .map(|(name, doc)| (name.to_string(), json!(doc)))
                    .collect();
                Ok(Answer::Now(Value::Object(methods)))
            }
            "commands.list" => Ok(Answer::Now(self.editor.commands.describe())),
            "commands.execute" => {
                let id = text("id").ok_or("commands.execute needs an `id`")?;
                let arguments = params.get("params").cloned().unwrap_or_else(|| json!({}));
                self.editor
                    .commands
                    .execute(id, &arguments)
                    .map_err(|error| match error {
                        // Which of Open in Develop's conditions failed, at
                        // the moment of the refusal.
                        crate::commands::CommandError::Disabled(ref command)
                            if command == "library.open" =>
                        {
                            let conditions =
                                crate::commands::library::OpenConditions::of(app, &self.library);
                            let message = format!("{error}: {}", conditions.to_json());
                            eprintln!("control: {message}");
                            message
                        }
                        error => error.to_string(),
                    })?;
                Ok(Answer::Now(json!({ "executed": id })))
            }
            "library.versions.list" => Ok(Answer::Now(crate::commands::versions::list(
                app,
                &self.library.borrow(),
                &self.editor,
                text("photo"),
            )?)),
            action @ ("library.versions.new"
            | "library.versions.open"
            | "library.versions.rename"
            | "library.versions.current"
            | "library.versions.delete"
            | "library.versions.compare") => Ok(Answer::Now(crate::commands::versions::control(
                app,
                &self.library,
                &self.editor,
                action,
                params,
            )?)),
            "ui.widgets" => {
                let (role, contains) = (text("role"), text("contains"));
                let size = app.window().size().to_logical(app.window().scale_factor());
                let widgets: Vec<Value> = widgets::list(app)
                    .iter()
                    .filter(|widget| widgets::matches(widget, role, contains))
                    .map(widgets::Widget::to_json)
                    .collect();
                Ok(Answer::Now(json!({
                    "window": { "width": size.width, "height": size.height },
                    "scale_factor": app.window().scale_factor(),
                    "widgets": widgets,
                    "unlabelled": widgets::unlabelled(app),
                })))
            }
            "ui.modifier" => {
                use slint::platform::{Key, WindowEvent};

                let key = match text("key") {
                    Some("shift") => Key::Shift,
                    _ => return Err("ui.modifier needs `key: shift`".into()),
                };
                let pressed = params
                    .get("pressed")
                    .and_then(Value::as_bool)
                    .ok_or("ui.modifier needs a boolean `pressed`")?;
                let text = key.into();
                let event = if pressed {
                    WindowEvent::KeyPressed { text }
                } else {
                    WindowEvent::KeyReleased { text }
                };
                Ok(Answer::Later(JobKind::Gesture {
                    events: [(Duration::ZERO, event)].into(),
                    next_at: Instant::now(),
                    result: json!({ "key": "shift", "pressed": pressed }),
                }))
            }
            "ui.click" | "ui.hover" | "ui.drag" | "ui.scroll" | "ui.release" => {
                let id = text("id").ok_or_else(|| format!("{method} needs an `id`"))?;
                let widget = widgets::find(app, id)?;
                let from = widget.point(fraction("x"), fraction("y"));
                let button = widgets::button(text("button"))?;
                let events = match method {
                    "ui.click" => {
                        let count = params.get("count").and_then(Value::as_u64).unwrap_or(1);
                        (0..count.clamp(1, 3))
                            .flat_map(|_| widgets::click(from, button))
                            .collect()
                    }
                    "ui.hover" => widgets::hover(from),
                    "ui.release" => {
                        let offset = |name: &str| {
                            params.get(name).and_then(Value::as_f64).unwrap_or(0.0) as f32
                        };
                        let at = slint::LogicalPosition::new(
                            from.x + offset("dx"),
                            from.y + offset("dy"),
                        );
                        widgets::release(at, button)
                    }
                    _ => {
                        let offset = |name: &str| {
                            params
                                .get(name)
                                .and_then(Value::as_f64)
                                .map(|value| value as f32)
                                .ok_or_else(|| format!("{method} needs `{name}`"))
                        };
                        if method == "ui.scroll" {
                            return Ok(Answer::Later(JobKind::Gesture {
                                events: widgets::scroll(from, offset("dx")?, offset("dy")?),
                                next_at: Instant::now(),
                                result: json!({ "id": id, "at": { "x": from.x, "y": from.y } }),
                            }));
                        }
                        let to = slint::LogicalPosition::new(
                            from.x + offset("dx")?,
                            from.y + offset("dy")?,
                        );
                        let mut gesture = widgets::drag(from, to, button);
                        // Held still first (`hold_ms`): a Develop heading
                        // moves its section only after a hold (#382).
                        if let Some(hold) = params.get("hold_ms").and_then(Value::as_u64)
                            && let Some((delay, _)) = gesture.get_mut(2)
                        {
                            *delay += std::time::Duration::from_millis(hold);
                        }
                        if params.get("release").and_then(Value::as_bool) == Some(false) {
                            gesture.pop_back();
                        }
                        gesture
                    }
                };
                Ok(Answer::Later(JobKind::Gesture {
                    events,
                    next_at: Instant::now(),
                    result: json!({ "id": id, "at": { "x": from.x, "y": from.y } }),
                }))
            }
            "ui.inspect" => Ok(Answer::Now(self.inspect(app))),
            "ui.layout" => {
                if let Some(pane) = text("pane") {
                    let mut arguments = json!({ "pane": pane });
                    if let Some(size) = params.get("size") {
                        arguments["size"] = size.clone();
                    }
                    self.editor
                        .commands
                        .execute("view.pane_size", &arguments)
                        .map_err(|error| error.to_string())?;
                }
                Ok(Answer::Now(crate::layout::inspect(app)))
            }
            "ui.settings_shortcut" => Ok(Answer::Now(json!({
                "handled": crate::about::native_menu::settings_shortcut()?,
            }))),
            "ui.about_menu" => {
                crate::about::native_menu::open_about()?;
                Ok(Answer::Now(json!({})))
            }
            "ui.about_screenshot" => {
                let name = file_name(text("name").ok_or("ui.about_screenshot needs a `name`")?)?;
                let path = self.dir.join(name);
                let about = crate::about::window().ok_or("About is not open")?;
                let frame = about
                    .window()
                    .take_snapshot()
                    .map_err(|error| format!("About snapshot failed: {error}"))?;
                write_png(&path, &frame).map_err(|error| format!("{}: {error}", path.display()))?;
                Ok(Answer::Now(json!({
                    "path": path,
                    "width": frame.width(),
                    "height": frame.height(),
                    "about": crate::about::inspect(),
                })))
            }
            "ui.theme" => {
                crate::appearance::set(&self.editor.commands, text("name"), text("accent"))?;
                Ok(Answer::Now(self.appearance(app)))
            }
            "ui.settle" => Ok(Answer::Later(JobKind::Settle {
                then: AfterSettle::Inspect,
                quiet_since: None,
            })),
            "ui.screenshot" => {
                let count = self.screenshots.get() + 1;
                self.screenshots.set(count);
                let name = match text("name") {
                    Some(name) => file_name(name)?,
                    None => format!("screenshot-{count}.png"),
                };
                let path = self.dir.join(name);
                if params.get("settle").and_then(Value::as_bool) == Some(false) {
                    let frame = self.capture(app)?;
                    return self
                        .save(app, &frame, &path, Duration::ZERO)
                        .map(Answer::Now);
                }
                Ok(Answer::Later(JobKind::Settle {
                    then: AfterSettle::Screenshot(path),
                    quiet_since: None,
                }))
            }
            "window.resize" => {
                let length = |name: &str| {
                    params
                        .get(name)
                        .and_then(Value::as_f64)
                        .filter(|value| (1.0..=16384.0).contains(value))
                        .map(|value| value as f32)
                        .ok_or_else(|| format!("window.resize needs `{name}` in logical px"))
                };
                let size = slint::LogicalSize::new(length("width")?, length("height")?);
                app.window().set_size(size);
                Ok(Answer::Now(
                    json!({ "requested": { "width": size.width, "height": size.height } }),
                ))
            }
            "app.quit" => {
                self.library.borrow().trash_idle()?;
                // Answer first, then quit.
                slint::Timer::single_shot(Duration::from_millis(100), || {
                    let _ = slint::quit_event_loop();
                });
                Ok(Answer::Now(json!({})))
            }
            other => Err(format!(
                "unknown method `{other}`; control.methods lists them"
            )),
        }
    }

    /// Advances every waiting request, starting the timer while any wait.
    fn run_jobs(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let current = std::mem::take(&mut *self.jobs.borrow_mut());
        let mut waiting = Vec::new();
        for mut job in current {
            match self.advance(&app, &mut job) {
                Some(outcome) => {
                    let _ = job.reply.send(outcome);
                }
                None => waiting.push(job),
            }
        }
        let mut jobs = self.jobs.borrow_mut();
        waiting.append(&mut jobs);
        *jobs = waiting;
        if jobs.is_empty() {
            self.timer.stop();
        } else if !self.timer.running() {
            let this = self.this.clone();
            self.timer.start(slint::TimerMode::Repeated, TICK, move || {
                if let Some(this) = this.upgrade() {
                    this.run_jobs();
                }
            });
        }
    }

    /// Moves `job` on; its answer once it has one.
    fn advance(&self, app: &AppWindow, job: &mut Job) -> Option<Outcome> {
        let now = Instant::now();
        match &mut job.kind {
            JobKind::Gesture {
                events,
                next_at,
                result,
            } => {
                while now >= *next_at {
                    let Some((_, event)) = events.pop_front() else {
                        break;
                    };
                    // As the window's own key presses do.
                    if matches!(event, slint::platform::WindowEvent::KeyPressed { .. }) {
                        crate::key_focus::reclaim(app);
                    }
                    app.window().dispatch_event(event);
                    if let Some((delay, _)) = events.front() {
                        *next_at = now + *delay;
                    }
                }
                if events.is_empty() {
                    return Some(Ok(result.clone()));
                }
                (now > job.deadline).then(|| Err("the gesture timed out".into()))
            }
            JobKind::Settle { then, quiet_since } => {
                let settling = self.settling(app);
                if let Some(error) = settling.error {
                    return Some(Err(error));
                }
                if now > job.deadline {
                    return Some(Err(format!(
                        "not settled after {} ms: waiting for {}",
                        job.started.elapsed().as_millis(),
                        settling.waiting.join(", ")
                    )));
                }
                if !settling.renderer_started {
                    // The window has not drawn: start the renderer offscreen.
                    if let Err(error) = self.capture(app) {
                        return Some(Err(error));
                    }
                    *quiet_since = None;
                    return None;
                }
                if !settling.settled() {
                    *quiet_since = None;
                    return None;
                }
                let since = *quiet_since.get_or_insert(now);
                if now.duration_since(since) < QUIET {
                    return None;
                }
                // The frame settle: render the settled state, then check
                // nothing moved meanwhile.
                let frame = match self.capture(app) {
                    Ok(frame) => frame,
                    Err(error) => return Some(Err(error)),
                };
                let after = self.settling(app);
                if !after.settled() || after.presented != settling.presented {
                    *quiet_since = None;
                    return None;
                }
                let settle = job.started.elapsed();
                Some(match then {
                    AfterSettle::Inspect => Ok(json!({
                        "settle_ms": inspect::ms(settle),
                        "inspect": self.inspect(app),
                    })),
                    AfterSettle::Screenshot(path) => self.save(app, &frame, path, settle),
                })
            }
        }
    }

    fn render_error(&self, app: &AppWindow) -> Option<String> {
        self.editor.fatal_error.borrow().clone().or_else(|| {
            let in_develop = !app.global::<LibraryState>().get_active();
            (in_develop && app.get_availability_status() == AvailabilityStatus::Unavailable)
                .then(|| app.get_status_label().to_string())
        })
    }

    fn settling(&self, app: &AppWindow) -> Settling {
        let report = self.editor.develop.render_report();
        let in_develop = !app.global::<LibraryState>().get_active();
        let mut waiting = Vec::new();
        let library_idle = self
            .library
            .try_borrow()
            .is_ok_and(|library| library.is_idle());
        if !library_idle {
            waiting.push("the Library (scan or thumbnails)".to_string());
        }
        if app.global::<ExportState>().get_running() {
            waiting.push("the export".to_string());
        }
        if app.global::<crate::SettingsSync>().get_process_rendering() {
            waiting.push("the process update preview".to_string());
        }
        if app.global::<LightroomState>().get_busy() {
            waiting.push("the Lightroom catalog".to_string());
        }
        if crate::migrate::busy(&self.editor) {
            waiting.push("the Lightroom / Camera Raw scan or import".to_string());
        }
        if crate::presets::import_busy(&self.editor) {
            waiting.push("Import Presets… (reading or writing presets)".to_string());
        }
        if self.editor.film_previews.busy() {
            waiting.push("the Film panel's stock previews".to_string());
        }
        // A closing section's rows still show until it is shut (#264).
        if crate::motion::sections_moving(app) {
            waiting.push("the Develop panel's sections to finish moving".to_string());
        }
        if !report.started {
            waiting.push("the renderer to start".to_string());
        } else if in_develop && !report.settled {
            let render = inspect::render(&report, None);
            waiting.push(format!("the develop render ({})", render["status"]));
        }
        Settling {
            error: self.render_error(app),
            renderer_started: report.started,
            presented: report.presented,
            waiting,
        }
    }

    /// Renders the whole window offscreen and reads it back.
    fn capture(&self, app: &AppWindow) -> Result<SharedPixelBuffer<Rgba8Pixel>, String> {
        let started = Instant::now();
        let frame = app
            .window()
            .take_snapshot()
            .map_err(|error| format!("offscreen frame failed: {error}"))?;
        let elapsed = started.elapsed();
        let mut captures = self.captures.get();
        captures.count += 1;
        captures.last = elapsed;
        captures.total += elapsed;
        self.captures.set(captures);
        Ok(frame)
    }

    fn save(
        &self,
        app: &AppWindow,
        frame: &SharedPixelBuffer<Rgba8Pixel>,
        path: &Path,
        settle: Duration,
    ) -> Outcome {
        let started = Instant::now();
        write_png(path, frame).map_err(|error| format!("{}: {error}", path.display()))?;
        Ok(json!({
            "path": path,
            "width": frame.width(),
            "height": frame.height(),
            "scale_factor": app.window().scale_factor(),
            "settle_ms": inspect::ms(settle),
            "capture_ms": inspect::ms(self.captures.get().last),
            "encode_ms": inspect::ms(started.elapsed()),
            "inspect": self.inspect(app),
        }))
    }

    /// The colour theme, the accent and the colour it shows, the theme's
    /// surround and the surround the Develop renderer draws (null before
    /// it starts).
    fn appearance(&self, app: &AppWindow) -> Value {
        let accent = app.global::<crate::Palette>().get_accent();
        json!({
            "theme": crate::appearance::Theme::of(app).name(),
            "accent": crate::appearance::Accent::of(&app.global::<crate::Appearance>()).name(),
            "accent_color": crate::appearance::hex([accent.red(), accent.green(), accent.blue()]),
            "surround": crate::appearance::hex(crate::appearance::surround(app)),
            "renderer_surround": self.editor.develop.letterbox().map(crate::appearance::hex),
            "larger_text": app.global::<crate::Appearance>().get_larger_text(),
        })
    }

    fn inspect(&self, app: &AppWindow) -> Value {
        let in_develop = !app.global::<LibraryState>().get_active();
        let mode = if app.global::<CompareState>().get_active() {
            "compare"
        } else if crate::survey::active(app) {
            "survey"
        } else if crate::loupe::active(app) {
            "loupe"
        } else if in_develop {
            "develop"
        } else {
            "library"
        };
        let mut inspected = json!({
            "mode": mode,
            "file": app.get_file_label().as_str(),
            "version_name": app.get_version_name().as_str(),
            "metadata": app.get_metadata_label().as_str(),
            "status": inspect::status(
                !in_develop,
                &app.global::<LibraryState>().get_status_label(),
                &app.get_status_label(),
            ),
            "message": self.editor.message(),
            "about": crate::about::inspect(),
        });
        inspect::diagnostics::add(&mut inspected, self, app);
        inspect::develop::add(&mut inspected, self, app, in_develop);
        inspect::library::add(&mut inspected, self, app, in_develop);
        inspect::tools::add(&mut inspected, self, app, in_develop);
        inspect::output::add(&mut inspected, app);
        inspect::view_state::add(&mut inspected, self, app);
        inspect::lightroom_state::add(&mut inspected, self, app);
        inspected
    }

    /// Starts the renderer offscreen when the window has not drawn a frame
    /// soon after launch, so the photo develops even while it is hidden.
    fn start_renderer_if_undrawn(&self) {
        let this = self.this.clone();
        slint::Timer::single_shot(FIRST_FRAME_GRACE, move || {
            let Some(this) = this.upgrade() else {
                return;
            };
            let Some(app) = this.app.upgrade() else {
                return;
            };
            if this.editor.develop.render_report().started {
                return;
            }
            eprintln!(
                "control: the window has not drawn a frame (hidden or occluded); rendering offscreen"
            );
            if let Err(error) = this.capture(&app) {
                eprintln!("control: {error}");
            }
        });
    }
}

/// A screenshot name: a plain file name, `.png` added when missing.
fn file_name(name: &str) -> Result<String, String> {
    let valid = !name.is_empty()
        && name.len() <= 100
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if !valid {
        return Err(format!(
            "screenshot name `{name}` must be a plain file name (letters, digits, . - _)"
        ));
    }
    Ok(if name.ends_with(".png") {
        name.to_string()
    } else {
        format!("{name}.png")
    })
}

pub fn write_png(path: &Path, frame: &SharedPixelBuffer<Rgba8Pixel>) -> Result<(), Box<dyn Error>> {
    let file = BufWriter::new(fs::File::create(path)?);
    let mut encoder = png::Encoder::new(file, frame.width(), frame.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(frame.as_bytes())?;
    writer.finish()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_channel_is_opt_in_and_never_starts_in_the_bundle() {
        assert_eq!(requested_dir(None, None, false), Ok(None));
        assert_eq!(requested_dir(None, Some("".into()), false), Ok(None));
        assert_eq!(
            requested_dir(None, Some("/tmp/a".into()), false),
            Ok(Some(PathBuf::from("/tmp/a")))
        );
        assert_eq!(
            requested_dir(Some("/tmp/b".into()), Some("/tmp/a".into()), false),
            Ok(Some(PathBuf::from("/tmp/b")))
        );
        assert_eq!(requested_dir(None, Some("/tmp/a".into()), true), Ok(None));
        assert!(requested_dir(Some("/tmp/b".into()), None, true).is_err());
    }

    #[test]
    fn screenshots_stay_in_the_control_directory() {
        assert_eq!(file_name("exposure").as_deref(), Ok("exposure.png"));
        assert_eq!(file_name("a-1_b.png").as_deref(), Ok("a-1_b.png"));
        for name in ["", "../x", "a/b", ".hidden", "a b"] {
            assert!(file_name(name).is_err(), "{name}");
        }
    }

    #[test]
    fn tokens_are_128_random_bits_in_hex() {
        let (a, b) = (token(), token());
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }
}
