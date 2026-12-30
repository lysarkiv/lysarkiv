//! File ▸ Import Lightroom Catalog… (#185): imports the metadata of a
//! Lightroom Classic catalog — flags, star ratings, colour labels,
//! keywords, title, caption, creator and copyright — into the grid's
//! catalog, from the `.lrcat` file alone.
//!
//! The catalog is only read, through SQLite's immutable read-only URI
//! (`lightroom_import::Catalog::read`), so neither it nor Lightroom's lock
//! file is touched. Reading it and matching its photos to files on disk
//! (the dry run, `lightroom_import::Plan`) runs on a background thread and
//! posts back through [`LightroomState`]'s `wake`; the dialog then shows the
//! report, lets the user point a moved root folder at its new place and
//! choose the conflict policy. Import writes everything in one catalog
//! transaction on the same thread, and the Library records it as one undo
//! step (`LibraryController::lightroom_imported`).
//!
//! Phase 2's hook: every imported photo is linked to its Lightroom image
//! (`Library::lightroom_links`: the catalog, the image's id and UUID), which
//! is what Lightroom's preview cache is keyed by.
//!
//! #227 step 5: Lightroom's root folders become catalogued folders, and a
//! root on a volume that is not connected imports its photos as offline;
//! Choose… can also point a root at such a volume. Their thumbnails come
//! from Lightroom's previews in the background
//! (`lightroom_import::thumbnails`, run by the Library).
//!
//! #228 step 4: the import also places Lightroom's keyword tree and
//! collections (the dry run's COLLECTIONS AND KEYWORDS section), and the
//! same dialog runs Archive ▸ Apply Lightroom Collections and Keywords…
//! ([`Backfill`]): the tree and collections for photos imported before,
//! from what their links stored, with its own dry run and undo step.
//!
//! #319: "Import develop settings" brings each photo's Lightroom develop as
//! its starting point (crop, masks, spots and the rest, never AI masks or
//! AI Denoise). Ticking it reads and converts every importable image's
//! settings in the background (`Plan::scan_develop`) for the dry run's
//! DEVELOP SETTINGS section; the import writes them in its transaction and
//! undo step, and the Library then measures each photo's ΔE against
//! Lightroom's preview in the background.
//!
//! #364: Close leaves a running import going while the user works. Its
//! progress and Cancel Import move to [`LightroomState`]'s status bar, Show
//! reopens the dialog, and only one Lightroom import runs at a time. It is
//! still one transaction and one undo step, so its photos appear when it
//! commits. Quitting (Dock Quit and logout too, see [`crate::quit_event`])
//! or switching catalogs asks Cancel import? first ([`Pending`]), and runs
//! once the cancelled import has rolled back.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use catalog_sqlite::{Library, PhotoId, TreeCounts, VolumeId};
use lightroom_import::{
    Applied, Backfill, BackfillReport, BackfillRun, Catalog, DevelopPolicy, DevelopSection, Plan,
    Policy, PreviewReport, ReadObserver, ReadProgress, Report, TreeReport, color_name,
};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::library::{LibraryController, group_digits, picker};
use crate::{
    AppWindow, DropdownItem, Editor, LightroomCount, LightroomField, LightroomRoot, LightroomState,
};

/// What the background thread did. Moved once, from the worker thread to
/// the UI thread, so its size does not matter.
#[allow(clippy::large_enum_variant)]
enum Done {
    /// Read and matched, or matched again after a root moved.
    Planned(Result<Matched, String>),
    Imported(Plan, Result<Applied, String>),
    /// The develop settings read for the dry run (#319).
    DevelopScanned(Plan, Result<(), String>),
    /// The backfill's dry run.
    BackfillPlanned(Result<(Backfill, BackfillReport), String>),
    Backfilled(Backfill, Result<BackfillRun, String>),
}

/// What waits for a cancelled import to roll back: quitting, or a command
/// (a catalog switch) run again with its JSON parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pending {
    Quit,
    Command(String, String),
}

/// A dry run and the volumes that are not connected, which Choose… offers.
type Matched = (Plan, Vec<(VolumeId, String)>);

/// What the Library records as one undo step.
#[allow(clippy::large_enum_variant)]
pub enum Finished {
    Imported(Applied),
    Backfilled(BackfillRun),
}

struct Running {
    thread: JoinHandle<Done>,
    /// Importing or applying the backfill, rather than reading.
    importing: bool,
    cancel: Arc<AtomicBool>,
    progress: Arc<Mutex<Option<ReadProgress>>>,
    started: std::time::Instant,
}

pub struct LightroomController {
    app: slint::Weak<AppWindow>,
    /// The Library's catalog, imported into on a connection of its own.
    target: Option<PathBuf>,
    source: Option<PathBuf>,
    plan: Option<Plan>,
    report: Option<Report>,
    /// The volumes a root can be pointed at (#227 step 5).
    offline_volumes: Vec<(VolumeId, String)>,
    policy: Policy,
    /// "Also import unused keywords".
    unused_keywords: bool,
    /// "Import develop settings" (#319), and for which photos.
    import_develop: bool,
    develop_policy: DevelopPolicy,
    /// The dialog runs the backfill rather than an import.
    backfilling: bool,
    backfill: Option<Backfill>,
    backfill_report: Option<BackfillReport>,
    running: Option<Running>,
    /// Waits for the running import's rollback, after Cancel import?.
    pending: Option<Pending>,
    cancelled: Vec<JoinHandle<Done>>,
    poll: slint::Timer,
    wake_pending: Arc<AtomicBool>,
    catalog_writing: Arc<AtomicBool>,
}

impl LightroomController {
    pub fn new(app: &AppWindow, target: Option<PathBuf>) -> Self {
        app.global::<LightroomState>()
            .set_available(target.is_some());
        Self::with_app(app.as_weak(), target)
    }

    fn with_app(app: slint::Weak<AppWindow>, target: Option<PathBuf>) -> Self {
        Self {
            app,
            target,
            source: None,
            plan: None,
            report: None,
            offline_volumes: Vec::new(),
            policy: Policy::default(),
            unused_keywords: false,
            import_develop: false,
            develop_policy: DevelopPolicy::default(),
            backfilling: false,
            backfill: None,
            backfill_report: None,
            running: None,
            pending: None,
            cancelled: Vec::new(),
            poll: slint::Timer::default(),
            wake_pending: Arc::new(AtomicBool::new(false)),
            catalog_writing: Arc::default(),
        }
    }

