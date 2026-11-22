//! File ▸ Import Lightroom Catalog… (#185): imports the metadata of a
//! Lightroom Classic catalog — flags, star ratings, colour labels,
//! keywords, title, caption, creator and copyright — into the Library's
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

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use catalog_sqlite::Library;
use lightroom_import::{Applied, Catalog, Plan, Policy, PreviewReport, Report, color_name};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::library::{LibraryController, group_digits, picker};
use crate::{AppWindow, LightroomCount, LightroomField, LightroomRoot, LightroomState};

/// What the background thread did. Moved once, from the worker thread to
/// the UI thread, so its size does not matter.
#[allow(clippy::large_enum_variant)]
enum Done {
    /// Read and matched, or matched again after a root moved.
    Planned(Result<Plan, String>),
    Imported(Plan, Result<Applied, String>),
}

struct Running {
    thread: JoinHandle<Done>,
    /// Importing (the dialog cannot close) rather than reading.
    importing: bool,
}

pub struct LightroomController {
    app: slint::Weak<AppWindow>,
    /// The Library's catalog, imported into on a connection of its own.
    target: Option<PathBuf>,
    source: Option<PathBuf>,
    plan: Option<Plan>,
    report: Option<Report>,
    policy: Policy,
    running: Option<Running>,
    wake_pending: Arc<AtomicBool>,
}

impl LightroomController {
    pub fn new(app: &AppWindow, target: Option<PathBuf>) -> Self {
        app.global::<LightroomState>()
            .set_available(target.is_some());
        Self {
            app: app.as_weak(),
            target,
            source: None,
            plan: None,
            report: None,
            policy: Policy::default(),
            running: None,
            wake_pending: Arc::new(AtomicBool::new(false)),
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
        // A read still running for a dialog closed since finishes on its
        // own; its result is dropped.
        self.running = None;
        self.plan = None;
        self.report = None;
        self.policy = Policy::default();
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
        self.spawn(false, "Reading the Lightroom catalog…", move || {
            Done::Planned(read_plan(&catalog, &target))
        });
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
        self.spawn(false, &label, move || {
            let result = Library::open(&target)
                .and_then(|library| plan.remap(root, folder, &library))
                .map(|()| plan)
                .map_err(|error| format!("Could not match the photos: {error}"));
            Done::Planned(result)
        });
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
        self.report = self.plan.as_ref().map(|plan| plan.report(policy));
        self.publish();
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

    /// Imports the dry run under the chosen policy.
    pub fn start_import(&mut self) {
        let Some(target) = self.target.clone() else {
            return;
        };
        if self.running.is_some() || problem(self.report.as_ref()).is_some() {
            return;
        }
        let Some(plan) = self.plan.take() else {
            return;
        };
        let policy = self.policy;
        let label = format!(
            "Importing {}…",
            photos(self.report.as_ref().map_or(0, Report::matched))
        );
        self.spawn(true, &label, move || {
            let result = Library::open(&target)
                .and_then(|mut library| plan.apply(policy, &mut library))
                .map_err(|error| format!("The import failed; nothing was changed: {error}"));
            Done::Imported(plan, result)
        });
    }

    pub fn close_dialog(&mut self) {
        if self
            .running
            .as_ref()
            .is_some_and(|running| running.importing)
        {
            return;
        }
        self.running = None;
        self.plan = None;
        self.report = None;
        self.source = None;
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<LightroomState>();
            state.set_dialog_open(false);
            state.set_busy(false);
            app.invoke_focus_current();
        }
    }

    fn spawn(
        &mut self,
        importing: bool,
        label: &str,
        work: impl FnOnce() -> Done + Send + 'static,
    ) {
        let notify = wake_notifier(self.app.clone(), Arc::clone(&self.wake_pending));
        let thread = std::thread::Builder::new()
            .name("lightroom-import".to_owned())
            .spawn(move || {
                let done = work();
                notify();
                done
            });
        match thread {
            Ok(thread) => {
                self.running = Some(Running { thread, importing });
                if let Some(app) = self.app.upgrade() {
                    let state = app.global::<LightroomState>();
                    state.set_busy(true);
                    state.set_importing(importing);
                    state.set_busy_label(label.into());
                }
            }
            Err(error) => self.fail(format!("Could not start: {error}")),
        }
    }

    fn fail(&mut self, problem: String) {
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<LightroomState>();
            state.set_busy(false);
            state.set_importing(false);
            state.set_problem(problem.into());
        }
    }

