//! File ▸ Import from Lightroom / Camera Raw… (#368): finds camera
//! profiles, develop presets, curves and local adjustment presets in
//! Adobe's usual user folders (or a folder chosen, such as a backup), shows
//! what was found by kind with why anything is skipped, and copies what is
//! ticked into the app's own stores; local adjustment presets become mask
//! presets (#417), and the review names the adjustments they lose. Nothing is written until `migrate.import`, and a second run
//! imports nothing new.
//!
//! The scan and the import run on a thread of their own, so the window
//! stays responsive with a folder of hundreds of profiles: the review shows
//! how far they are, and Cancel stops them before the next file.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use preset_import::migrate::{self, Imported, Kind, Scan, Selection, Stores};
use serde_json::{Value, json};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::commands::{CommandSpec, ParamKind, ParamSpec, Params};
use crate::{AppWindow, Editor, MigrateRow, MigrateState};

/// How often a running scan or import reports how far it is.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

/// What the worker thread sends back.
enum Message {
    Progress(String),
    Scanned(Scan),
    Imported(Imported),
}

/// A scan or import running on its thread. Dropping it (closing or
/// replacing the review) stops the thread before its next file.
#[derive(Debug)]
struct Job {
    messages: Receiver<Message>,
    stop: Arc<AtomicBool>,
    importing: bool,
    progress: String,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

thread_local! {
    /// The window and editor, for the worker's wake-up on the UI thread.
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

/// Asks the UI thread to take the worker's messages.
fn wake() {
    let _ = slint::invoke_from_event_loop(|| {
        if let Some((app, editor)) = UI.with(|ui| ui.borrow().as_ref().and_then(Ui::live)) {
            pump(&app, &editor, false);
        }
    });
}

// Hooks for the UI checks, built only with the `check-hooks` feature,
// which only the checks turn on: the app never has them.

/// Makes the next worker panic before it starts its work.
#[cfg(feature = "check-hooks")]
pub static PANIC_NEXT_WORKER: AtomicBool = AtomicBool::new(false);
/// While set, a worker waits before each file (and before it looks at
/// the stop flag), so a check can act while it is mid-way.
#[cfg(feature = "check-hooks")]
pub static HOLD_WORKERS: AtomicBool = AtomicBool::new(false);
/// How many workers have ended and asked for a wake-up.
#[cfg(feature = "check-hooks")]
pub static WORKERS_ENDED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The worker's end of the channel. Dropped when the worker ends, however
/// it ends (a panic too), it lets go of the channel and then wakes the UI
/// thread, so the review always learns the worker is gone.
struct WorkerEnd(Option<Sender<Message>>);

impl WorkerEnd {
    fn send(&self, message: Message) {
        if let Some(sender) = &self.0 {
            let _ = sender.send(message);
        }
    }
}

impl Drop for WorkerEnd {
    fn drop(&mut self) {
        self.0.take();
        #[cfg(feature = "check-hooks")]
        WORKERS_ENDED.fetch_add(1, Ordering::AcqRel);
        wake();
    }
}

/// Starts `work` on its thread with a progress callback that reports at
/// most every [`PROGRESS_EVERY`] and says whether to go on.
fn start(
    importing: bool,
    label: &'static str,
    work: impl FnOnce(&mut dyn FnMut(usize, usize) -> bool) -> Message + Send + 'static,
) -> Result<Job, String> {
    let (sender, messages): (Sender<Message>, _) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = Arc::clone(&stop);
    std::thread::Builder::new()
        .name("migrate".to_owned())
        .spawn(move || {
            let end = WorkerEnd(Some(sender));
            #[cfg(feature = "check-hooks")]
            if PANIC_NEXT_WORKER.swap(false, Ordering::AcqRel) {
                panic!("migrate: a panic asked for by a check");
            }
            let mut last: Option<Instant> = None;
            let mut progress = |done: usize, total: usize| {
                #[cfg(feature = "check-hooks")]
                while HOLD_WORKERS.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                if stopped.load(Ordering::Acquire) {
                    return false;
                }
                if last.is_none_or(|last| last.elapsed() >= PROGRESS_EVERY) {
                    last = Some(Instant::now());
                    end.send(Message::Progress(format!("{label} {done} of {total}…")));
                    wake();
                }
                true
            };
            let message = work(&mut progress);
            end.send(message);
        })
        .map_err(|error| format!("cannot start the {label}: {error}"))?;
    Ok(Job {
        messages,
        stop,
        importing,
        progress: format!("{label}…"),
    })
}

/// Takes the worker's messages: progress updates the review, a finished
/// scan fills it, a finished import closes it. With `block`, waits until
/// the job is done (tests, which have no event loop to wake).
pub fn pump(app: &AppWindow, editor: &Editor, block: bool) {
    loop {
        let message = {
            let review = editor.migrate.borrow();
            let Some(job) = review.as_ref().and_then(|review| review.job.as_ref()) else {
                break;
            };
            if block {
                job.messages.recv().map_err(|_| TryRecvError::Disconnected)
            } else {
                job.messages.try_recv()
            }
        };
        match message {
            Ok(Message::Progress(text)) => {
                if let Some(job) = editor
                    .migrate
                    .borrow_mut()
                    .as_mut()
                    .and_then(|review| review.job.as_mut())
                {
                    job.progress = text;
                }
            }
            Ok(Message::Scanned(scan)) => {
                if let Some(review) = editor.migrate.borrow_mut().as_mut() {
                    review.scan = scan;
                    review.job = None;
                }
            }
            Ok(Message::Imported(imported)) => {
                editor.migrate.borrow_mut().take();
                refresh_stores(app, editor);
                report(app, &imported);
            }
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => {
                let importing = editor
                    .migrate
                    .borrow_mut()
                    .take()
                    .and_then(|review| review.job)
                    .is_some_and(|job| job.importing);
                let text = if importing {
                    refresh_stores(app, editor);
                    "The import stopped unexpectedly; what was copied stays."
                } else {
                    "Looking for Lightroom and Camera Raw files stopped unexpectedly."
                };
                eprintln!("migrate: {text}");
                app.set_status_label(text.into());
            }
        }
    }
    publish(app, editor);
}

/// Whether a scan or import is running.
pub fn busy(editor: &Editor) -> bool {
    editor
        .migrate
        .try_borrow()
        .is_ok_and(|review| review.as_ref().is_some_and(|review| review.job.is_some()))
}

/// The review while it is open.
#[derive(Debug)]
pub struct Review {
    scan: Scan,
    selection: Selection,
    /// The scan or import running, if any.
    job: Option<Job>,
    /// Cancelled during an import: the dialog is gone, but the review stays
    /// (busy) until the worker has stopped and said what it copied.
    closed: bool,
}

impl Review {
    fn checked(&self, kind: Kind) -> bool {
        self.selection.ticks(kind)
    }

    /// Why a kind is skipped, or for local adjustment presets where they
    /// go and the adjustments PWL's masks lack.
    fn reason(&self, kind: Kind) -> String {
        match kind {
            Kind::Other => "skipped: not a profile or preset".to_owned(),
            Kind::LocalAdjustment => {
                let lost = self.scan.masks_not_carried();
                if lost.is_empty() {
                    "as mask presets".to_owned()
                } else {
                    format!("as mask presets; not carried: {lost}")
                }
            }
            _ => kind.skip_reason().to_owned(),
        }
    }

    /// The kinds found, in order, each with its counts.
    fn kinds(&self) -> Vec<(Kind, usize, usize)> {
        Kind::ALL
            .into_iter()
            .map(|kind| {
                let (total, new) = self.scan.count(kind);
                (kind, total, new)
            })
            .filter(|(_, total, _)| *total > 0)
            .collect()
    }

    /// How many new files the ticked kinds import.
    fn to_import(&self) -> usize {
        self.kinds()
            .into_iter()
            .filter(|(kind, _, _)| kind.importable() && self.checked(*kind))
            .map(|(_, _, new)| new)
            .sum()
    }

    fn problem(&self) -> String {
        if let Some(job) = &self.job {
            job.progress.clone()
        } else if self.scan.found.is_empty() {
            "Nothing found: no profiles, presets, curves or local adjustment presets.".to_owned()
        } else if !self.scan.has_new() {
            "Nothing new to import: everything found is already here or skipped.".to_owned()
        } else if self.to_import() == 0 {
            "Tick something to import.".to_owned()
        } else {
            String::new()
        }
    }

    fn sources(&self) -> String {
        if self.scan.sources.is_empty() {
            return "No Lightroom or Camera Raw folders were found.".to_owned();
        }
        let list: Vec<String> = self
            .scan
            .sources
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        format!("Looked in {}", list.join(", "))
    }

    fn count_text(total: usize, new: usize, importable: bool) -> String {
        if importable {
            format!("{total} found, {new} new")
        } else {
            format!("{total} found")
        }
    }

    fn rows(&self) -> Vec<MigrateRow> {
        self.kinds()
            .into_iter()
            .map(|(kind, total, new)| MigrateRow {
                id: kind.id().into(),
                label: kind.label().into(),
                count: Self::count_text(total, new, kind.importable()).into(),
                reason: self.reason(kind).into(),
                importable: kind.importable(),
                checked: self.checked(kind),
            })
            .collect()
    }

    fn inspect(&self) -> Value {
        json!({
            "sources": self.scan.sources.iter().map(|path| path.display().to_string()).collect::<Vec<_>>(),
            "kinds": self.kinds().into_iter().map(|(kind, total, new)| json!({
                "id": kind.id(),
                "label": kind.label(),
                "found": total,
                "new": new,
                "importable": kind.importable(),
                "checked": self.checked(kind),
                "reason": self.reason(kind),
            })).collect::<Vec<_>>(),
            "masks": self.scan.masks.iter().map(|planned| json!({
                "path": planned.source.display().to_string(),
                "group": planned.group,
                "name": planned.read.preset.name(),
                "not_carried": planned.read.missing,
                "already": planned.already,
            })).collect::<Vec<_>>(),
            "files": self.scan.found.iter().map(|found| json!({
                "path": found.path.display().to_string(),
                "kind": found.kind.id(),
                "detail": found.detail,
                "already": found.already,
            })).collect::<Vec<_>>(),
            "truncated": self.scan.truncated,
            "to_import": self.to_import(),
            "problem": self.problem(),
            "busy": self.job.as_ref().map(|job| job.progress.clone()),
        })
    }
}

/// What `ui.inspect` shows of the review.
pub fn inspect(editor: &Editor) -> Value {
    editor
        .migrate
        .borrow()
        .as_ref()
        .map_or(Value::Null, |review| {
            if review.closed {
                json!({ "stopping": true, "busy": review.job.as_ref().map(|job| job.progress.clone()) })
            } else {
                review.inspect()
            }
        })
}

/// Shows the review (or closes it, without one).
pub fn publish(app: &AppWindow, editor: &Editor) {
    let state = app.global::<MigrateState>();
    let review = editor.migrate.borrow();
    let Some(review) = review.as_ref().filter(|review| !review.closed) else {
        if state.get_open() {
            state.set_open(false);
            app.invoke_focus_current();
        }
        return;
    };
    state.set_sources(review.sources().into());
    state.set_rows(ModelRc::new(VecModel::from(review.rows())));
    state.set_problem(review.problem().into());
    let count = review.to_import();
    state.set_import_label(
        if count == 0 {
            "Import".to_owned()
        } else {
            format!("Import {count}")
        }
        .into(),
    );
    state.set_open(true);
}

/// The default sources: Adobe's user folders under `$HOME`.
fn default_sources() -> Vec<PathBuf> {
    std::env::var_os("HOME")
        .map(|home| migrate::default_sources(Path::new(&home)))
        .unwrap_or_default()
}

fn stores(editor: &Editor) -> Result<Stores, String> {
    let (presets, masks) = {
        let presets = editor.presets.borrow();
        let store = presets
            .store()
            .cloned()
            .ok_or("presets are not available: there is no presets folder")?;
        let masks = presets
            .masks
            .store()
            .cloned()
            .ok_or("mask presets are not available: there is no presets folder")?;
        (store, masks)
    };
    let profiles = editor
        .profiles
        .borrow()
        .store()
        .cloned()
        .ok_or("there is no profile store")?;
    Ok(Stores {
        presets,
        profiles,
        masks,
    })
}

fn importing(editor: &Editor) -> bool {
    editor
        .migrate
        .borrow()
        .as_ref()
        .is_some_and(|review| review.job.as_ref().is_some_and(|job| job.importing))
}

/// Opens the review and starts the scan; its rows fill in when it is done.
fn open(app: &AppWindow, editor: &Editor, sources: Vec<PathBuf>) -> Result<(), String> {
    if importing(editor) {
        return Err("an import is still running or stopping".to_owned());
    }
    let stores = stores(editor)?;
    let scan = Scan {
        sources: sources.clone(),
        ..Scan::default()
    };
    let job = start(false, "Looking at files:", move |progress| {
        Message::Scanned(migrate::scan_with(&sources, &stores, progress))
    })?;
    *editor.migrate.borrow_mut() = Some(Review {
        scan,
        selection: Selection::default(),
        job: Some(job),
        closed: false,
    });
    publish(app, editor);
    Ok(())
}

/// Starts copying what the review ticks; the review closes when it is done.
fn import(app: &AppWindow, editor: &Editor) -> Result<(), String> {
    let (scan, selection) = {
        let review = editor.migrate.borrow();
        let review = review.as_ref().ok_or("no import is being reviewed")?;
        let problem = review.problem();
        if !problem.is_empty() {
            return Err(problem);
        }
        (review.scan.clone(), review.selection)
    };
    let stores = stores(editor)
        .map_err(|_| "the app's preset and profile folders are not available".to_owned())?;
    let job = start(true, "Importing:", move |progress| {
        Message::Imported(migrate::import_with(&scan, selection, &stores, progress))
    })?;
    if let Some(review) = editor.migrate.borrow_mut().as_mut() {
        review.job = Some(job);
    }
    publish(app, editor);
    Ok(())
}

/// Shows the stores' new contents after an import (or part of one).
fn refresh_stores(app: &AppWindow, editor: &Editor) {
    editor.presets.borrow_mut().refresh();
    crate::presets::publish_rows(app, editor);
    editor.publish_masks();
    editor.profiles.borrow_mut().refresh();
    camera_profiles::rescan();
    crate::camera_profile::store::publish(app, editor);
}

/// Puts what an import did in the status line.
fn report(app: &AppWindow, imported: &Imported) {
    let mut summary = imported.summary();
    for (path, why) in &imported.failed {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        summary.push_str(&format!("\n{name}: {why}"));
    }
    if !imported.failed.is_empty() {
        eprintln!("migrate: {summary}");
    }
    app.set_status_label(summary.into());
}

#[derive(Clone)]
struct Ui {
    app: slint::Weak<AppWindow>,
    editor: Weak<Editor>,
}

impl Ui {
    fn live(&self) -> Option<(AppWindow, Rc<Editor>)> {
        Some((self.app.upgrade()?, self.editor.upgrade()?))
    }
}

/// Registers the `migrate.*` commands and connects the review.
pub fn install(app: &AppWindow, editor: &Rc<Editor>) {
    let ui = Ui {
        app: app.as_weak(),
        editor: Rc::downgrade(editor),
    };
    UI.with(|slot| *slot.borrow_mut() = Some(ui.clone()));
    let registry = &editor.commands;
    let handle = ui.clone();
    registry.register(
        CommandSpec::new(
            "migrate.open",
            "Import from Lightroom / Camera Raw…",
            "Finds camera profiles, develop presets, curves and local adjustment presets \
             in Lightroom's and Camera Raw's user folders (or `path`, such as a backup), \
             sorts them by their content and opens the review: each kind with how many \
             were found and are new, why anything is skipped, and which adjustments the \
             local adjustment presets (imported as mask presets) lose. The scan runs in the background (ui.settle waits for \
             it); nothing is written until migrate.import.",
        )
        .param(ParamSpec::optional(
            "path",
            ParamKind::Text,
            "A folder to look in instead of Adobe's user folders.",
        ))
        .param(ParamSpec::optional(
            "pick",
            ParamKind::Bool,
            "Without `path`, a picker asks for the folder.",
        ))
        .menu("File"),
        || true,
        move |_, params: &Params| {
            let Some((app, editor)) = handle.live() else {
                return Ok(());
            };
            if let Some(path) = params.text("path") {
                return open(&app, &editor, vec![PathBuf::from(path)]);
            }
            if !params.bool("pick").unwrap_or(false) {
                return open(&app, &editor, default_sources());
            }
            let picker_app = app.clone_strong();
            crate::library::picker::run(&picker_app, async move {
                match crate::library::picker::pick_migrate_folder().await {
                    Ok(Some(path)) => open(&app, &editor, vec![path]),
                    Ok(None) => Ok(()),
                    Err(error) => Err(error),
                }
            })
        },
    );
    let open_now = {
        let handle = ui.clone();
        move || {
            handle.live().is_some_and(|(_, editor)| {
                editor
                    .migrate
                    .borrow()
                    .as_ref()
                    .is_some_and(|review| !review.closed)
            })
        }
    };
    let handle = ui.clone();
    registry.register(
        CommandSpec::new(
            "migrate.toggle",
            "Tick a Kind to Import",
            "Ticks or unticks a kind of the review: profiles, presets, curves or \
             local_adjustments.",
        )
        .param(ParamSpec::required(
            "kind",
            ParamKind::Text,
            "profiles, presets, curves or local_adjustments.",
        ))
        .param(ParamSpec::required("on", ParamKind::Bool, "Ticked.")),
        open_now.clone(),
        move |_, params: &Params| {
            let Some((app, editor)) = handle.live() else {
                return Ok(());
            };
            let id = params.text("kind").unwrap_or_default();
            let on = params.bool("on").unwrap_or(true);
            {
                let mut review = editor.migrate.borrow_mut();
                let review = review.as_mut().ok_or("no import is being reviewed")?;
                if review.job.is_some() {
                    return Err("wait for the scan or import to finish".to_owned());
                }
                if !Kind::from_id(id).is_some_and(|kind| review.selection.set(kind, on)) {
                    return Err(format!("{id} cannot be imported"));
                }
            }
            publish(&app, &editor);
            Ok(())
        },
    );
    let handle = ui.clone();
    registry.register(
        CommandSpec::new(
            "migrate.import",
            "Import the Reviewed Looks",
            "Copies the ticked kinds' new files into the app's profile, preset and mask \
             preset stores, in the background, and closes the review when it is done.",
        ),
        open_now.clone(),
        move |_, _| {
            let Some((app, editor)) = handle.live() else {
                return Ok(());
            };
            import(&app, &editor)
        },
    );
    let handle = ui.clone();
    registry.register(
        CommandSpec::new(
            "migrate.close",
            "Close the Lightroom / Camera Raw Review",
            "Closes the review. During an import it stops before the next file; what was \
             copied stays, and ui.settle waits until the import has stopped.",
        ),
        open_now,
        move |_, _| {
            if let Some((app, editor)) = handle.live() {
                if importing(&editor) {
                    // The worker stops before its next file; until it says
                    // what it copied, the review stays, busy, and no other
                    // import can start.
                    if let Some(review) = editor.migrate.borrow_mut().as_mut() {
                        review.closed = true;
                        if let Some(job) = &review.job {
                            job.stop.store(true, Ordering::Release);
                        }
                    }
                    app.set_status_label("Stopping the import…".into());
                    // It may have ended already (or died): take what it said.
                    pump(&app, &editor, false);
                } else {
                    // A scan writes nothing: dropping it is enough.
                    editor.migrate.borrow_mut().take();
                }
                publish(&app, &editor);
            }
            Ok(())
        },
    );

    let state = app.global::<MigrateState>();
    let handle = ui.clone();
    state.on_toggle(move |kind, on| {
        if let Some((_, editor)) = handle.live() {
            let _ = editor.commands.execute(
                "migrate.toggle",
                &json!({ "kind": kind.as_str(), "on": on }),
            );
        }
    });
    let handle = ui.clone();
    state.on_choose(move || {
        if let Some((_, editor)) = handle.live() {
            let _ = editor
                .commands
                .execute("migrate.open", &json!({ "pick": true }));
        }
    });
    let handle = ui.clone();
    state.on_confirm(move || {
        if let Some((_, editor)) = handle.live() {
            let _ = editor.commands.execute("migrate.import", &Value::Null);
        }
    });
    state.on_cancel(move || {
        if let Some((_, editor)) = ui.live() {
            let _ = editor.commands.execute("migrate.close", &Value::Null);
        }
    });
}
