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

pub(crate) mod inspect;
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
use slint::{ComponentHandle, Model, Rgba8Pixel, SharedPixelBuffer};

use crate::library::LibraryController;
use crate::{
    AppWindow, AvailabilityStatus, CompareState, CropState, Editor, ExportState, LibraryState,
    LightroomState, RulerState, window_chrome,
};
use server::{Outcome, Request};
use widgets::Gesture;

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

/// Every method, for `control.methods`.
pub const METHODS: &[(&str, &str)] = &[
    ("control.methods", "This list."),
    (
        "commands.list",
        "Every command (#32): id, label, menu, keys, params, enabled.",
    ),
    (
        "commands.execute",
        "{id, params?}: runs a command as its menu item or key would.",
    ),
    (
        "ui.widgets",
        "{role?, contains?, window?}: widgets with a semantic id, role, label, value and rect (logical px); `unlabelled` lists main-window interactive elements without a role or label. window: settings selects the Settings window.",
    ),
    (
        "ui.click",
        "{id, button?, x?, y?, count?}: presses and releases at a widget, count times (2 double-clicks); x, y are fractions of its rect (default 0.5).",
    ),
    ("ui.hover", "{id, x?, y?}: moves the pointer over a widget."),
    (
        "ui.drag",
        "{id, dx, dy, button?, x?, y?, release?}: drags from a widget by dx, dy logical px; with release false the button stays down, for a screenshot mid-drag, until ui.release.",
    ),
    (
        "ui.release",
        "{id, dx?, dy?, button?, x?, y?}: lets go of the button at a widget point, offset by dx, dy logical px, ending a held ui.drag.",
    ),
    (
        "ui.scroll",
        "{id, dx, dy, x?, y?}: scrolls over a widget by dx, dy logical px in a few steps, as a two-finger trackpad drag does.",
    ),
    (
        "ui.inspect",
        "Mode, photo, controls, Library and culling, the survey (photos, active photo, tile rects), export, render status and timings, queues, caches, frames, GPU, process memory, open files and window state.",
    ),
    (
        "ui.settle",
        "{timeout_ms?}: waits until the Library is idle, no export runs, the Develop panel's sections have finished opening or closing and the open photo's newest frame is settled, then renders a frame; returns settle_ms and ui.inspect.",
    ),
    (
        "ui.screenshot",
        "{name?, settle?, timeout_ms?, window?}: settles (unless settle is false), renders the window in-process and saves DIR/name.png. window: settings captures Settings immediately.",
    ),
    (
        "ui.settings_shortcut",
        "Sends Cmd-, through the macOS native menu; returns whether its key equivalent was handled.",
    ),
    (
        "ui.theme",
        "{name?}: shows the app in a colour theme, graphite or warm, as Settings window’s Appearance section does (the command `appearance.theme`); returns the active theme and surround.",
    ),
    (
        "ui.layout",
        "{pane?, size?}: sets the view's side panel width or filmstrip height in logical px, as dragging its splitter does (the command `view.pane_size`; without size, its default); returns ui.inspect's layout, whose panes have each size and its bounds (#160).",
    ),
    (
        "window.resize",
        "{width, height}: asks for this window size in logical px; the window system applies it (and may shrink it) shortly after, as `ui.inspect`'s `window` shows.",
    ),
    ("app.quit", "Quits the app."),
];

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
pub(crate) fn lens_report(editor: &crate::Editor) -> Value {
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
pub(crate) fn dynamic_range_report(editor: &crate::Editor) -> Value {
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
                    .map_err(|error| error.to_string())?;
                Ok(Answer::Now(json!({ "executed": id })))
            }
            "ui.widgets" => {
                let (role, contains) = (text("role"), text("contains"));
                if text("window") == Some("settings") {
                    return crate::preferences::with_window(|window| {
                        let widgets: Vec<Value> = widgets::list(window)
                            .iter()
                            .filter(|widget| widgets::matches(widget, role, contains))
                            .map(widgets::Widget::to_json)
                            .collect();
                        Answer::Now(json!({ "widgets": widgets }))
                    })
                    .ok_or_else(|| "Settings is not open".into());
                }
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
                "handled": crate::preferences::native_menu::shortcut()?,
            }))),
            "ui.theme" => {
                if let Some(name) = text("name") {
                    self.editor
                        .commands
                        .execute("appearance.theme", &json!({ "name": name }))
                        .map_err(|error| error.to_string())?;
                }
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
                if text("window") == Some("settings") {
                    let frame =
                        crate::preferences::with_window(|window| window.window().take_snapshot())
                            .ok_or("Settings is not open")?
                            .map_err(|error| error.to_string())?;
                    return self
                        .save(app, &frame, &path, Duration::ZERO)
                        .map(Answer::Now);
                }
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
        if app.global::<LightroomState>().get_busy() {
            waiting.push("the Lightroom catalog".to_string());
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

    /// The colour theme, its surround and the surround the Develop
    /// renderer draws (null before it starts).
    fn appearance(&self, app: &AppWindow) -> Value {
        json!({
            "theme": crate::appearance::Theme::of(app).name(),
            "surround": crate::appearance::hex(crate::appearance::surround(app)),
            "renderer_surround": self.editor.develop.letterbox().map(crate::appearance::hex),
            "larger_text": app.global::<crate::Appearance>().get_larger_text(),
        })
    }

    fn inspect(&self, app: &AppWindow) -> Value {
        let report = self.editor.develop.render_report();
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
        let controls: Map<String, Value> = self
            .editor
            .controls
            .iter()
            .map(|row| (row.id.to_string(), json!(row.value)))
            .collect();
        // The photo culling applies to: the open one in Develop, else the
        // grid's selection.
        let active = if in_develop {
            self.editor.edits.borrow().photo_id().cloned()
        } else {
            None
        };
        let library_state = app.global::<LibraryState>();
        let library = self.library.try_borrow().ok().map(|library| {
            let photo = active.as_ref().or(library.selected_id());
            let volumes = library.volumes_report();
            let current = photo.and_then(|photo| library.photo(photo));
            let mut report = json!({
                "photos": library.photos().len(),
                "shown": library.shown_count(),
                "filter": inspect::filter(library.filter(), library.availability_filter()),
                "status": library_state.get_status_label().as_str(),
                "selected": library.selected_index(),
                "selection": library.selection_ids().len(),
                "culling": photo
                    .and_then(|photo| library.culling_of(photo))
                    .map(|culling| inspect::culling(&culling)),
                "idle": library.is_idle(),
                "first_thumbnail_ms": library.first_thumbnail_latency().map(inspect::ms),
                // Whether that photo shows ● (#228).
                "in_target": photo.is_some_and(|photo| library.in_target(photo)),
                // The catalog's volumes (#227), the open folder's, the
                // content-probe question waiting for an answer, and how
                // many of the folder's photos are online, offline and
                // missing.
                "volumes": volumes["volumes"],
                "folder_volume": volumes["folder_volume"],
                "volume_question": volumes["question"],
                "availability": volumes["availability"],
                // The current photo's availability and volume.
                "current": current.map(|photo| json!({
                    "file": photo.file_name,
                    "availability": photo.availability.as_str(),
                    // An unsupported file's picture (#282).
                    "index_state": format!("{:?}", photo.index_state).to_lowercase(),
                    "thumbnail": photo.thumbnail.as_ref().map(|entry| format!("{}x{}", entry.width, entry.height)),
                    // What its tile shows: developed even unedited without an
                    // embedded preview (#291), and whether it is on screen.
                    "tile": inspect_tile(library.tile_look(photo)),
                    "volume": photo.volume.value(),
                    // What it shows while away (#227 step 3).
                    "offline_shows": library.offline_shows(photo).map(|shows| shows.kind()),
                    "stored_preview": library.stored_preview(&photo.id).map(|stale| {
                        if stale { "stale" } else { "current" }
                    }),
                })),
            });
            // The source, the sidebar, the target and the collections
            // (#228).
            if let (Some(report), Value::Object(collections)) =
                (report.as_object_mut(), library.inspect_collections())
            {
                report.extend(collections);
            }
            // FOLDERS' volumes and folders and the background walks
            // (#227).
            if let (Some(report), Value::Object(folders)) =
                (report.as_object_mut(), library.inspect_folders())
            {
                report.extend(folders);
            }
            // Offline previews: the pass, the budget and each volume's
            // policy, rules, usage and the cost of each choice (#227).
            report["offline_previews"] = library.previews_report();
            // The open photo's chip and notice, the candidate's chip and
            // Offline Previews… as shown (#227 step 3).
            report["offline_view"] = library.offline_view_report(app);
            // Missing Photos, the detected moves and the relink sheet
            // (#227 step 4).
            if let (Some(report), Value::Object(relink)) =
                (report.as_object_mut(), library.inspect_relink())
            {
                report.extend(relink);
            }
            // File ▸ Import Photos…'s sheet, the running import and
            // Previous Import (#305).
            report["import"] = library.inspect_import();
            // Delete Rejected Photos… and Remove Photo…'s dialog (#316).
            report["remove_photos"] = library.inspect_removal();
            report["sidebar"]["shown"] = json!(library_state.get_sidebar_shown());
            report["sidebar"]["width"] = json!(app.get_library_sidebar_width());
            report
        });
        let process_version = if in_develop {
            (self.editor.photo().is_some())
                .then(|| self.editor.edits.borrow().process_version().number())
        } else {
            self.library.try_borrow().ok().and_then(|library| {
                library
                    .selected_id()
                    .map(|photo| library.process_of(photo).number())
            })
        };
        let info = self
            .library
            .try_borrow()
            .ok()
            .and_then(|library| library.info_report());
        let export = app.global::<ExportState>();
        let compare = app.global::<CompareState>();
        let crop = app.global::<CropState>();
        let ruler = app.global::<RulerState>();
        let error = self.render_error(app);
        let mut render = inspect::render(&report, error.as_deref());
        // The banner's few words (#109), e.g. "file truncated".
        let reason = app.get_unavailable_reason();
        render["reason"] =
            json!((error.is_some() && !reason.is_empty()).then_some(reason.as_str()));
        let captures = self.captures.get();
        let window = app.window();
        let size = window.size();
        let visibility = window_chrome::visibility(app);
        // Output sharpening (#300): `off` or `screen`, the level, and the
        // values the Custom sliders show (the level's unless Custom).
        let sharpen_level = ["low", "standard", "high", "custom"]
            .get(usize::try_from(export.get_sharpen_level()).unwrap_or(1))
            .copied()
            .unwrap_or("standard");
        let sharpen = json!({
            "for": if export.get_sharpen_mode() == 1 { "screen" } else { "off" },
            "level": sharpen_level,
            "amount": export.get_sharpen_amount(),
            "radius": f64::from((export.get_sharpen_radius() * 10.0).round()) / 10.0,
            "threshold": export.get_sharpen_threshold(),
        });
        // The export dialog (#62, #298), apart to keep `json!` shallow.
        let export_state = json!({
            "dialog_open": export.get_dialog_open(),
            "folder": export.get_folder().as_str(),
            "problem": export.get_problem().as_str(),
            // A folder Export creates (#298).
            "folder_note": export.get_folder_note().as_str(),
            // The file-name template and the first photo's path (#298).
            "template": export.get_template().as_str(),
            "example": export.get_example().as_str(),
            // Export profiles (#298): File > Export with's names, the
            // dialog's choice (null for none) and whether its fields
            // still match it.
            "profiles": export.get_profile_names().iter().map(|name| name.to_string()).collect::<Vec<_>>(),
            "profile": usize::try_from(export.get_profile_index() - 1)
                .ok()
                .and_then(|index| export.get_profile_names().row_data(index))
                .map(|name| name.to_string()),
            "profile_modified": export.get_profile_modified(),
            "profile_note": export.get_profile_note().as_str(),
            // The chosen profile's size, quality and sharpening (#300).
            "profile_summary": export.get_profile_summary().as_str(),
            "sharpen": sharpen,
            // The Keywords choice (#228): `hierarchy` or `leaves`.
            "keywords": crate::export::keyword_choice(export.get_keywords_mode()).as_str(),
            // Photos left out, e.g. offline originals (#227 step 3).
            "note": export.get_note().as_str(),
            "running": export.get_running(),
            "progress": export.get_progress(),
            "status": export.get_status_visible().then(|| export.get_progress_label().to_string()),
        });
        let mut inspected = json!({
            "mode": mode,
            "file": app.get_file_label().as_str(),
            "metadata": app.get_metadata_label().as_str(),
            "status": inspect::status(
                !in_develop,
                &library_state.get_status_label(),
                &app.get_status_label(),
            ),
            "controls_enabled": app.get_controls_enabled(),
            // The process version (#140) of the photo open in Develop, or
            // of the grid's current photo.
            "process_version": process_version,
            "latest_process": develop_settings::ProcessVersion::LATEST.number(),
            "controls": controls,
            // Black & white (#130): on or off, and the filter preset its
            // mix matches ("custom" for none). The mix is in `controls`.
            "black_white": in_develop.then(|| {
                let edits = self.editor.edits.borrow();
                json!({
                    "enabled": edits.black_white_enabled(),
                    "filter": edits
                        .black_white_filter()
                        .map_or("custom", develop_settings::BlackWhiteFilter::id),
                })
            }),
            // The photo's LUT (#81): id, name, strength, input and whether
            // its file is missing; null for none.
            "lut": in_develop.then(|| crate::lut::inspect(self.editor.edits.borrow().lut())),
            // The catalog's imported LUTs: id, name, guessed input, present.
            "luts": self.editor.luts.borrow().inspect(),
            // The lens profile corrections (#92).
            "lens": in_develop.then(|| lens_report(&self.editor)),
            "dynamic_range": in_develop.then(|| dynamic_range_report(&self.editor)),
            // The viewport's sharpening preview (#127): off, mask or detail.
            "detail_preview": crate::develop::detail_preview_name(
                self.editor.develop.detail_preview(),
            ),
            // The Develop panel's histogram of the frame on screen and the
            // clipping overlay (#144).
            "histogram": crate::develop::histogram::report(
                self.editor.develop.histogram().as_ref(),
            ),
            "clipping": {
                "highlights": self.editor.develop.clipping().highlights,
                "shadows": self.editor.develop.clipping().shadows,
                "shown": {
                    "highlights": self.editor.develop.shown_clipping().highlights,
                    "shadows": self.editor.develop.shown_clipping().shadows,
                },
            },
            // The Edit menu's undo and redo titles for Develop's photo.
            "history": {
                "undo": app.get_undo_label().as_str(),
                "redo": app.get_redo_label().as_str(),
            },
            "library": library,
            // The survey (#132): its photos, the active one and each
            // tile's cell and photo rectangles (stage logical px).
            "survey": self
                .library
                .try_borrow()
                .ok()
                .and_then(|library| library.survey_report()),
            // Resident and peak resident bytes, where the platform says.
            "memory": crate::memory::report(),
            // Descriptors open, the soft limit (raised at launch) and the
            // budget (#180).
            "open_files": crate::open_files::report(),
            // The colour theme (Settings window’s Appearance section, #94).
            "appearance": self.appearance(app),
            // The view, which of its panels show (#106) and their sizes
            // (#160).
            "layout": crate::layout::inspect(app),
            "compare": compare.get_active().then(|| json!({
                "select": compare.get_select_name().as_str(),
                "candidate": compare.get_candidate_name().as_str(),
                "active_pane": compare.get_active_pane(),
                "linked": compare.get_linked(),
                "candidate_ready": compare.get_candidate_ready(),
                "candidate_unavailable": (compare.get_candidate_availability()
                    == AvailabilityStatus::Unavailable)
                    .then(|| json!({
                        "error": compare.get_candidate_status().as_str(),
                        "reason": compare.get_candidate_reason().as_str(),
                    })),
            })),
            // The crop tool while it is open, its straighten ruler (#120),
            // guided perspective (#129) and its view's zoom and fit (#142).
            "crop": crop.get_active().then(|| json!({
                "preset": crop.get_preset().as_str(),
                "portrait": crop.get_portrait(),
                "locked": crop.get_locked(),
                "overlay": crop.get_overlay().as_str(),
                "custom_open": crop.get_custom_open(),
                "straighten": crop.get_straighten(),
                "changed": crop.get_changed(),
                // The crop on screen (physical viewport pixels) and what
                // the pointer is over there (#186).
                "rect": [crop.get_x0(), crop.get_y0(), crop.get_x1(), crop.get_y1()],
                "cursor": crop.get_cursor().as_str(),
                "ruler": ruler.get_active(),
                "ruler_drawing": ruler.get_drawing(),
                "guided": self.editor.inspect_guides(),
                "view": self.editor.inspect_crop_view(),
            })),
            // The open photo's healed and cloned spots (#131), live, in the
            // stored (sensor) frame: fractions of its width and height, the
            // radius a fraction of its long side.
            "spots": in_develop.then(|| {
                crate::spots::inspect_spots(
                    self.editor.edits.borrow().spots(),
                    self.editor.develop.framing(),
                )
            }),
            // The spot tool while it is open: its selection, brush,
            // visualise mode and the spots on screen.
            "spot_tool": self.editor.inspect_spot_tool(),
            // The open photo's guided-perspective guides kept with its
            // committed edit (#136), as shot (fractions of the frame before
            // the user's turns and flip), and the values they solve from.
            "guides": in_develop.then(|| {
                let edits = self.editor.edits.borrow();
                let kept = &edits.document().committed().guides;
                let base = kept.base();
                json!({
                    "guides": crate::guides::inspect_kept(kept.guides()),
                    "base": {
                        "vertical": base.vertical,
                        "horizontal": base.horizontal,
                        "straighten": base.straighten_degrees,
                    },
                })
            }),
            // The open photo's framing at its developed size (#121): what
            // an export at the original size measures.
            "framing": in_develop
                .then(|| self.editor.develop.crop_source())
                .flatten()
                .map(|(stored, exif, default_crop)| {
                    let geometry = self.editor.edits.borrow().geometry();
                    inspect::framing(&develop_pyramid::Framing::with_lens(
                        stored,
                        exif,
                        geometry,
                        default_crop,
                        self.editor.develop.lens(),
                    ))
                }),
            "export": export_state,
            // Each pane's view: zoom, and the centre as a fraction of
            // the framed image (comparable across photos).
            "views": self.editor.develop.view_states().map(|view| view.map(inspect::view)),
            // How long zooms glide (#71); zero under Reduce Motion.
            "motion": {
                "zoom_ease_ms": inspect::ms(crate::motion::zoom_ease(app)),
                "reduced": crate::motion::reduced(),
            },
            "render": render,
            "frames": {
                "rendered": inspect::frames(&report.frames),
                "window": report.frames.count.saturating_sub(captures.count),
                "offscreen": captures.count,
                "offscreen_last_ms": inspect::ms(captures.last),
                "offscreen_total_ms": inspect::ms(captures.total),
            },
            "window": {
                "width": size.width,
                "height": size.height,
                "scale_factor": window.scale_factor(),
                "visible": visibility.map(|v| v.visible),
                "on_active_space": visibility.map(|v| v.on_active_space),
                "app_active": visibility.map(|v| v.app_active),
            },
            "uptime_ms": inspect::ms(self.started.elapsed()),
        });
        // The photo's camera profile (#254): name, file hash and whether it
        // is missing for the photo's camera, null for none; and the profiles
        // installed for its camera (name, file), null until it is open or
        // while the folders are read. Outside `json!`, which nests too deep.
        let camera = in_develop
            .then(|| self.editor.develop.camera_model())
            .flatten();
        inspected["profile"] = if in_develop {
            crate::camera_profile::inspect(self.editor.edits.borrow().profile(), camera.as_deref())
        } else {
            serde_json::Value::Null
        };
        // Process 14's DNG rendering (#284): whether the open photo's
        // ProfileGainTableMap applies, the profile its DNG embeds (used
        // unless a profile or *None* is chosen, #293) and the Profile
        // section's summary (the embedded profile's while it binds); null
        // until it is open.
        let profile_summary = app.global::<crate::ProfileState>().get_summary();
        inspected["dng_rendering"] = in_develop
            .then(|| self.editor.develop.dng_rendering())
            .flatten()
            .map_or(Value::Null, |(gain_map, embedded)| {
                json!({
                    "gain_map": gain_map,
                    "embedded_profile": embedded,
                    "profile_summary": profile_summary.as_str(),
                })
            });
        inspected["camera_profiles"] = if in_develop {
            crate::camera_profile::inspect_installed(camera.as_deref())
        } else {
            serde_json::Value::Null
        };
        // The Colour Mixer (#249): the view (a band, or a channel across
        // the bands), the target tool, and the bands and Calibration
        // primaries changed. The sliders are in `controls`.
        inspected["color_mixer"] = json!(in_develop.then(|| self.editor.inspect_mixer()));
        // Colour Grading (#267): the range shown and the ranges changed.
        inspected["color_grading"] = json!(in_develop.then(|| self.editor.inspect_grading()));
        // The grid's current photo's metadata as the Info panel shows it
        // (#191), with the stored details; null with no photo. Outside
        // `json!`, which is at its recursion limit.
        inspected["info"] = info.unwrap_or(Value::Null);
        inspected["lightroom"] = inspect::lightroom(&app.global::<LightroomState>());
        inspected["lightroom"]["thumbnails"] = inspect::lightroom_thumbnails(
            self.library
                .try_borrow()
                .ok()
                .and_then(|library| library.lightroom_thumbnail_progress()),
        );
        inspected["lightroom"]["delta_e"] = inspect::lightroom_delta_e(
            self.library
                .try_borrow()
                .ok()
                .and_then(|library| library.lightroom_delta_e_progress()),
        );
        // Lightroom's preview beside our develop (#185): shown, the
        // source (extracted or the cache), its size, level and profile.
        inspected["reference"] = self
            .library
            .try_borrow()
            .map_or(Value::Null, |library| library.reference_report());
        // The develop presets (#188): folders, presets, the last applied,
        // and the Develop panel's Presets section (`panel`).
        inspected["presets"] = crate::presets::inspect(app, &self.editor);
        // The Help menu (#255): the guide's pages, the bundled pwl, the
        // Command Line Tool dialog and the last page opened; and the
        // problem banner's message, or null.
        inspected["help"] = crate::help::inspect(app);
        inspected["settings"] = crate::preferences::inspect();
        // The info overlay (#317): the mode (off, info1, info2), whether it
        // shows, its lines, both sets' templates and lines, and the values.
        inspected["info_overlay"] = crate::info_overlay::inspect(app);
        inspected["problem"] = crate::help::inspect_problem(app);
        // The Tone Curve (#248): the shown channel, the target tool, the
        // edited channels, splits and stored points; null outside Develop.
        // The parametric amounts are in `controls`.
        inspected["tone_curve"] = if in_develop {
            crate::tone_curve::inspect(app, &self.editor.edits.borrow())
        } else {
            Value::Null
        };
        // The open photo's masked local adjustments (#198), live, in the
        // as-shot frame: fractions of its width and height, radii
        // fractions of its long side; null outside Develop.
        inspected["masks"] = if in_develop {
            crate::masks::inspect_masks(self.editor.edits.borrow().masks()).into()
        } else {
            Value::Null
        };
        // The Masks tool while it is open (#198): its selection, armed
        // shape, drag, overlay and the marks on screen.
        inspected["mask_tool"] = self.editor.inspect_mask_tool().unwrap_or(Value::Null);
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

pub(crate) fn write_png(
    path: &Path,
    frame: &SharedPixelBuffer<Rgba8Pixel>,
) -> Result<(), Box<dyn Error>> {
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

/// A tile's look and whether it is on screen (#291).
fn inspect_tile((look, shown): (Option<&str>, bool)) -> Value {
    json!({ "look": look, "shown": shown })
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