    /// Takes the background thread's result once it has finished: a new
    /// report, or an import for the Library to record. `None` while it
    /// runs.
    pub fn drain(&mut self) -> Option<Applied> {
        self.wake_pending.store(false, Ordering::Release);
        if !self
            .running
            .as_ref()
            .is_some_and(|running| running.thread.is_finished())
        {
            return None;
        }
        let running = self.running.take()?;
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
        }
        match done {
            Done::Planned(Ok(plan)) => {
                self.report = Some(plan.report(self.policy));
                self.plan = Some(plan);
                self.publish();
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
                    Ok(applied) => Some(applied),
                    Err(problem) => {
                        self.publish();
                        self.fail(problem);
                        None
                    }
                }
            }
        }
    }

    /// Blocks until the background thread has finished.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn wait(&mut self) -> Option<Applied> {
        while self
            .running
            .as_ref()
            .is_some_and(|running| !running.thread.is_finished())
        {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        self.drain()
    }

    /// Lets a running import finish (it is one transaction either way); a
    /// read is abandoned.
    pub fn shutdown(&mut self) {
        if let Some(running) = self.running.take()
            && running.importing
        {
            let _ = running.thread.join();
        }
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
            Ok(None) => format!(
                "Nothing to change from {source}: {} linked to Lightroom",
                photos(outcome.linked.len() as u64)
            ),
            Err(error) => format!("Imported from {source}, but undo is unavailable: {error}"),
        };
        if !outcome.created.is_empty() {
            message.push_str(&format!(
                ", {} added (open their folders to see them)",
                group_digits(outcome.created.len())
            ));
        }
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
            state.set_counts(ModelRc::default());
            state.set_roots(ModelRc::default());
            state.set_fields(ModelRc::default());
            state.set_labels(ModelRc::default());
            state.set_notes(ModelRc::default());
            return;
        };
        state.set_counts(model(counts(report)));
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
                    status: root_status(root).into(),
                })
                .collect(),
        ));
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
    }
}