    /// Opens the dialog and reads `catalog` in the background.
    pub fn open(&mut self, catalog: PathBuf) {
        let Some(target) = self.target.clone() else {
            return;
        };
        if self
            .running
            .as_ref()
            .is_some_and(|running| running.importing)
        {
            return;
        }
        self.reset(false);
        self.source = Some(catalog.clone());
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<LightroomState>();
            state.set_catalog_name(file_name(&catalog).into());
            state.set_catalog_path(
                catalog
                    .parent()
                    .map(|folder| folder.display().to_string())
                    .unwrap_or_default()
                    .into(),
            );
            state.set_policy(0);
            state.set_dialog_open(true);
        }
        self.publish();
        self.spawn(false, "Opening the Lightroom catalog…", move |progress| {
            Done::Planned(read_plan(&catalog, &target, progress))
        });
    }

    /// Opens the dialog for the backfill and runs its dry run in the
    /// background.
    pub fn open_backfill(&mut self) {
        let Some(target) = self.target.clone() else {
            return;
        };
        if self
            .running
            .as_ref()
            .is_some_and(|running| running.importing)
        {
            return;
        }
        self.reset(true);
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<LightroomState>();
            state.set_catalog_name(SharedString::default());
            state.set_catalog_path(SharedString::default());
            state.set_dialog_open(true);
        }
        self.publish();
        self.spawn(
            false,
            "Reading the links to Lightroom and their catalogs…",
            move |progress| Done::BackfillPlanned(plan_backfill(&target, progress)),
        );
    }

    /// Forgets the last dialog's state, for an import or the backfill.
    fn reset(&mut self, backfilling: bool) {
        self.cancel_read();
        self.plan = None;
        self.report = None;
        self.policy = Policy::default();
        self.unused_keywords = false;
        self.import_develop = false;
        self.develop_policy = DevelopPolicy::default();
        self.backfilling = backfilling;
        self.backfill = None;
        self.backfill_report = None;
        self.source = None;
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<LightroomState>();
            state.set_backfill(backfilling);
            state.set_include_unused(false);
            state.set_import_develop(false);
            state.set_develop_policy(0);
            state.set_develop_details_open(false);
            state.set_details_open(false);
            state.set_copy_details_open(false);
            state.set_problem(SharedString::default());
        }
    }

    /// Matches root folder `root`'s photos under `folder`, or under the
    /// folder Lightroom recorded for `None`.
    pub fn remap(&mut self, root: usize, folder: Option<PathBuf>) {
        let Some(target) = self.target.clone() else {
            return;
        };
        if self.running.is_some() {
            return;
        }
        let Some(mut plan) = self.plan.take() else {
            return;
        };
        let label = match &folder {
            Some(folder) => format!("Looking for the photos in {}…", folder.display()),
            None => "Looking for the photos again…".to_owned(),
        };
        self.spawn(false, &label, move |progress| {
            let result = Library::open(&target)
                .and_then(|library| {
                    plan.remap_observed(root, folder, &library, progress)?;
                    Ok((plan, offline_volumes(&library)))
                })
                .map_err(|error| format!("Could not match the photos: {error}"));
            Done::Planned(result)
        });
    }

    /// Points root folder `root` at `volume`, one that is not connected:
    /// its photos import as offline under it (#227 step 5).
    pub fn remap_volume(&mut self, root: usize, volume: VolumeId) {
        let Some(target) = self.target.clone() else {
            return;
        };
        if self.running.is_some() {
            return;
        }
        let Some(mut plan) = self.plan.take() else {
            return;
        };
        let name = self
            .offline_volumes
            .iter()
            .find(|(id, _)| *id == volume)
            .map_or_else(|| "the volume".to_owned(), |(_, name)| name.clone());
        self.spawn(
            false,
            &format!("Matching the photos on {name}…"),
            move |progress| {
                let result = Library::open(&target)
                    .and_then(|library| {
                        plan.remap_to_volume_observed(root, volume, &library, progress)?;
                        Ok((plan, offline_volumes(&library)))
                    })
                    .map_err(|error| format!("Could not match the photos: {error}"));
                Done::Planned(result)
            },
        );
    }

    /// The folder root `root` is matched under now, for the picker.
    pub fn root_folder(&self, root: usize) -> Option<(String, PathBuf)> {
        let plan = self.plan.as_ref()?;
        let name = plan
            .catalog
            .roots
            .get(plan.roots.get(root)?.root)?
            .name
            .clone();
        Some((name, plan.root_folder(root)))
    }

    pub fn set_policy(&mut self, policy: Policy) {
        self.policy = policy;
        if let Some(app) = self.app.upgrade() {
            app.global::<LightroomState>().set_policy(
                Policy::ALL
                    .iter()
                    .position(|candidate| *candidate == policy)
                    .unwrap_or_default() as i32,
            );
        }
        self.rereport();
    }

    /// The dry run's report under the dialog's choices, shown.
    fn rereport(&mut self) {
        let develop = self.develop();
        self.report = self
            .plan
            .as_ref()
            .map(|plan| plan.report_with(self.policy, self.unused_keywords, develop));
        self.publish();
    }

    /// The develop policy when "Import develop settings" is ticked.
    fn develop(&self) -> Option<DevelopPolicy> {
        self.import_develop.then_some(self.develop_policy)
    }

    /// "Import develop settings": the first time, reads every importable
    /// image's settings in the background for the dry run.
    pub fn set_import_develop(&mut self, on: bool) {
        self.import_develop = on;
        if let Some(app) = self.app.upgrade() {
            app.global::<LightroomState>().set_import_develop(on);
        }
        let scanned = self
            .plan
            .as_ref()
            .is_some_and(|plan| plan.develop.is_some());
        if !on || scanned || self.running.is_some() {
            self.rereport();
            return;
        }
        let Some(mut plan) = self.plan.take() else {
            return;
        };
        self.rereport();
        self.spawn(false, "Reading the develop settings…", move |progress| {
            let started = std::time::Instant::now();
            let result = match plan.scan_develop_observed(progress) {
                Ok(scan) => {
                    eprintln!(
                        "lightroom: read the develop settings of {} in {:.1}s",
                        photos(scan.images.len() as u64),
                        started.elapsed().as_secs_f32()
                    );
                    plan.develop = Some(scan);
                    Ok(())
                }
                Err(error) => Err(format!("Could not read the develop settings: {error}")),
            };
            Done::DevelopScanned(plan, result)
        });
    }

    pub fn set_develop_policy(&mut self, policy: DevelopPolicy) {
        self.develop_policy = policy;
        if let Some(app) = self.app.upgrade() {
            app.global::<LightroomState>().set_develop_policy(
                DevelopPolicy::ALL
                    .iter()
                    .position(|candidate| *candidate == policy)
                    .unwrap_or_default() as i32,
            );
        }
        self.rereport();
    }

    /// The dialog's develop policy changed.
    pub fn develop_policy_changed(&mut self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let index = app.global::<LightroomState>().get_develop_policy();
        let policy = usize::try_from(index)
            .ok()
            .and_then(|index| DevelopPolicy::ALL.get(index).copied())
            .unwrap_or_default();
        self.set_develop_policy(policy);
    }

    /// "Also import unused keywords".
    pub fn set_unused_keywords(&mut self, unused: bool) {
        self.unused_keywords = unused;
        if let Some(app) = self.app.upgrade() {
            app.global::<LightroomState>().set_include_unused(unused);
        }
        self.set_policy(self.policy);
    }

    /// The dialog's policy changed.
    pub fn policy_changed(&mut self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let index = app.global::<LightroomState>().get_policy();
        let policy = usize::try_from(index)
            .ok()
            .and_then(|index| Policy::ALL.get(index).copied())
            .unwrap_or_default();
        self.set_policy(policy);
    }

    /// Imports the dry run under the chosen policy, or applies the
    /// backfill.
    pub fn start_import(&mut self) {
        let Some(target) = self.target.clone() else {
            return;
        };
        if self.backfilling {
            self.start_backfill(target);
            return;
        }
        if self.running.is_some() || problem(self.report.as_ref()).is_some() {
            return;
        }
        let Some(plan) = self.plan.take() else {
            return;
        };
        let (policy, unused, develop) = (self.policy, self.unused_keywords, self.develop());
        let label = format!(
            "Importing {}…",
            photos(self.report.as_ref().map_or(0, Report::matched))
        );
        self.spawn(true, &label, move |progress| {
            let result = Library::open(&target)
                .and_then(|mut library| {
                    plan.apply_with_observed(policy, unused, develop, &mut library, progress)
                })
                .map_err(|error| match error {
                    catalog_sqlite::CatalogError::Io(ref io)
                        if io.kind() == std::io::ErrorKind::Interrupted =>
                    {
                        "Import cancelled; nothing was changed.".to_owned()
                    }
                    error => format!("The import failed; nothing was changed: {error}"),
                });
            Done::Imported(plan, result)
        });
    }

    fn start_backfill(&mut self, target: PathBuf) {
        if self.running.is_some() || backfill_problem(self.backfill_report.as_ref()).is_some() {
            return;
        }
        let Some(backfill) = self.backfill.take() else {
            return;
        };
        let label = format!(
            "Applying to {}…",
            photos(
                self.backfill_report
                    .as_ref()
                    .map_or(0, |report| report.photos)
            )
        );
        self.spawn(true, &label, move |_| {
            let result = Library::open(&target)
                .and_then(|mut library| backfill.run(&mut library, true))
                .map_err(|error| format!("Applying failed; nothing was changed: {error}"));
            Done::Backfilled(backfill, result)
        });
    }

    /// Closes the dialog. A running import keeps going and shows in the
    /// status bar; the backfill's write cannot be left or stopped.
    pub fn close_dialog(&mut self) {
        if let Some(running) = &self.running
            && running.importing
        {
            if !self.backfilling
                && let Some(app) = self.app.upgrade()
            {
                app.global::<LightroomState>().set_dialog_open(false);
                app.invoke_focus_current();
                self.publish_status();
            }
            return;
        }
        self.cancel_read();
        self.plan = None;
        self.report = None;
        self.source = None;
        self.backfill = None;
        self.backfill_report = None;
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<LightroomState>();
            // A background import that finished leaves the focus where
            // the user is working.
            let was_open = state.get_dialog_open();
            state.set_dialog_open(false);
            state.set_busy(false);
            state.set_cancellable(false);
            if was_open {
                app.invoke_focus_current();
            }
        }
        self.publish_status();
    }

    /// Whether an import (not the backfill) is running.
    pub fn import_running(&self) -> bool {
        !self.backfilling
            && self
                .running
                .as_ref()
                .is_some_and(|running| running.importing)
    }

    /// Cancels the running import. The dialog or the status bar says so
    /// until it has rolled back; nothing is changed (#364).
    pub fn cancel_import(&mut self) {
        let Some(running) = &self.running else {
            return;
        };
        if !self.import_running() {
            return;
        }
        running.cancel.store(true, Ordering::Relaxed);
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<LightroomState>();
            state.set_cancellable(false);
            state.set_busy_label("Cancelling the import…".into());
        }
        self.publish_status();
    }

    /// Shows the running import's dialog again, with its progress.
    pub fn show_dialog(&mut self) {
        if !self.import_running() {
            return;
        }
        if let Some(app) = self.app.upgrade() {
            app.global::<LightroomState>().set_dialog_open(true);
        }
        self.publish_status();
    }

    /// Hides what ended a background import.
    pub fn dismiss_status(&mut self) {
        if let Some(app) = self.app.upgrade() {
            app.global::<LightroomState>()
                .set_status_problem(SharedString::default());
        }
        self.publish_status();
    }

    /// Before quitting or switching catalogs: while an import runs, asks
    /// Cancel import? and returns true; `pending` then waits for the
    /// answer. Otherwise returns false and the caller goes on.
    pub fn ask_cancel(&mut self, pending: Pending) -> bool {
        // A pending quit wins: a catalog switch asked while Quitting is
        // asked, rolling back, or rolled back but not yet carried out, or
        // while a Dock Quit or logout waits for its `app.quit`, is refused,
        // so that request still gets its answer (#371).
        let quitting = self.pending == Some(Pending::Quit) || crate::quit_event::waiting() > 0;
        if quitting && matches!(pending, Pending::Command(..)) {
            eprintln!("archives: switch refused, quitting once the import has stopped");
            return true;
        }
        if !self.import_running() {
            return false;
        }
        if let Some(app) = self.app.upgrade() {
            app.global::<LightroomState>().set_confirm(
                match pending {
                    Pending::Quit => "quit",
                    Pending::Command(..) => "switch",
                }
                .into(),
            );
        }
        self.pending = Some(pending);
        true
    }

    /// Cancel import?'s answer. Cancelling keeps `pending` until the
    /// import has rolled back ([`Self::take_ready`]).
    pub fn answer_confirm(&mut self, cancel: bool) {
        if let Some(app) = self.app.upgrade() {
            app.global::<LightroomState>()
                .set_confirm(SharedString::default());
        }
        if cancel && self.import_running() {
            self.cancel_import();
        } else if cancel {
            // Finished while asking: go on at once.
        } else {
            self.pending = None;
            crate::quit_event::reply(false);
        }
    }

    /// What can go on now that no import runs: quitting, or the catalog
    /// command asked about. `None` while it runs or nothing waits.
    pub fn take_ready(&mut self) -> Option<Pending> {
        let asking = self
            .app
            .upgrade()
            .is_some_and(|app| !app.global::<LightroomState>().get_confirm().is_empty());
        if self.running.is_some() || asking {
            return None;
        }
        self.pending.take()
    }

    /// The status bar: a background import's step, or what ended one.
    fn publish_status(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<LightroomState>();
        state.set_edits_paused(self.catalog_writing.load(Ordering::Acquire));
        let background = self.import_running() && !state.get_dialog_open();
        state.set_background(background);
        if background {
            let source = self.source.as_deref().map(file_name).unwrap_or_default();
            state.set_status_label(if state.get_edits_paused() {
                state.get_edit_pause_reason()
            } else {
                format!("Importing from {source}: {}", state.get_busy_label()).into()
            });
        }
        state.set_status_visible(background || !state.get_status_problem().is_empty());
    }

    fn cancel_read(&mut self) {
        self.poll.stop();
        if let Some(running) = self.running.take() {
            running.cancel.store(true, Ordering::Relaxed);
            self.cancelled.push(running.thread);
        }
    }

    fn spawn(
        &mut self,
        importing: bool,
        label: &str,
        work: impl FnOnce(&ReadObserver<'_>) -> Done + Send + 'static,
    ) {
        let notify = wake_notifier(self.app.clone(), Arc::clone(&self.wake_pending));
        let progress = Arc::new(Mutex::new(None));
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_progress = Arc::clone(&progress);
        let worker_cancel = Arc::clone(&cancel);
        let writing = Arc::clone(&self.catalog_writing);
        let thread = std::thread::Builder::new()
            .name("lightroom-import".to_owned())
            .spawn(move || {
                let report = |update: ReadProgress| {
                    if importing && update.step == "Writing photos to the archive" {
                        writing.store(true, Ordering::Release);
                    }
                    *worker_progress.lock().expect("Lightroom progress lock") = Some(update);
                    notify();
                };
                let observer = ReadObserver::new(&worker_cancel, &report);
                let done = work(&observer);
                observer.finish();
                notify();
                done
            });
        match thread {
            Ok(thread) => {
                self.running = Some(Running {
                    thread,
                    importing,
                    cancel,
                    progress,
                    started: std::time::Instant::now(),
                });
                let app = self.app.clone();
                self.poll.start(
                    slint::TimerMode::Repeated,
                    std::time::Duration::from_millis(100),
                    move || {
                        if let Some(app) = app.upgrade() {
                            app.global::<LightroomState>().invoke_wake();
                        }
                    },
                );
                if let Some(app) = self.app.upgrade() {
                    let state = app.global::<LightroomState>();
                    state.set_busy(true);
                    state.set_importing(importing);
                    state.set_busy_label(label.into());
                    state.set_progress_step(label.into());
                    state.set_progress_done(0.0);
                    state.set_progress_total(-1.0);
                    state.set_progress_count(SharedString::default());
                    state.set_progress_detail(SharedString::default());
                    state.set_progress_elapsed("Elapsed: 0 s".into());
                    state.set_cancellable(!importing || !self.backfilling);
                    state.set_status_problem(SharedString::default());
                }
                self.publish_status();
            }
            Err(error) => self.fail(format!("Could not start: {error}")),
        }
    }

    fn fail(&mut self, problem: String) {
        self.poll.stop();
        self.catalog_writing.store(false, Ordering::Release);
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<LightroomState>();
            state.set_busy(false);
            state.set_importing(false);
            state.set_cancellable(false);
            state.set_edits_paused(false);
            state.set_problem(problem.into());
        }
    }

    /// Takes the background thread's result once it has finished: a new
    /// report, or an import for the Library to record. `None` while it
    /// runs.
    pub fn drain(&mut self) -> Option<Finished> {
        self.wake_pending.store(false, Ordering::Release);
        self.cancelled.retain(|thread| !thread.is_finished());
        if let Some(running) = &self.running
            && let Some(app) = self.app.upgrade()
        {
            let state = app.global::<LightroomState>();
            state.set_progress_elapsed(
                format!("Elapsed: {} s", running.started.elapsed().as_secs()).into(),
            );
            if let Some(progress) = running
                .progress
                .lock()
                .expect("Lightroom progress lock")
                .take()
            {
                state.set_progress_step(progress.step.into());
                state.set_busy_label(progress.step.into());
                state.set_progress_done(progress.done as f32);
                state.set_progress_total(progress.total.map_or(-1.0, |total| total as f32));
                state.set_progress_count(
                    match progress.total {
                        Some(total) => format!("{} of {}", number(progress.done), number(total)),
                        None if progress.done > 0 => number(progress.done),
                        None => String::new(),
                    }
                    .into(),
                );
                state.set_progress_detail(progress.detail.into());
            }
            if running.importing && running.cancel.load(Ordering::Relaxed) {
                state.set_busy_label("Cancelling the import…".into());
            }
        }
        if self.running.is_some() {
            self.publish_status();
        }
        if !self
            .running
            .as_ref()
            .is_some_and(|running| running.thread.is_finished())
        {
            return None;
        }
        let running = self.running.take()?;
        self.catalog_writing.store(false, Ordering::Release);
        self.poll.stop();
        let done = match running.thread.join() {
            Ok(done) => done,
            Err(_) => {
                self.fail("The Lightroom import stopped unexpectedly.".to_owned());
                return None;
            }
        };
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<LightroomState>();
            state.set_busy(false);
            state.set_importing(false);
            state.set_edits_paused(false);
            state.set_cancellable(false);
        }
        match done {
            Done::Planned(Ok((plan, volumes))) => {
                self.plan = Some(plan);
                self.offline_volumes = volumes;
                // Ticked while the catalog was read: read the settings now.
                self.set_import_develop(self.import_develop);
                None
            }
            Done::DevelopScanned(plan, result) => {
                self.plan = Some(plan);
                if let Err(problem) = result {
                    self.import_develop = false;
                    if let Some(app) = self.app.upgrade() {
                        app.global::<LightroomState>().set_import_develop(false);
                    }
                    self.rereport();
                    self.fail(problem);
                } else {
                    self.rereport();
                }
                None
            }
            Done::Planned(Err(problem)) => {
                self.report = None;
                self.publish();
                self.fail(problem);
                None
            }
            Done::Imported(plan, result) => {
                self.plan = Some(plan);
                match result {
                    Ok(applied) => Some(Finished::Imported(applied)),
                    Err(problem) => {
                        // Closed meanwhile: the status bar says why.
                        if let Some(app) = self.app.upgrade() {
                            let state = app.global::<LightroomState>();
                            if !state.get_dialog_open() {
                                state.set_status_problem(problem.clone().into());
                            }
                        }
                        self.publish();
                        self.fail(problem);
                        self.publish_status();
                        None
                    }
                }
            }
            Done::BackfillPlanned(Ok((backfill, report))) => {
                self.backfill = Some(backfill);
                self.backfill_report = Some(report);
                self.publish();
                None
            }
            Done::BackfillPlanned(Err(problem)) => {
                self.backfill_report = None;
                self.publish();
                self.fail(problem);
                None
            }
            Done::Backfilled(backfill, result) => {
                self.backfill = Some(backfill);
                match result {
                    Ok(run) => Some(Finished::Backfilled(run)),
                    Err(problem) => {
                        self.publish();
                        self.fail(problem);
                        None
                    }
                }
            }
        }
    }

    /// Blocks until the background threads, including cancelled reads,
    /// have finished. Unlike shutdown, this does not request cancellation.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn wait(&mut self) -> Option<Finished> {
        for thread in self.cancelled.drain(..) {
            let _ = thread.join();
        }
        while self
            .running
            .as_ref()
            .is_some_and(|running| !running.thread.is_finished())
        {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        self.drain()
    }

    /// Cancels a running import and waits for its rollback (quitting asks
    /// first, #364); the backfill's write is waited for. A read is told to
    /// stop but not waited for: it only checks between files, and one stuck
    /// on a dead network share must not hold up quitting. Reads write
    /// nothing, so leaving them is safe.
    pub fn shutdown(&mut self) {
        self.poll.stop();
        let backfilling = self.backfilling;
        if let Some(running) = self.running.take() {
            if !backfilling || !running.importing {
                running.cancel.store(true, Ordering::Relaxed);
            }
            if running.importing {
                let _ = running.thread.join();
            }
        }
        self.cancelled.clear();
        self.catalog_writing.store(false, Ordering::Release);
    }

    /// An import the Library recorded (or could not): closes the dialog
    /// and says what happened.
    fn imported(&mut self, applied: &Applied, recorded: Result<Option<String>, String>) -> String {
        let source = self.source.as_deref().map(file_name).unwrap_or_default();
        self.close_dialog();
        let outcome = &applied.outcome;
        let mut message = match recorded {
            Ok(Some(_)) => format!(
                "Imported from {source}: {} changed, {} linked to Lightroom",
                photos(outcome.changes.len() as u64),
                group_digits(outcome.linked.len()),
            ),
            // Photos or folders added, but nothing to undo.
            Ok(None) if !outcome.created.is_empty() || outcome.roots_added > 0 => format!(
                "Imported from {source}: {} linked to Lightroom",
                photos(outcome.linked.len() as u64)
            ),
            Ok(None) => format!(
                "Nothing to change from {source}: {} linked to Lightroom",
                photos(outcome.linked.len() as u64)
            ),
            Err(error) => format!("Imported from {source}, but undo is unavailable: {error}"),
        };
        if !outcome.created.is_empty() {
            message.push_str(&format!(", {} added", group_digits(outcome.created.len())));
            if applied.report.matched_offline > 0 {
                message.push_str(&format!(
                    " ({} offline)",
                    number(applied.report.matched_offline)
                ));
            }
        }
        if outcome.roots_added > 0 {
            message.push_str(&format!(
                ", {} in FOLDERS",
                counted(outcome.roots_added, "new folder", "new folders")
            ));
        }
        message.push_str(&tree_summary(&outcome.tree.counts()));
        if !applied.report.copies.is_empty() {
            message.push_str(&format!(
                ", {} imported as versions",
                counted(
                    applied.report.copies.len() as u64,
                    "virtual copy",
                    "virtual copies"
                )
            ));
        }
        if !outcome.develop.is_empty() {
            message.push_str(&format!(
                ", develop settings for {}",
                counted(outcome.develop.len() as u64, "version", "versions")
            ));
        }
        message.push('.');
        eprintln!("lightroom: {message}");
        message
    }

    /// A backfill the Library recorded (or could not).
    fn backfilled(
        &mut self,
        run: &BackfillRun,
        recorded: Result<Option<String>, String>,
    ) -> String {
        self.close_dialog();
        let counts = run.change.counts();
        let mut message = match recorded {
            Ok(Some(_)) => format!(
                "Applied Lightroom collections and keywords: {} changed",
                photos(run.report.photos_changed)
            ),
            Ok(None) => format!(
                "Nothing to change: the links of {} now hold their Lightroom paths",
                photos(run.report.photos)
            ),
            Err(error) => format!("Applied, but undo is unavailable: {error}"),
        };
        message.push_str(&tree_summary(&counts));
        message.push('.');
        eprintln!("lightroom: {message}");
        message
    }

    /// Shows the report (or nothing while there is none).
    fn publish(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<LightroomState>();
        if self.backfilling {
            self.publish_backfill(&state);
            return;
        }
        let report = self.report.as_ref();
        state.set_has_report(report.is_some());
        state.set_problem(
            report
                .and_then(|report| problem(Some(report)))
                .unwrap_or_default()
                .into(),
        );
        state.set_policy_note(policy_note(self.policy).into());
        state.set_import_label(
            report
                .filter(|report| report.matched() > 0)
                .map_or_else(
                    || "Import".to_owned(),
                    |report| format!("Import {}", title_photos(report.matched())),
                )
                .into(),
        );
        let Some(report) = report else {
            clear(&state);
            return;
        };
        state.set_counts(model(counts(report)));
        state.set_copy_details(model(
            report
                .copies
                .iter()
                .filter(|copy| !copy.differences.is_empty())
                .map(|copy| copy.detail().into())
                .collect(),
        ));
        let indices = self
            .plan
            .as_ref()
            .map(Plan::reported_roots)
            .unwrap_or_default();
        state.set_roots(model(
            report
                .roots
                .iter()
                .zip(indices)
                .map(|(root, index)| LightroomRoot {
                    index: index as i32,
                    name: root.name.clone().into(),
                    recorded: root.lightroom_path.clone().into(),
                    folder: root
                        .replacement
                        .as_deref()
                        .map(|folder| folder.display().to_string())
                        .unwrap_or_default()
                        .into(),
                    found: root.folder_found,
                    offline: root.offline_volume.is_some(),
                    status: root_status(root).into(),
                })
                .collect(),
        ));
        state.set_root_choices(model(root_choices(&self.offline_volumes)));
        state.set_fields(model(
            report
                .fields
                .iter()
                .map(|field| LightroomField {
                    label: field.field.label().into(),
                    in_lightroom: number(field.in_lightroom).into(),
                    conflicts: number(field.conflicts).into(),
                    changes: number(field.will_change).into(),
                })
                .collect(),
        ));
        state.set_labels(model(
            report
                .labels
                .iter()
                .map(|label| LightroomCount {
                    label: label.name.clone().into(),
                    value: label.color.map_or("not imported", color_name).into(),
                    detail: photos(label.photos).into(),
                })
                .collect(),
        ));
        state.set_notes(model(
            notes(report).into_iter().map(SharedString::from).collect(),
        ));
        let tree = &report.tree;
        state.set_tree(model(tree_rows(tree)));
        state.set_unused_label(if tree.keywords_unused > 0 {
            format!(
                "Also import unused keywords ({})",
                number(tree.keywords_unused)
            )
            .into()
        } else {
            SharedString::default()
        });
        state.set_details(model(
            tree_details(tree)
                .into_iter()
                .map(SharedString::from)
                .collect(),
        ));
        let develop = report.develop.as_ref();
        state.set_develop(model(develop.map(develop_rows).unwrap_or_default()));
        state.set_develop_details(model(
            develop
                .map(develop_details)
                .unwrap_or_default()
                .into_iter()
                .map(SharedString::from)
                .collect(),
        ));
        let (note, warning) = develop.map(develop_note).unwrap_or_default();
        state.set_develop_note(note.into());
        state.set_develop_warning(warning);
    }

    /// The backfill's dry run.
    fn publish_backfill(&self, state: &LightroomState<'_>) {
        let report = self.backfill_report.as_ref();
        state.set_has_report(report.is_some());
        state.set_problem(backfill_problem(report).unwrap_or_default().into());
        state.set_policy_note(SharedString::default());
        state.set_import_label(
            report
                .filter(|report| report.photos_changed > 0)
                .map_or_else(
                    || "Apply".to_owned(),
                    |report| format!("Apply to {}", title_photos(report.photos_changed)),
                )
                .into(),
        );
        let Some(report) = report else {
            clear(state);
            return;
        };
        if let [source] = report.sources.as_slice() {
            state.set_catalog_name(file_name(&source.catalog_path).into());
            state.set_catalog_path(
                source
                    .catalog_path
                    .parent()
                    .map(|folder| folder.display().to_string())
                    .unwrap_or_default()
                    .into(),
            );
        } else if !report.sources.is_empty() {
            state.set_catalog_name(format!("{} Lightroom catalogs", report.sources.len()).into());
        }
        state.set_counts(model(backfill_counts(report)));
        state.set_copy_details(ModelRc::default());
        state.set_copy_details_open(false);
        state.set_roots(ModelRc::default());
        state.set_root_choices(ModelRc::default());
        state.set_fields(ModelRc::default());
        state.set_labels(ModelRc::default());
        state.set_tree(model(placement_rows(&report.counts)));
        state.set_unused_label(SharedString::default());
        state.set_develop(ModelRc::default());
        state.set_develop_details(ModelRc::default());
        state.set_notes(model(
            backfill_notes(report)
                .into_iter()
                .map(SharedString::from)
                .collect(),
        ));
        state.set_details(model(
            backfill_details(report)
                .into_iter()
                .map(SharedString::from)
                .collect(),
        ));
    }
}

