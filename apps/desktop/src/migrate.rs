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
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::mpsc::TryRecvError;

use preset_import::Existing;
use preset_import::migrate::{self, Imported, Kind, Scan, Selection, Stores};
use preset_import::profiles::{Inventory, ProfileReview};
use serde_json::{Value, json};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::commands::{CommandSpec, ParamKind, ParamSpec, Params};
use crate::import_profiles;
use crate::library::LibraryController;
use crate::worker::{self, Message};
use crate::{AppWindow, Editor, MigrateRow, MigrateState};

/// What a finished worker did.
enum Done {
    Scanned(Result<Box<Scanned>, String>),
    Replanned(Box<Scanned>),
    /// What was copied, and the stores' contents afterwards (listing
    /// thousands of presets takes a while).
    Imported(Imported, Listed),
}

#[derive(Clone, Debug, Default)]
struct Scanned {
    scan: Scan,
    existing: Existing,
    inventory: Inventory,
    profiles: ProfileReview,
}

/// The preset and profile stores, listed on the worker.
struct Listed {
    presets: Vec<develop_settings::presets::PresetFolder>,
    masks: Vec<develop_settings::mask_presets::MaskPresetFolder>,
    profiles: Vec<camera_profiles::StoredProfile>,
}

impl Listed {
    fn read(stores: &Stores) -> Self {
        Self {
            presets: stores.presets.list(),
            masks: stores.masks.list(),
            profiles: stores.profiles.profiles(),
        }
    }
}

/// A scan or import running on its thread ([`worker`]).
type Job = worker::Job<Done>;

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