/// Reads `catalog` and matches its photos against the catalog at `target`.
fn read_plan(catalog: &Path, target: &Path) -> Result<Plan, String> {
    let started = std::time::Instant::now();
    let lightroom = Catalog::read(catalog).map_err(|error| error.to_string())?;
    let library = Library::open(target)
        .map_err(|error| format!("Could not open the Library's catalog: {error}"))?;
    let plan = Plan::new(lightroom, &library)
        .map_err(|error| format!("Could not match the photos: {error}"))?;
    eprintln!(
        "lightroom: read {} ({} images) in {:.1}s",
        catalog.display(),
        plan.catalog.images.len(),
        started.elapsed().as_secs_f32()
    );
    Ok(plan)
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
            "The catalog has no PEF or RAF photos to import.".to_owned()
        } else {
            "None of its PEF or RAF photos was found. Choose the folders they moved to.".to_owned()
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
            "photos and videos",
        ),
        count(
            "PEF and RAF",
            report.importable,
            "the formats this app opens",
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
    if report.virtual_copies > 0 {
        rows.push(count(
            "Virtual copies",
            report.virtual_copies,
            "skipped in this version",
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
            "known to this catalog, on a volume that is not mounted",
        ));
    }
    rows.push(count(
        "Missing",
        report.missing,
        if report.missing > 0 {
            "not found: choose the folders they moved to"
        } else {
            ""
        },
    ));
    if report.new_photos > 0 {
        rows.push(count(
            "New to this catalog",
            report.new_photos,
            "added; open their folder to see them",
        ));
    }
    rows.push(previews_count(&report.previews));
    rows.push(count("Will change", report.photos_changing, "photos"));
    rows.push(count(
        "Different values",
        report.photos_with_conflicts,
        "photos whose values differ from Lightroom's",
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
    let found = format!("{} of {} found", number(root.matched), number(root.images));
    if root.folder_found {
        found
    } else {
        format!("{found}, folder not found")
    }
}

fn notes(report: &Report) -> Vec<String> {
    let mut notes = report.warnings.clone();
    if report.hierarchical_keywords > 0 {
        let have = if report.hierarchical_keywords == 1 {
            "has"
        } else {
            "have"
        };
        notes.push(format!(
            "Keywords: {} {have} keywords under a parent keyword; each is imported by its own \
             name (“Places > Denmark” becomes “Denmark”), and the full paths are kept with \
             the link to Lightroom.",
            photos(report.hierarchical_keywords)
        ));
    }
    let collections = &report.collections;
    if collections.collections + collections.sets > 0 {
        notes.push(format!(
            "Collections: {} in {}; the memberships of {} are kept with \
             the link to Lightroom, to show later. Smart collections ({}) are not.",
            counted(collections.collections, "collection", "collections"),
            counted(collections.sets, "set", "sets"),
            photos(report.photos_in_collections),
            number(collections.smart),
        ));
    }
    notes.extend(previews_note(&report.previews));
    notes.push(
        "Develop settings and virtual copies are not imported in this version; Lightroom's \
         previews are not copied now but read once, when O in Develop first shows one beside \
         our develop. Undo takes the import back as one step."
            .to_owned(),
    );
    notes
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

/// Hands a finished import to the Library (one undo step) and closes the
/// dialog; anything else updates the dialog.
pub fn finish(
    controller: &RefCell<LightroomController>,
    library: &RefCell<LibraryController>,
    applied: Option<Applied>,
) {
    let Some(applied) = applied else {
        return;
    };
    let recorded = library.borrow_mut().lightroom_imported(&applied.outcome);
    let message = controller.borrow_mut().imported(&applied, recorded);
    library.borrow_mut().report(message);
}

pub fn install(
    app: &AppWindow,
    library: &Rc<RefCell<LibraryController>>,
    registry: &crate::commands::Registry,
) -> Rc<RefCell<LightroomController>> {
    let target = library.borrow().catalog_path().map(Path::to_path_buf);
    let controller = Rc::new(RefCell::new(LightroomController::new(app, target)));
    let state = app.global::<LightroomState>();
    crate::commands::lightroom::register(registry, app);

    let (lightroom, weak) = (Rc::clone(&controller), app.as_weak());
    let catalog_library = Rc::clone(library);
    state.on_open(move || {
        if let Err(error) = catalog_library.borrow_mut().commit_pending_edit() {
            eprintln!("lightroom: {error}");
        }
        // The modal panel runs the event loop: hold no borrow across it.
        match picker::pick_lightroom_catalog() {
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
        match picker::pick_replacement_root(&name, start.as_deref()) {
            Ok(Some(folder)) => lightroom.borrow_mut().remap(root, Some(folder)),
            Ok(None) => {}
            Err(error) => eprintln!("lightroom: {error}"),
        }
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
    state.on_reset_root(move |index| {
        if let Ok(root) = usize::try_from(index) {
            lightroom.borrow_mut().remap(root, None);
        }
    });
    let lightroom = Rc::clone(&controller);
    state.on_policy_changed(move || lightroom.borrow_mut().policy_changed());
    let lightroom = Rc::clone(&controller);
    state.on_start_import(move || lightroom.borrow_mut().start_import());
    let lightroom = Rc::clone(&controller);
    state.on_close_dialog(move || lightroom.borrow_mut().close_dialog());
    let (lightroom, catalog_library) = (Rc::clone(&controller), Rc::clone(library));
    state.on_wake(move || {
        let applied = lightroom.borrow_mut().drain();
        finish(&lightroom, &catalog_library, applied);
    });
    controller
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
    fn every_policy_explains_itself() {
        for policy in Policy::ALL {
            assert!(!policy_note(policy).is_empty());
        }
    }
}