fn clear(state: &LightroomState<'_>) {
    state.set_develop(ModelRc::default());
    state.set_develop_details(ModelRc::default());
    state.set_develop_note(SharedString::default());
    state.set_develop_warning(false);
    state.set_counts(ModelRc::default());
    state.set_copy_details(ModelRc::default());
    state.set_copy_details_open(false);
    state.set_roots(ModelRc::default());
    state.set_root_choices(ModelRc::default());
    state.set_fields(ModelRc::default());
    state.set_labels(ModelRc::default());
    state.set_notes(ModelRc::default());
    state.set_tree(ModelRc::default());
    state.set_unused_label(SharedString::default());
    state.set_details(ModelRc::default());
}

/// Reads the links still in the first form (and their catalogs) and dry
/// runs the backfill on a connection of its own.
fn plan_backfill(
    target: &Path,
    progress: &ReadObserver<'_>,
) -> Result<(Backfill, BackfillReport), String> {
    let started = std::time::Instant::now();
    progress
        .start("Opening the archive", None)
        .map_err(|error| error.to_string())?;
    let mut library =
        Library::open(target).map_err(|error| format!("Could not open the archive: {error}"))?;
    let backfill = Backfill::plan_observed(&library, progress)
        .map_err(|error| format!("Could not read the links: {error}"))?;
    progress
        .start("Preparing the summary", None)
        .map_err(|error| error.to_string())?;
    let run = backfill
        .run_observed(&mut library, false, progress)
        .map_err(|error| format!("Could not plan the changes: {error}"))?;
    progress.check().map_err(|error| error.to_string())?;
    eprintln!(
        "lightroom: backfill dry run of {} in {:.1}s",
        photos(run.report.photos),
        started.elapsed().as_secs_f32()
    );
    Ok((backfill, run.report))
}