/// Starts `work` on the migrate thread.
fn start(
    importing: bool,
    label: &'static str,
    work: impl FnOnce(&mut dyn FnMut(usize, usize) -> bool) -> Done + Send + 'static,
) -> Result<Job, String> {
    worker::start("migrate", importing, label, wake, work)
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
            job.take(block)
        };
        match message {
            Ok(Message::Progress(text)) => {
                if let Some(job) = editor
                    .migrate
                    .borrow_mut()
                    .as_mut()
                    .and_then(|review| review.job.as_mut())
                {
                    job.progress = text.clone();
                    if app.global::<MigrateState>().get_open() {
                        app.global::<MigrateState>().set_problem(text.into());
                    }
                }
                continue;
            }
            Ok(Message::Done(Done::Scanned(Ok(scanned)) | Done::Replanned(scanned))) => {
                if let Some(review) = editor.migrate.borrow_mut().as_mut() {
                    review.scanned = *scanned;
                    review.job = None;
                }
            }
            Ok(Message::Done(Done::Scanned(Err(error)))) => {
                if let Some(review) = editor.migrate.borrow_mut().as_mut() {
                    review.error = Some(error.clone());
                    review.job = None;
                }
                eprintln!("migrate: {error}");
                app.set_status_label(error.into());
            }
            Ok(Message::Done(Done::Imported(imported, listed))) => {
                editor.migrate.borrow_mut().take();
                refresh_stores(app, editor, Some(listed));
                report(app, &imported);
            }
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => {
                let importing = editor
                    .migrate
                    .borrow_mut()
                    .take()
                    .and_then(|review| review.job)
                    .is_some_and(|job| job.writes);
                let text = if importing {
                    refresh_stores(app, editor, None);
                    "The import stopped unexpectedly; what was copied stays."
                } else {
                    "Looking for Lightroom and Camera Raw files stopped unexpectedly."
                };
                eprintln!("migrate: {text}");
                app.set_status_label(text.into());
            }
        }
        publish(app, editor);
    }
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
    scanned: Scanned,
    selection: Selection,
    choices: BTreeMap<String, String>,
    error: Option<String>,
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
    /// go and the adjustments Lysarkiv's masks lack.
    fn reason(&self, kind: Kind) -> String {
        match kind {
            Kind::Other => "skipped: not a profile or preset".to_owned(),
            Kind::Preset => {
                let mut details = Vec::new();
                let skipped = self
                    .scanned
                    .scan
                    .presets
                    .items
                    .iter()
                    .filter(|item| item.action == preset_import::Action::ProfileSkipped)
                    .count();
                if skipped != 0 {
                    details.push(format!("{skipped} skipped by profile choice"));
                }
                let tools = self.scanned.scan.presets.missing_tools();
                if !tools.is_empty() {
                    let names: Vec<_> = tools
                        .iter()
                        .map(|usage| format!("{} ({})", usage.tool.label(), usage.presets))
                        .collect();
                    details.push(format!("not carried: {}", names.join(", ")));
                }
                details.join("; ")
            }
            Kind::LocalAdjustment => {
                let lost = self.scanned.scan.masks_not_carried();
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
                let (total, new) = self.scanned.scan.count(kind);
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
        } else if let Some(error) = &self.error {
            error.clone()
        } else if self.scanned.scan.found.is_empty() {
            "Nothing found: no profiles, presets, curves or local adjustment presets.".to_owned()
        } else if !self.scanned.scan.has_new() {
            "Nothing new to import: everything found is already here or skipped.".to_owned()
        } else if self.to_import() == 0 {
            "Tick something to import.".to_owned()
        } else {
            String::new()
        }
    }

    fn sources(&self) -> String {
        if self.scanned.scan.sources.is_empty() {
            return "No Lightroom or Camera Raw folders were found.".to_owned();
        }
        let list: Vec<String> = self
            .scanned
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
        let scan = &self.scanned.scan;
        json!({
            "sources": scan.sources.iter().map(|path| path.display().to_string()).collect::<Vec<_>>(),
            "profiles": import_profiles::inspect(&self.scanned.profiles),
            "kinds": self.kinds().into_iter().map(|(kind, total, new)| json!({
                "id": kind.id(),
                "label": kind.label(),
                "found": total,
                "new": new,
                "importable": kind.importable(),
                "checked": self.checked(kind),
                "reason": self.reason(kind),
            })).collect::<Vec<_>>(),
            "masks": scan.masks.iter().map(|planned| json!({
                "path": planned.source.display().to_string(),
                "group": planned.group,
                "name": planned.read.preset.name(),
                "not_carried": planned.read.missing,
                "already": planned.already,
            })).collect::<Vec<_>>(),
            "files": scan.found.iter().map(|found| json!({
                "path": found.path.display().to_string(),
                "kind": found.kind.id(),
                "detail": found.detail,
                "already": found.already,
            })).collect::<Vec<_>>(),
            "truncated": scan.truncated,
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
    state.set_profiles(import_profiles::rows(&review.scanned.profiles));
    state.set_busy(review.job.is_some());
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

/// Whether an import writes (or is stopping).
pub fn importing(editor: &Editor) -> bool {
    editor.migrate.try_borrow().is_ok_and(|review| {
        review
            .as_ref()
            .is_some_and(|review| review.job.as_ref().is_some_and(|job| job.writes))
    })
}

/// Opens the review and starts the scan; its rows fill in when it is done.
fn open(
    app: &AppWindow,
    editor: &Editor,
    sources: Vec<PathBuf>,
    catalog: Option<PathBuf>,
) -> Result<(), String> {
    if crate::presets::import_writing(editor) {
        return Err("an import is still running or stopping".to_owned());
    }
    let stores = stores(editor)?;
    let scan = Scan {
        sources: sources.clone(),
        ..Scan::default()
    };
    let job = start(false, "Looking at files:", move |progress| {
        Done::Scanned((|| {
            let existing = Existing::read(&stores.presets);
            let mut scan = migrate::scan_review(&sources, &stores, &existing, progress);
            let (inventory, profiles) = if scan
                .presets
                .items
                .iter()
                .any(|item| item.profile_name().is_some())
            {
                let cameras = import_profiles::cameras(catalog.as_deref())?;
                let paths = scan
                    .found
                    .iter()
                    .filter(|file| file.kind == Kind::Profile)
                    .map(|file| file.path.clone());
                let inventory =
                    Inventory::read(cameras, camera_profiles::indexed_profiles(), paths);
                let profiles = ProfileReview::new(&scan.presets, &inventory, true);
                scan.regroup_presets(&existing, &profiles);
                (inventory, profiles)
            } else {
                (Inventory::default(), ProfileReview::default())
            };
            Ok(Box::new(Scanned {
                scan,
                existing,
                inventory,
                profiles,
            }))
        })())
    })?;
    *editor.migrate.borrow_mut() = Some(Review {
        scanned: Scanned {
            scan,
            ..Scanned::default()
        },
        selection: Selection::default(),
        choices: BTreeMap::new(),
        error: None,
        job: Some(job),
        closed: false,
    });
    publish(app, editor);
    Ok(())
}

/// Starts copying what the review ticks; the review closes when it is done.
fn import(app: &AppWindow, editor: &Editor) -> Result<(), String> {
    if crate::presets::import_writing(editor) {
        return Err("an import is still running or stopping".to_owned());
    }
    let (scan, selection) = {
        let review = editor.migrate.borrow();
        let review = review.as_ref().ok_or("no import is being reviewed")?;
        let problem = review.problem();
        if !problem.is_empty() {
            return Err(problem);
        }
        (review.scanned.scan.clone(), review.selection)
    };
    let stores = stores(editor)
        .map_err(|_| "the app's preset and profile folders are not available".to_owned())?;
    let job = start(true, "Importing:", move |progress| {
        let imported = migrate::import_with(&scan, selection, &stores, progress);
        Done::Imported(imported, Listed::read(&stores))
    })?;
    if let Some(review) = editor.migrate.borrow_mut().as_mut() {
        review.job = Some(job);
    }
    publish(app, editor);
    Ok(())
}

/// Shows the stores' new contents after an import (or part of one): as
/// the worker listed them, or read again.
fn refresh_stores(app: &AppWindow, editor: &Editor, listed: Option<Listed>) {
    match listed {
        Some(listed) => {
            let mut presets = editor.presets.borrow_mut();
            presets.set_folders(listed.presets);
            presets.masks.set_folders(listed.masks);
            drop(presets);
            editor.profiles.borrow_mut().set_profiles(listed.profiles);
        }
        None => {
            editor.presets.borrow_mut().refresh();
            editor.profiles.borrow_mut().refresh();
        }
    }
    crate::presets::publish_rows(app, editor);
    editor.publish_masks();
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
    library: Weak<RefCell<LibraryController>>,
}

impl Ui {
    fn live(&self) -> Option<(AppWindow, Rc<Editor>)> {
        Some((self.app.upgrade()?, self.editor.upgrade()?))
    }

    fn catalog(&self) -> Option<PathBuf> {
        self.library
            .upgrade()?
            .borrow()
            .catalog_path()
            .map(Path::to_path_buf)
    }
}

/// Registers the `migrate.*` commands and connects the review.
pub fn install(app: &AppWindow, editor: &Rc<Editor>, library: &Rc<RefCell<LibraryController>>) {
    let ui = Ui {
        app: app.as_weak(),
        editor: Rc::downgrade(editor),
        library: Rc::downgrade(library),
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
            let catalog = handle.catalog();
            if let Some(path) = params.text("path") {
                return open(&app, &editor, vec![PathBuf::from(path)], catalog);
            }
            if !params.bool("pick").unwrap_or(false) {
                return open(&app, &editor, default_sources(), catalog);
            }
            let picker_app = app.clone_strong();
            crate::library::picker::run(&picker_app, async move {
                match crate::library::picker::pick_migrate_folder().await {
                    Ok(Some(path)) => open(&app, &editor, vec![path], catalog),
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
                let mut selection = review.selection;
                let Some(kind) = Kind::from_id(id).filter(|&kind| selection.set(kind, on)) else {
                    return Err(format!("{id} cannot be imported"));
                };
                if kind == Kind::Profile
                    && review.selection.profiles != on
                    && review
                        .scanned
                        .scan
                        .presets
                        .items
                        .iter()
                        .any(|item| item.profile_name().is_some())
                {
                    let mut scanned = review.scanned.clone();
                    let choices = review.choices.clone();
                    review.job = Some(start(false, "Updating review:", move |_| {
                        scanned.profiles =
                            ProfileReview::new(&scanned.scan.presets, &scanned.inventory, on);
                        for row in scanned.profiles.rows.values_mut() {
                            if let Some(choice) = choices
                                .get(row.problem.id())
                                .and_then(|choice| preset_import::profiles::Choice::from_id(choice))
                            {
                                row.choice = choice;
                            }
                        }
                        scanned
                            .scan
                            .regroup_presets(&scanned.existing, &scanned.profiles);
                        Done::Replanned(Box::new(scanned))
                    })?);
                }
                review.selection = selection;
            }
            publish(&app, &editor);
            Ok(())
        },
    );
    let handle = ui.clone();
    registry.register(
        import_profiles::command("migrate.profile_choice"),
        open_now.clone(),
        move |_, params: &Params| {
            let Some((app, editor)) = handle.live() else {
                return Ok(());
            };
            let problem = params.text("problem").unwrap_or_default();
            let choice = params.text("choice").unwrap_or_default();
            {
                let mut review = editor.migrate.borrow_mut();
                let review = review.as_mut().ok_or("no import is being reviewed")?;
                if review.job.is_some() {
                    return Err("wait for the review or import to finish".to_owned());
                }
                let mut scanned = review.scanned.clone();
                scanned.profiles.choose(problem, choice)?;
                review.job = Some(start(false, "Updating review:", move |_| {
                    scanned
                        .scan
                        .regroup_presets(&scanned.existing, &scanned.profiles);
                    Done::Replanned(Box::new(scanned))
                })?);
                review.choices.insert(problem.to_owned(), choice.to_owned());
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
                            job.stop();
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
    state.on_profile_chosen(move |problem, choice| {
        if let Some((_, editor)) = handle.live() {
            let _ = editor.commands.execute(
                "migrate.profile_choice",
                &json!({
                    "problem": problem.as_str(), "choice": choice.as_str()
                }),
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