/// Reads `catalog` and matches its photos against the catalog at `target`.
fn read_plan(
    catalog: &Path,
    target: &Path,
    progress: &ReadObserver<'_>,
) -> Result<Matched, String> {
    let started = std::time::Instant::now();
    let lightroom = Catalog::read_observed(catalog, progress).map_err(|error| error.to_string())?;
    progress
        .start("Opening the archive", None)
        .map_err(|error| error.to_string())?;
    let library =
        Library::open(target).map_err(|error| format!("Could not open the archive: {error}"))?;
    let plan = Plan::new_observed(lightroom, &library, progress)
        .map_err(|error| format!("Could not match the photos: {error}"))?;
    eprintln!(
        "lightroom: read {} ({} images) in {:.1}s",
        catalog.display(),
        plan.catalog.images.len(),
        started.elapsed().as_secs_f32()
    );
    progress
        .start("Checking volumes that aren't connected", None)
        .map_err(|error| error.to_string())?;
    let volumes = offline_volumes(&library);
    progress.check().map_err(|error| error.to_string())?;
    Ok((plan, volumes))
}

/// The volumes that are not connected, by name (#227 step 5).
fn offline_volumes(library: &Library) -> Vec<(VolumeId, String)> {
    lightroom_import::roots::offline_volumes(library)
        .map(|volumes| {
            volumes
                .into_iter()
                .map(|volume| (volume.id, volume.display_name()))
                .collect()
        })
        .unwrap_or_default()
}

/// Choose…'s choices: a folder, or one of `volumes`. None without
/// volumes: Choose… then picks a folder straight away.
fn root_choices(volumes: &[(VolumeId, String)]) -> Vec<DropdownItem> {
    if volumes.is_empty() {
        return Vec::new();
    }
    let item = |label: String, id: String| DropdownItem {
        label: label.into(),
        id: id.into(),
        removable: false,
    };
    std::iter::once(item("Folder…".to_owned(), "folder".to_owned()))
        .chain(volumes.iter().map(|(id, name)| {
            item(
                format!("This root is on {name}"),
                format!("volume-{}", id.value()),
            )
        }))
        .collect()
}

/// The volume of a `volume-<id>` choice.
fn chosen_volume(choice: &str) -> Option<VolumeId> {
    choice
        .strip_prefix("volume-")?
        .parse()
        .ok()
        .map(VolumeId::from_catalog)
}

fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::from(Rc::new(VecModel::from(rows)))
}

fn number(count: u64) -> String {
    group_digits(usize::try_from(count).unwrap_or(usize::MAX))
}

fn photos(count: u64) -> String {
    match count {
        1 => "1 photo".to_owned(),
        count => format!("{} photos", number(count)),
    }
}

fn counted(count: u64, one: &str, many: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        count => format!("{} {many}", number(count)),
    }
}

/// `one` when `count` is 1, else `many`: a row's detail after its count.
fn plural<'a>(count: u64, one: &'a str, many: &'a str) -> &'a str {
    if count == 1 { one } else { many }
}

fn title_photos(count: u64) -> String {
    match count {
        1 => "1 Photo".to_owned(),
        count => format!("{} Photos", number(count)),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Why there is nothing to import, or `None`.
fn problem(report: Option<&Report>) -> Option<String> {
    let report = report?;
    (report.matched() == 0).then(|| {
        if report.importable == 0 {
            "The catalog has no RAW photos to import.".to_owned()
        } else {
            "None of its RAW photos was found. Choose the folders they moved to.".to_owned()
        }
    })
}

fn policy_note(policy: Policy) -> &'static str {
    match policy {
        Policy::FillEmpty => "Lightroom's values fill only the fields that are empty here.",
        Policy::TakeLightroom => {
            "Lightroom's values replace ours where Lightroom has one; an empty Lightroom field \
             never clears ours."
        }
        Policy::KeepOurs => {
            "Photos whose values differ from Lightroom's are left as they are; the others are \
             filled."
        }
    }
}

fn count(label: &str, value: u64, detail: impl Into<SharedString>) -> LightroomCount {
    LightroomCount {
        label: label.into(),
        value: number(value).into(),
        detail: detail.into(),
    }
}

fn counts(report: &Report) -> Vec<LightroomCount> {
    let mut rows = vec![
        count(
            "In the catalog",
            report.lightroom_images,
            plural(
                report.lightroom_images,
                "photo or video",
                "photos and videos",
            ),
        ),
        count(
            "RAW photos",
            report.importable,
            "in the formats this app opens",
        ),
    ];
    if report.unsupported_total() > 0 {
        let formats: Vec<String> = report
            .unsupported
            .iter()
            .take(4)
            .map(|(extension, images)| format!("{} {}", extension.to_uppercase(), number(*images)))
            .collect();
        let more = if report.unsupported.len() > 4 {
            ", …"
        } else {
            ""
        };
        rows.push(count(
            "Other formats",
            report.unsupported_total(),
            format!("not imported: {}{more}", formats.join(", ")),
        ));
    }
    let imported_copies = report.copies.len() as u64;
    if imported_copies > 0 {
        rows.push(count(
            "Virtual copies",
            imported_copies,
            "will import as versions",
        ));
    }
    let skipped_copies = report.virtual_copies.saturating_sub(imported_copies);
    if skipped_copies > 0 {
        rows.push(count(
            "Skipped copies",
            skipped_copies,
            "master not matched",
        ));
    }
    rows.push(count(
        "Found on disk",
        report.matched_on_disk,
        "matched by path",
    ));
    if report.matched_in_catalog > 0 {
        rows.push(count(
            "Offline",
            report.matched_in_catalog,
            "known to this archive, on a volume that is not mounted",
        ));
    }
    if report.matched_offline > 0 {
        rows.push(count(
            "Imported as offline",
            report.matched_offline,
            "new, on volumes that are not connected",
        ));
    }
    rows.push(count(
        "Missing",
        report.missing,
        match report.missing {
            0 => "",
            1 => "not found: choose the folder it moved to",
            _ => "not found: choose the folders they moved to",
        },
    ));
    if report.new_photos > 0 {
        rows.push(count(
            "New to this archive",
            report.new_photos,
            plural(
                report.new_photos,
                "added; its folder joins FOLDERS",
                "added; their folders join FOLDERS",
            ),
        ));
    }
    rows.push(previews_count(&report.previews));
    rows.push(count(
        "Will change",
        report.photos_changing,
        plural(report.photos_changing, "photo", "photos"),
    ));
    rows.push(count(
        "Different values",
        report.photos_with_conflicts,
        plural(
            report.photos_with_conflicts,
            "photo whose values differ from Lightroom's",
            "photos whose values differ from Lightroom's",
        ),
    ));
    rows
}

/// How many of the matched photos Lightroom has a preview of, to show
/// beside our develop (O in Develop).
fn previews_count(previews: &PreviewReport) -> LightroomCount {
    let detail = if !previews.found {
        "previews folder not found".to_owned()
    } else if previews.problem.is_some() {
        "previews could not be read".to_owned()
    } else if previews.missing() > 0 {
        format!("{} without one", photos(previews.missing()))
    } else {
        "the old look, shown beside ours (O in Develop)".to_owned()
    };
    count("Lightroom previews", previews.available, detail)
}

/// The dry run's note on Lightroom's previews: why there are none, or
/// which matched photos have none.
fn previews_note(previews: &PreviewReport) -> Option<String> {
    let folder = previews
        .folder
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !previews.found {
        return Some(format!(
            "Lightroom previews: “{folder}” is not beside the catalog, so no photo will have \
             Lightroom's look to compare with."
        ));
    }
    if let Some(problem) = &previews.problem {
        return Some(format!(
            "Lightroom previews: “{folder}” could not be read ({problem})."
        ));
    }
    if previews.missing() == 0 {
        return None;
    }
    let names: Vec<&str> = previews
        .without
        .iter()
        .map(|path| path.rsplit('/').next().unwrap_or(path))
        .collect();
    let more = if previews.missing() > names.len() as u64 {
        ", …"
    } else {
        ""
    };
    Some(format!(
        "Lightroom previews: Lightroom has no preview of {} (never rendered, or its file is \
         gone), so {} no Lightroom look to compare with: {}{more}.",
        photos(previews.missing()),
        if previews.missing() == 1 {
            "it has"
        } else {
            "they have"
        },
        names.join(", "),
    ))
}

fn root_status(root: &lightroom_import::RootReport) -> String {
    if let Some(volume) = &root.offline_volume {
        let mut status = format!("{volume}: not connected");
        if root.offline > 0 {
            status.push_str(&format!(
                "; {} will be imported as offline",
                photos(root.offline)
            ));
        }
        let known = root.matched.saturating_sub(root.offline);
        if known > 0 {
            status.push_str(&format!("; {} already in this archive", photos(known)));
        }
        return status;
    }
    let found = format!("{} of {} found", number(root.matched), number(root.images));
    if root.folder_found {
        found
    } else {
        format!("{found}, folder not found")
    }
}

fn notes(report: &Report) -> Vec<String> {
    let mut notes = report.warnings.clone();
    notes.extend(previews_note(&report.previews));
    if report.matched_offline > 0 {
        notes.push(
            "Photos imported as offline show Lightroom's previews as their thumbnails until \
             their volume is connected; the first scan after that reads them and keeps \
             everything imported."
                .to_owned(),
        );
    }
    notes.push(
        if report.develop.is_some() {
            "Develop settings are a starting point made with this app's own tools, not a copy \
             of Lightroom's look: each photo keeps a report of what was carried and what was \
             not (Info panel)."
        } else {
            "Develop settings are imported only with Import develop settings below."
        }
        .to_owned(),
    );
    if !report.copies.is_empty() {
        notes.push(
            "Virtual copies keep their own develop settings and collection places. \
            The master's flag, stars and colour label follow the selected policy. \
            Keywords from the master and copies are combined before applying that policy."
                .to_owned(),
        );
    }
    notes.push(
        if report.develop.is_some() {
            "Lightroom's previews are not copied now. Each is read once into this app's cache, \
             when first needed: right after the import for a photo given develop settings \
             whose original is connected, to measure its ΔE; otherwise when O in Develop first \
             shows it beside our develop. Undo takes the import back as one step."
        } else {
            "Lightroom's previews are not copied now but read once, when O in Develop first \
             shows one beside our develop. Undo takes the import back as one step."
        }
        .to_owned(),
    );
    notes
}

/// The dry run's DEVELOP SETTINGS rows (#319).
fn develop_rows(section: &DevelopSection) -> Vec<LightroomCount> {
    if !section.scanned {
        return vec![count("Reading", 0, "the develop settings of every photo…")];
    }
    let mut rows = vec![count(
        "With settings",
        section.with_settings,
        plural(
            section.with_settings,
            "matched photo edited in Lightroom",
            "matched photos edited in Lightroom",
        ),
    )];
    if section.kept_edited > 0 {
        rows.push(count(
            "Edited here",
            section.kept_edited,
            plural(
                section.kept_edited,
                "keeps its edits (not imported)",
                "keep their edits (not imported)",
            ),
        ));
    }
    if section.overwritten > 0 {
        rows.push(count(
            "Edits replaced",
            section.overwritten,
            plural(
                section.overwritten,
                "photo edited here takes Lightroom's",
                "photos edited here take Lightroom's",
            ),
        ));
    }
    rows.push(count(
        "Will import",
        section.will_import,
        plural(section.will_import, "photo's develop", "photos' develops"),
    ));
    let mut carried = Vec::new();
    if section.crops > 0 {
        carried.push(counted(section.crops, "crop", "crops"));
    }
    if section.masks > 0 {
        carried.push(format!(
            "{} on {}",
            counted(section.masks, "mask", "masks"),
            photos(section.with_masks)
        ));
    }
    if section.spots > 0 {
        carried.push(format!(
            "{} on {}",
            counted(section.spots, "spot", "spots"),
            photos(section.with_spots)
        ));
    }
    if !carried.is_empty() {
        rows.push(LightroomCount {
            label: "Carried".into(),
            value: SharedString::default(),
            detail: carried.join(", ").into(),
        });
    }
    let fields = section.fields.iter().fold((0, 0, 0), |sum, field| {
        (
            sum.0 + u64::from(field.mapped > 0),
            sum.1 + u64::from(field.approximated > 0),
            sum.2 + u64::from(field.skipped > 0),
        )
    });
    if section.will_import > 0 {
        rows.push(LightroomCount {
            label: "Fields".into(),
            value: number(section.fields.len() as u64).into(),
            detail: format!(
                "{} mapped, {} approximated, {} skipped somewhere",
                number(fields.0),
                number(fields.1),
                number(fields.2)
            )
            .into(),
        });
    }
    if let Some((line, most)) = section.not_carried.first() {
        let kinds = section.not_carried.len() as u64;
        rows.push(count(
            "Not carried",
            kinds,
            match kinds {
                1 => format!("{line}: {}", photos(*most)),
                _ => format!("kinds; most often {line}: {}", photos(*most)),
            },
        ));
    }
    if section.at_defaults > 0 {
        rows.push(count(
            "At defaults",
            section.at_defaults,
            "nothing to bring",
        ));
    }
    if section.unreadable > 0 {
        rows.push(count(
            "Unreadable",
            section.unreadable,
            plural(section.unreadable, "photo's settings", "photos' settings"),
        ));
    }
    rows
}

/// DEVELOP SETTINGS' details: what is not carried and in how many photos,
/// then each Lightroom field's outcome.
fn develop_details(section: &DevelopSection) -> Vec<String> {
    let mut details: Vec<String> = section
        .not_carried
        .iter()
        .map(|(line, count)| format!("Not carried: {line}: {}", photos(*count)))
        .collect();
    details.extend(section.fields.iter().map(|field| {
        let outcomes: Vec<String> = [
            (field.mapped, "mapped"),
            (field.approximated, "approximated"),
            (field.skipped, "skipped"),
        ]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, how)| format!("{} {how}", number(count)))
        .collect();
        format!("{}: {}", field.field, outcomes.join(", "))
    }));
    details
}

/// What the develop policy does, and whether it is the overwrite warning.
fn develop_note(section: &DevelopSection) -> (String, bool) {
    match section.policy {
        DevelopPolicy::Unedited => (
            "Photos already edited here keep their edits; the others start from Lightroom's \
             develop."
                .to_owned(),
            false,
        ),
        DevelopPolicy::Overwrite if section.scanned && section.overwritten > 0 => (
            format!(
                "Replaces the edits of {} edited here with Lightroom's develop. Undo brings \
                 them back.",
                photos(section.overwritten)
            ),
            true,
        ),
        DevelopPolicy::Overwrite => (
            "Photos edited here would take Lightroom's develop, replacing their edits; none \
             are edited here now."
                .to_owned(),
            false,
        ),
    }
}

/// The dry run's COLLECTIONS AND KEYWORDS rows.
fn tree_rows(tree: &TreeReport) -> Vec<LightroomCount> {
    let placement = &tree.placement;
    let levels = if tree.depth > 1 {
        format!(", up to {} levels deep", tree.depth)
    } else {
        String::new()
    };
    // Those on photos in Lightroom and their parents, and with the
    // option the unused ones too.
    let mut rows = vec![count(
        "Keywords",
        placement.keywords_created + placement.keywords_reused,
        format!(
            "{} new here, {} already here{levels}",
            number(placement.keywords_created),
            number(placement.keywords_reused)
        ),
    )];
    if tree.keywords_unused > 0 {
        rows.push(count(
            "Unused keywords",
            tree.keywords_unused,
            if tree.unused_included {
                "on no photo in Lightroom; imported too"
            } else {
                "on no photo in Lightroom; not imported"
            },
        ));
    }
    if tree.keywords_with_synonyms > 0 {
        rows.push(count(
            "With synonyms",
            tree.keywords_with_synonyms,
            plural(
                tree.keywords_with_synonyms,
                "keyword; its synonyms come too",
                "keywords; their synonyms come too",
            ),
        ));
    }
    rows.push(count(
        "Collections",
        tree.collections,
        format!(
            "in {}, {} empty; {} new here, {}",
            counted(tree.sets, "set", "sets"),
            number(tree.empty_collections),
            number(placement.collections_created),
            counted(placement.sets_created, "new set", "new sets")
        ),
    ));
    if tree.quick_photos > 0 {
        rows.push(count(
            "Quick Collection",
            tree.quick_photos,
            format!(
                "{}, as “{}”",
                plural(tree.quick_photos, "photo", "photos"),
                lightroom_import::QUICK_COLLECTION
            ),
        ));
    }
    rows.extend(placement_tail(placement));
    rows.extend(smart_row(tree));
    rows
}

/// Smart collections (#228 step 5): imported with their rules when every
/// rule has an equivalent here.
fn smart_row(tree: &TreeReport) -> Option<LightroomCount> {
    let imported = tree.smart_imported.len() as u64;
    let skipped = tree.smart_skipped.len() as u64;
    (imported + skipped > 0).then(|| {
        count(
            "Smart collections",
            imported + skipped,
            if skipped == 0 {
                format!("{} imported with their rules", number(imported))
            } else {
                format!(
                    "{} imported, {} skipped; listed in the details",
                    number(imported),
                    number(skipped)
                )
            },
        )
    })
}

fn smart_details(tree: &TreeReport) -> Vec<String> {
    if tree.smart_skipped.is_empty() {
        return Vec::new();
    }
    let mut details = vec![
        "Smart collections skipped, with the first rule that has no equivalent here:".to_owned(),
    ];
    details.extend(
        tree.smart_skipped
            .iter()
            .map(|(path, unmapped)| format!("    {path}: {unmapped}")),
    );
    details
}

/// What placing the tree does: the rows of the backfill's section, and the
/// last of the import's.
fn placement_rows(counts: &TreeCounts) -> Vec<LightroomCount> {
    let mut rows = vec![
        count(
            "New keywords",
            counts.keywords_created,
            format!("{} already here", number(counts.keywords_reused)),
        ),
        count(
            "New collections",
            counts.collections_created,
            format!(
                "and {}; {} already here",
                counted(counts.sets_created, "set", "sets"),
                number(counts.collections_reused)
            ),
        ),
    ];
    rows.extend(placement_tail(counts));
    rows
}

fn placement_tail(counts: &TreeCounts) -> Vec<LightroomCount> {
    let mut rows = vec![count(
        "Added to collections",
        counts.memberships_added,
        plural(
            counts.memberships_added,
            "photo membership",
            "photo memberships",
        ),
    )];
    if counts.photos_keywords_changed > 0 {
        rows.push(count(
            "Keywords changing",
            counts.photos_keywords_changed,
            plural(counts.photos_keywords_changed, "photo", "photos"),
        ));
    }
    if counts.keywords_deleted > 0 {
        rows.push(count(
            "Flat keywords tidied",
            counts.keywords_deleted,
            plural(
                counts.keywords_deleted,
                "top-level copy of a nested keyword, removed",
                "top-level copies of nested keywords, removed",
            ),
        ));
    }
    if counts.collections_renamed > 0 {
        rows.push(count(
            "Renamed",
            counts.collections_renamed,
            plural(
                counts.collections_renamed,
                "set or collection named “… (Lightroom)”",
                "sets or collections named “… (Lightroom)”",
            ),
        ));
    }
    rows
}

/// The import's details, behind the section's disclosure.
fn tree_details(tree: &TreeReport) -> Vec<String> {
    let mut details = Vec::new();
    if tree.memberships_not_imported > 0 {
        details.push(format!(
            "{} of images not imported (other formats or missing originals) are \
             left out; their collections are created all the same.",
            counted(tree.memberships_not_imported, "membership", "memberships")
        ));
    }
    if !tree.renamed_keywords.is_empty() {
        details.push(
            "Keywords with characters used for paths here (, ; > › |) are renamed:".to_owned(),
        );
        details.extend(
            tree.renamed_keywords
                .iter()
                .map(|(from, to)| format!("    {from}  →  {to}")),
        );
    }
    details.extend(smart_details(tree));
    if tree.renamed_keywords.len() + tree.smart_skipped.len() >= TreeReport::LISTED {
        details.push(format!("Lists stop at {} names each.", TreeReport::LISTED));
    }
    details
}

fn backfill_counts(report: &BackfillReport) -> Vec<LightroomCount> {
    let mut rows = vec![
        count(
            "Linked photos",
            report.photos,
            "imported from Lightroom before collections and keywords",
        ),
        count(
            "Will change",
            report.photos_changed,
            plural(
                report.photos_changed,
                "photo whose keywords or collections change",
                "photos whose keywords or collections change",
            ),
        ),
    ];
    if report.not_readded > 0 {
        rows.push(count(
            "Not added back",
            report.not_readded,
            plural(
                report.not_readded,
                "keyword removed from its photo since stays removed",
                "keywords removed from their photos since stay removed",
            ),
        ));
    }
    rows
}

fn backfill_notes(report: &BackfillReport) -> Vec<String> {
    let mut notes = Vec::new();
    for source in &report.sources {
        let name = file_name(&source.catalog_path);
        notes.push(match (&source.problem, source.read) {
            (_, true) => format!(
                "{name} was read (read only) to tell names containing “/” or “|” from nesting, \
                 and for synonyms and export settings."
            ),
            (Some(problem), false) => format!(
                "{name} could not be read ({problem}): the stored paths are split at “/” and \
                 “|”, and synonyms and export settings are not known."
            ),
            (None, false) => format!(
                "{name} is not at its recorded place: the stored paths are split at “/” and \
                 “|”, and synonyms and export settings are not known. Collection paths that \
                 were split are listed in the details."
            ),
        });
    }
    notes.push(
        "Empty collections and sets and smart collections were not stored with the links, so \
         they are not created; importing the catalog again brings them. Undo takes this back \
         as one step."
            .to_owned(),
    );
    notes
}

fn backfill_details(report: &BackfillReport) -> Vec<String> {
    let mut details = Vec::new();
    for source in report
        .sources
        .iter()
        .filter(|source| source.split_total > 0)
    {
        details.push(if source.read {
            format!(
                "{}: {} found more than once in it, or no longer there; placed by name:",
                file_name(&source.catalog_path),
                counted(source.split_total, "path", "paths")
            )
        } else {
            format!(
                "{}: {} split at “/”, which may be names containing it:",
                file_name(&source.catalog_path),
                counted(source.split_total, "collection path", "collection paths")
            )
        });
        details.extend(source.split.iter().map(|path| format!("    {path}")));
        if source.split_total > source.split.len() as u64 {
            details.push("    …".to_owned());
        }
    }
    details
}

/// Why the backfill has nothing to apply, or `None`.
fn backfill_problem(report: Option<&BackfillReport>) -> Option<String> {
    let report = report?;
    (report.photos == 0).then(|| {
        "Nothing to apply: every photo imported from Lightroom already has its collections and \
         keywords."
            .to_owned()
    })
}

/// ", 12 keywords and 3 collections new" for the status line, or "".
fn tree_summary(counts: &TreeCounts) -> String {
    let collections = counts.collections_created + counts.sets_created + counts.smart_created;
    if counts.keywords_created + collections == 0 {
        return String::new();
    }
    format!(
        ", {} and {} new",
        counted(counts.keywords_created, "keyword", "keywords"),
        counted(collections, "collection", "collections")
    )
}

fn wake_notifier(app: slint::Weak<AppWindow>, pending: Arc<AtomicBool>) -> impl Fn() + Send {
    move || {
        if pending.swap(true, Ordering::AcqRel) {
            return;
        }
        let woken = app.upgrade_in_event_loop(|app| app.global::<LightroomState>().invoke_wake());
        if woken.is_err() {
            // No event loop (headless tests): the owner drains explicitly.
            pending.store(false, Ordering::Release);
        }
    }
}

/// Hands a finished import to the grid (one undo step) and closes the
/// dialog; anything else updates the dialog. Returns the photos whose
/// develop settings the import brought (#319), for Develop to reload.
pub fn finish(
    controller: &RefCell<LightroomController>,
    library: &RefCell<LibraryController>,
    finished: Option<Finished>,
) -> Vec<PhotoId> {
    let mut developed = Vec::new();
    let message = match finished {
        None => return developed,
        Some(Finished::Imported(applied)) => {
            let recorded = library.borrow_mut().lightroom_imported(&applied.outcome);
            developed = applied
                .outcome
                .develop
                .iter()
                .map(|member| member.photo.clone())
                .collect();
            controller.borrow_mut().imported(&applied, recorded)
        }
        Some(Finished::Backfilled(run)) => {
            let recorded = library.borrow_mut().lightroom_backfilled(&run.change);
            controller.borrow_mut().backfilled(&run, recorded)
        }
    };
    library.borrow_mut().report(message);
    developed
}

pub fn install(
    app: &AppWindow,
    library: &Rc<RefCell<LibraryController>>,
    editor: &Rc<Editor>,
) -> Rc<RefCell<LightroomController>> {
    // The UI writes while an import runs in the background; during its
    // write step those writes fail at once, saying why, instead of
    // freezing the UI for the busy timeout (#364).
    let registry = &editor.commands;
    let target = library.borrow().catalog_path().map(Path::to_path_buf);
    if let Some(path) = &target {
        catalog_sqlite::fail_fast_during_long_writes(path);
    }
    let controller = Rc::new(RefCell::new(LightroomController::new(app, target)));
    controller.borrow_mut().catalog_writing = registry.catalog_writing();
    let state = app.global::<LightroomState>();
    crate::commands::lightroom::register(registry, app);

    let (lightroom, weak) = (Rc::clone(&controller), app.as_weak());
    let catalog_library = Rc::clone(library);
    state.on_open(move || {
        if let Err(error) = catalog_library.borrow_mut().commit_pending_edit() {
            eprintln!("lightroom: {error}");
        }
        let (lightroom, weak) = (Rc::clone(&lightroom), weak.clone());
        slint::spawn_local(async move {
            match picker::pick_lightroom_catalog().await {
                Ok(Some(catalog)) => lightroom.borrow_mut().open(catalog),
                Ok(None) => {}
                Err(error) => {
                    if let Some(app) = weak.upgrade() {
                        app.global::<LightroomState>()
                            .set_problem(error.clone().into());
                    }
                    eprintln!("lightroom: {error}");
                }
            }
        })
        .expect("the UI event loop is running");
    });
    let (lightroom, catalog_library) = (Rc::clone(&controller), Rc::clone(library));
    state.on_use_catalog(move |path| {
        if let Err(error) = catalog_library.borrow_mut().commit_pending_edit() {
            eprintln!("lightroom: {error}");
        }
        lightroom.borrow_mut().open(PathBuf::from(path.as_str()));
    });
    let lightroom = Rc::clone(&controller);
    state.on_choose_root(move |index| {
        let Ok(root) = usize::try_from(index) else {
            return;
        };
        let Some((name, folder)) = lightroom.borrow().root_folder(root) else {
            return;
        };
        let start = folder
            .ancestors()
            .find(|folder| folder.is_dir())
            .map(Path::to_path_buf);
        let lightroom = Rc::clone(&lightroom);
        slint::spawn_local(async move {
            match picker::pick_replacement_root(&name, start.as_deref()).await {
                Ok(Some(folder)) => lightroom.borrow_mut().remap(root, Some(folder)),
                Ok(None) => {}
                Err(error) => eprintln!("lightroom: {error}"),
            }
        })
        .expect("the UI event loop is running");
    });
    let lightroom = Rc::clone(&controller);
    state.on_use_root(move |index, folder| {
        if let Ok(root) = usize::try_from(index) {
            lightroom
                .borrow_mut()
                .remap(root, Some(PathBuf::from(folder.as_str())));
        }
    });
    let lightroom = Rc::clone(&controller);
    state.on_choose_root_volume(move |index, choice| {
        if let (Ok(root), Some(volume)) = (usize::try_from(index), chosen_volume(&choice)) {
            lightroom.borrow_mut().remap_volume(root, volume);
        }
    });
    let lightroom = Rc::clone(&controller);
    state.on_reset_root(move |index| {
        if let Ok(root) = usize::try_from(index) {
            lightroom.borrow_mut().remap(root, None);
        }
    });
    let (lightroom, catalog_library) = (Rc::clone(&controller), Rc::clone(library));
    state.on_open_backfill(move || {
        if let Err(error) = catalog_library.borrow_mut().commit_pending_edit() {
            eprintln!("lightroom: {error}");
        }
        lightroom.borrow_mut().open_backfill();
    });
    let lightroom = Rc::clone(&controller);
    state.on_policy_changed(move || lightroom.borrow_mut().policy_changed());
    let (lightroom, weak) = (Rc::clone(&controller), app.as_weak());
    state.on_unused_changed(move || {
        if let Some(app) = weak.upgrade() {
            let include = app.global::<LightroomState>().get_include_unused();
            lightroom.borrow_mut().set_unused_keywords(include);
        }
    });
    let (lightroom, weak) = (Rc::clone(&controller), app.as_weak());
    state.on_develop_changed(move || {
        if let Some(app) = weak.upgrade() {
            let on = app.global::<LightroomState>().get_import_develop();
            lightroom.borrow_mut().set_import_develop(on);
        }
    });
    let lightroom = Rc::clone(&controller);
    state.on_develop_policy_changed(move || lightroom.borrow_mut().develop_policy_changed());
    let lightroom = Rc::clone(&controller);
    state.on_start_import(move || lightroom.borrow_mut().start_import());
    let lightroom = Rc::clone(&controller);
    state.on_close_dialog(move || lightroom.borrow_mut().close_dialog());
    let lightroom = Rc::clone(&controller);
    state.on_cancel_import(move || lightroom.borrow_mut().cancel_import());
    let lightroom = Rc::clone(&controller);
    state.on_show_dialog(move || lightroom.borrow_mut().show_dialog());
    let lightroom = Rc::clone(&controller);
    state.on_dismiss_status(move || lightroom.borrow_mut().dismiss_status());
    let lightroom = Rc::clone(&controller);
    state.on_ask_cancel(move |kind, command, params| {
        let pending = match kind.as_str() {
            "quit" => Pending::Quit,
            _ => Pending::Command(command.into(), params.into()),
        };
        lightroom.borrow_mut().ask_cancel(pending)
    });
    let (lightroom, weak) = (Rc::clone(&controller), app.as_weak());
    state.on_answer_confirm(move |cancel| {
        lightroom.borrow_mut().answer_confirm(cancel);
        // Finished while asking: nothing to wait for.
        let ready = lightroom.borrow_mut().take_ready();
        if let Some(app) = weak.upgrade() {
            go_on(&app, ready);
        }
    });
    register_quit(app, registry, &controller, library);
    let (lightroom, catalog_library) = (Rc::clone(&controller), Rc::clone(library));
    let editor = Rc::downgrade(editor);
    let weak = app.as_weak();
    state.on_wake(move || {
        if let Some(editor) = editor.upgrade()
            && editor.cropping()
        {
            // Even a metadata-only import must discard an in-flight crop
            // before drain reopens editing after the write.
            editor.refuse_paused_edit();
        }
        let developed = crate::slow_turns::timed("the Lightroom import's results", || {
            let finished = lightroom.borrow_mut().drain();
            finish(&lightroom, &catalog_library, finished)
        });
        if let Some(editor) = editor.upgrade()
            && !developed.is_empty()
        {
            crate::settings_changed(&catalog_library, &editor, &developed);
        }
        let ready = lightroom.borrow_mut().take_ready();
        if let Some(app) = weak.upgrade() {
            go_on(&app, ready);
        }
    });
    controller
}

/// Quits or switches catalogs once a cancelled import has rolled back.
fn go_on(app: &AppWindow, ready: Option<Pending>) {
    match ready {
        None => {}
        Some(Pending::Quit) => quit(app),
        // A Dock Quit or logout that arrived before its `app.quit` ran
        // wins over the catalog command, as in `ask_cancel` (#371).
        Some(Pending::Command(..)) if crate::quit_event::waiting() > 0 => {
            eprintln!("archives: switch dropped, a quit request is waiting");
            quit(app);
        }
        Some(Pending::Command(command, params)) => app
            .global::<crate::Commands>()
            .invoke_run(command.into(), params.into()),
    }
}

/// Ends the event loop; the app then shuts down as usual. The headless
/// checks only count it.
fn quit(app: &AppWindow) {
    app.global::<LightroomState>().set_quit_requested(true);
    crate::quit_event::reply(true);
    if crate::test_support::enabled() {
        return;
    }
    if let Err(error) = crate::quit::exit_event_loop(crate::quit::Ending::Quit) {
        eprintln!("quit: {error}");
    }
}

/// `app.quit` (the app menu's Quit, #364) and the window's close button:
/// while a Lightroom import runs, Cancel import? first.
fn register_quit(
    app: &AppWindow,
    registry: &crate::commands::Registry,
    controller: &Rc<RefCell<LightroomController>>,
    library: &Rc<RefCell<LibraryController>>,
) {
    let (lightroom, weak) = (Rc::clone(controller), app.as_weak());
    let quit_library = Rc::clone(library);
    registry.register(
        crate::commands::CommandSpec::new(
            "app.quit",
            "Quit",
            "Quits the app. While a Lightroom import runs, asks Cancel import? first; \
             cancelling rolls the import back, then quits.",
        ),
        || true,
        move |_, _| {
            quit_library.borrow().trash_idle()?;
            let asked = lightroom.borrow_mut().ask_cancel(Pending::Quit);
            if !asked && let Some(app) = weak.upgrade() {
                quit(&app);
            }
            Ok(())
        },
    );
    let lightroom = Rc::clone(controller);
    let (library, weak) = (Rc::clone(library), app.as_weak());
    app.window().on_close_requested(move || {
        if let Err(error) = library.borrow().trash_idle() {
            if let Some(app) = weak.upgrade() {
                app.global::<crate::LibraryState>()
                    .set_status_label(error.into());
            }
            slint::CloseRequestResponse::KeepWindowShown
        } else if lightroom.borrow_mut().ask_cancel(Pending::Quit) {
            slint::CloseRequestResponse::KeepWindowShown
        } else {
            if let Err(error) = crate::about::close() {
                eprintln!("close About: {error}");
            }
            if !crate::test_support::enabled() {
                crate::quit::quitting();
            }
            slint::CloseRequestResponse::HideWindow
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_are_grouped_and_pluralised() {
        assert_eq!(photos(1), "1 photo");
        assert_eq!(photos(24_904), "24,904 photos");
        assert_eq!(title_photos(96), "96 Photos");
        assert_eq!(title_photos(1), "1 Photo");
    }

    #[test]
    fn a_count_of_one_reads_in_the_singular() {
        let tree = TreeReport {
            keywords_with_synonyms: 1,
            quick_photos: 1,
            placement: TreeCounts {
                memberships_added: 1,
                photos_keywords_changed: 1,
                keywords_deleted: 1,
                collections_renamed: 1,
                ..TreeCounts::default()
            },
            ..TreeReport::default()
        };
        let backfill = BackfillReport {
            photos_changed: 1,
            not_readded: 1,
            ..BackfillReport::default()
        };
        let details: Vec<String> = tree_rows(&tree)
            .into_iter()
            .chain(backfill_counts(&backfill))
            .filter(|row| row.value == "1")
            .map(|row| row.detail.to_string())
            .collect();
        assert_eq!(
            details,
            [
                "keyword; its synonyms come too",
                "photo, as “Quick Collection (Lightroom)”",
                "photo membership",
                "photo",
                "top-level copy of a nested keyword, removed",
                "set or collection named “… (Lightroom)”",
                "photo whose keywords or collections change",
                "keyword removed from its photo since stays removed",
            ]
        );
        let many = TreeReport {
            keywords_with_synonyms: 2,
            ..TreeReport::default()
        };
        assert!(
            tree_rows(&many)
                .iter()
                .any(|row| row.detail == "keywords; their synonyms come too")
        );
    }

    #[test]
    fn every_policy_explains_itself() {
        for policy in Policy::ALL {
            assert!(!policy_note(policy).is_empty());
        }
    }

    /// A worker that stands in for a file check stuck on a dead share: it
    /// ignores cancellation and ends only when `release` is dropped.
    fn stuck(importing: bool) -> (Running, std::sync::mpsc::Sender<()>) {
        let (release, blocked) = std::sync::mpsc::channel::<()>();
        let thread = std::thread::spawn(move || {
            let _ = blocked.recv();
            Done::Planned(Err("released".to_owned()))
        });
        let running = Running {
            thread,
            importing,
            cancel: Arc::new(AtomicBool::new(false)),
            progress: Arc::new(Mutex::new(None)),
            started: std::time::Instant::now(),
        };
        (running, release)
    }

    #[test]
    fn quitting_does_not_wait_for_a_stuck_read() {
        let mut controller = LightroomController::with_app(slint::Weak::default(), None);
        let (running, release) = stuck(false);
        let cancel = Arc::clone(&running.cancel);
        controller.running = Some(running);
        let mut releases = vec![release];
        for _ in 0..3 {
            let (earlier, release) = stuck(false);
            controller.cancelled.push(earlier.thread);
            releases.push(release);
        }
        // Released after a second, so waiting fails the check, not hangs.
        let watchdog = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(1));
            drop(releases);
        });
        let started = std::time::Instant::now();
        controller.shutdown();
        assert!(
            started.elapsed() < std::time::Duration::from_millis(500),
            "quitting waited for a read"
        );
        assert!(cancel.load(Ordering::Relaxed));
        assert!(controller.running.is_none() && controller.cancelled.is_empty());
        watchdog.join().unwrap();
    }

    /// Quitting is asked first (#364), so shutdown cancels a running
    /// import and waits for its rollback; the backfill's write finishes.
    #[test]
    fn quitting_cancels_an_import_and_waits_for_its_rollback() {
        for backfilling in [false, true] {
            let mut controller = LightroomController::with_app(slint::Weak::default(), None);
            controller.backfilling = backfilling;
            let (running, release) = stuck(true);
            let cancel = Arc::clone(&running.cancel);
            controller.running = Some(running);
            let started = std::time::Instant::now();
            let released = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(200));
                drop(release);
            });
            controller.shutdown();
            assert!(started.elapsed() >= std::time::Duration::from_millis(200));
            assert_eq!(cancel.load(Ordering::Relaxed), !backfilling);
            released.join().unwrap();
        }
    }
}
