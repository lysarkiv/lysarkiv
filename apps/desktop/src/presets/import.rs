//! Import Presets… (#175, #255): Lysarkiv's own presets and Lightroom and Camera
//! Raw develop presets, each file's format read from its content (a
//! template saved as `.json` is a template), converted into Lysarkiv presets by
//! `preset-import` after a dry-run review.
//!
//! `preset_import.open` reads the file or folder (read only) and opens the
//! review: per pack (folder) its presets, each with its format and what
//! importing does with it, the fields of the one preset opened and what
//! became of each, and the tools Lysarkiv does not have yet. A file or folder
//! that cannot be read, or holds no presets, opens the review with why. `preset_import.group` imports every
//! preset into one group instead of its pack's. `preset_import.import`
//! writes the presets as one archive undo step (Photo ▸ Undo Library
//! Step, or ⌘Z in the grid), like a Lightroom catalog import.
//!
//! Reading the presets and writing them run on a thread of their own
//! ([`crate::worker`]), so the window stays responsive with thousands of
//! presets: the review shows how far they are ("Reading presets: 1,200 of
//! 3,074…", "Importing: 800 of 3,065…"), and Cancel stops them before the
//! next file. The presets written before a Cancel stay, as one undo step.
//! `ui.settle` waits for them, and no other import starts meanwhile.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::mpsc::TryRecvError;

use develop_settings::presets::PresetFolder;
use preset_import::profiles::{Choice, Inventory, Problem, ProfileReview};
use preset_import::{Action, Existing, Outcome, Plan, Planned, Written};
use serde_json::{Value, json};
use slint::{ComponentHandle, ModelRc, VecModel};

use super::{Live, Ui};
use crate::commands::{CommandSpec, ParamKind, ParamSpec, Registry};
use crate::import_profiles;
use crate::worker::{self, Message, thousands};
use crate::{AppWindow, Editor, PresetImportCount, PresetImportRow, PresetImportState};

/// What a finished worker did.
enum Done {
    Planned(Result<Box<Scanned>, String>),
    Replanned(Plan, ProfileReview),
    /// The presets written; the error that stopped the import, if one did;
    /// how many it was to write, the groups, and the store's presets
    /// afterwards (listing thousands takes a while).
    Applied {
        written: Vec<Written>,
        failed: Option<String>,
        total: usize,
        groups: Vec<String>,
        folders: Vec<PresetFolder>,
        profiles: Option<Vec<camera_profiles::StoredProfile>>,
    },
}

struct Scanned {
    plan: Plan,
    existing: Existing,
    inventory: Inventory,
    profiles: ProfileReview,
}

/// Reading or writing the presets, on its thread.
type Job = worker::Job<Done>;

thread_local! {
    /// The window, Library and editor, for the worker's wake-up on the UI
    /// thread.
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

/// Asks the UI thread to take the worker's messages.
fn wake() {
    let _ = slint::invoke_from_event_loop(|| pump(false));
}

/// Takes the worker's messages: progress updates the review, read presets
/// fill it, and written ones close it. With `block`, waits until the job
/// is done (tests, which have no event loop to wake).
pub fn pump(block: bool) {
    if let Some(live) = UI.with(|ui| ui.borrow().as_ref().and_then(Ui::live)) {
        live.pump_import(block);
    }
}

/// Whether presets are being read or written.
pub fn busy(editor: &Editor) -> bool {
    editor.presets.try_borrow().is_ok_and(|presets| {
        presets
            .import
            .as_ref()
            .is_some_and(|review| review.job.is_some())
    })
}

/// Whether presets are being written (or the import is stopping).
pub fn importing(editor: &Editor) -> bool {
    editor.presets.try_borrow().is_ok_and(|presets| {
        presets
            .import
            .as_ref()
            .and_then(|review| review.job.as_ref())
            .is_some_and(|job| job.writes)
    })
}

/// Whether an import writes into the stores (or is stopping): this one or
/// File ▸ Import from Lightroom / Camera Raw…'s. While one does, no other
/// import writes and no preset is saved, renamed or deleted: the import
/// knows each group's names from when it started.
pub fn writing(editor: &Editor) -> bool {
    importing(editor) || crate::migrate::importing(editor)
}

/// The most presets a lone group shows open by itself: thousands of rows
/// take a while to lay out, and nobody reads them all.
const OPEN_AT_MOST: usize = 200;

/// The review while it is open.
#[derive(Debug)]
pub struct Review {
    source: PathBuf,
    plan: Plan,
    /// Why nothing could be planned (the path cannot be read, or holds no
    /// presets), shown as the review's problem.
    error: Option<String>,
    /// The group typed; blank imports each pack into its own.
    group: String,
    /// The groups shown open, and the preset (its plan index) whose fields
    /// are shown.
    open_groups: Vec<String>,
    open_preset: Option<usize>,
    /// The store's presets when they were read, to regroup against as the
    /// group is typed.
    existing: Existing,
    inventory: Inventory,
    profiles: ProfileReview,
    /// Reading or writing the presets, while it runs.
    job: Option<Job>,
    /// Cancelled during the import: the dialog is gone, but the review
    /// stays (busy) until the worker has stopped and said what it wrote.
    closed: bool,
}

/// What a row of the review is.
#[derive(Clone, Debug, PartialEq)]
enum Row {
    Group(String),
    Preset(usize),
    Field,
}

impl Review {
    fn new(source: PathBuf, group: String) -> Self {
        Self {
            source,
            plan: Plan::default(),
            error: None,
            group,
            open_groups: Vec::new(),
            open_preset: None,
            existing: Existing::default(),
            inventory: Inventory::default(),
            profiles: ProfileReview::default(),
            job: None,
            closed: false,
        }
    }

    /// Fills the review with the presets read: one group opens with its
    /// presets (unless it has more than [`OPEN_AT_MOST`]), and a lone
    /// preset with its fields; many stay closed, a line each.
    fn planned(
        &mut self,
        Scanned {
            plan,
            existing,
            inventory,
            profiles,
        }: Scanned,
    ) {
        self.plan = plan;
        self.existing = existing;
        self.inventory = inventory;
        self.profiles = profiles;
        self.open_groups.clear();
        self.open_preset = None;
        if let [only] = self.groups().as_slice()
            && self.plan.items.len() <= OPEN_AT_MOST
        {
            self.open_groups.push((*only).to_owned());
        }
        if self.plan.items.len() == 1 {
            self.open_preset = Some(0);
        }
    }

    fn group(&self) -> Option<&str> {
        Some(self.group.trim()).filter(|group| !group.is_empty())
    }

    /// The groups the presets go into, in order.
    fn groups(&self) -> Vec<&str> {
        let mut groups: Vec<&str> = Vec::new();
        for item in &self.plan.items {
            if !groups.contains(&item.group.as_str()) {
                groups.push(&item.group);
            }
        }
        groups
    }

    /// The rows: each group's heading, its presets while it is open, and
    /// the open preset's fields.
    fn rows(&self) -> Vec<(Row, PresetImportRow)> {
        let mut rows = Vec::new();
        for group in self.groups() {
            let items: Vec<(usize, &Planned)> = self
                .plan
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| item.group == group)
                .collect();
            let expanded = self.open_groups.iter().any(|open| open == group);
            let imports = items
                .iter()
                .filter(|(_, item)| item.action.imports())
                .count();
            rows.push((
                Row::Group(group.to_owned()),
                PresetImportRow {
                    kind: "group".into(),
                    label: group.into(),
                    status: counted(items.len(), "preset", "presets").into(),
                    detail: format!("{} to import", thousands(imports)).into(),
                    expanded,
                    ..PresetImportRow::default()
                },
            ));
            if !expanded {
                continue;
            }
            for (index, item) in items {
                let open = self.open_preset == Some(index);
                rows.push((Row::Preset(index), preset_row(item, open)));
                if let Some(conversion) = item.conversion.as_ref().filter(|_| open) {
                    for field in &conversion.fields {
                        let changed_profile =
                            matches!(field.field.as_str(), "CameraProfile" | "LookName")
                                && matches!(
                                    field.outcome,
                                    Outcome::Mapped { .. } | Outcome::Approximated { .. }
                                );
                        let (status, detail) = if changed_profile {
                            match self.profiles.decision(item) {
                                Some((Problem::Adobe, Choice::Without)) => {
                                    ("mapped", "Use Lysarkiv colour".to_owned())
                                }
                                Some((_, Choice::Without)) => {
                                    ("skipped", "Import without the profile".to_owned())
                                }
                                _ => (field.outcome.kind(), field.outcome.detail()),
                            }
                        } else {
                            (field.outcome.kind(), field.outcome.detail())
                        };
                        rows.push((
                            Row::Field,
                            PresetImportRow {
                                kind: "field".into(),
                                label: field.field.as_str().into(),
                                value: field.value.as_str().into(),
                                status: status.into(),
                                detail: detail.into(),
                                warn: status == "skipped",
                                ..PresetImportRow::default()
                            },
                        ));
                    }
                }
            }
        }
        rows
    }

    fn counts(&self) -> Vec<PresetImportCount> {
        let items = &self.plan.items;
        let packs = {
            let mut packs: Vec<&str> = items.iter().map(|item| item.pack.as_str()).collect();
            packs.sort_unstable();
            packs.dedup();
            packs.len()
        };
        let count = |label: &str, value: usize, detail: String| PresetImportCount {
            label: label.into(),
            value: thousands(value).into(),
            detail: detail.into(),
        };
        let mut counts = vec![count(
            "Found",
            items.len(),
            format!("in {}", counted(packs, "pack", "packs")),
        )];
        let to_import = self.plan.to_import();
        let groups = self.plan.groups();
        counts.push(count(
            "To import",
            to_import,
            match groups.as_slice() {
                [] => String::new(),
                [group] => format!("into “{group}”"),
                groups => format!("into {} groups", groups.len()),
            },
        ));
        let renamed = items
            .iter()
            .filter(|item| matches!(item.action, Action::Rename { .. }))
            .count();
        if renamed > 0 {
            counts.push(count(
                "Renamed",
                renamed,
                "a different preset already has the name".to_owned(),
            ));
        }
        for (label, detail, matches) in [
            (
                "Already imported",
                "the group has the same preset",
                (|action: &Action| matches!(action, Action::AlreadyImported))
                    as fn(&Action) -> bool,
            ),
            (
                "Nothing to import",
                "only tools Lysarkiv does not have yet, or nothing",
                |action| matches!(action, Action::Empty),
            ),
            ("Skipped", "by profile choice", |action| {
                matches!(action, Action::ProfileSkipped)
            }),
            ("Cannot read", "see their rows", |action| {
                matches!(action, Action::Unreadable(_))
            }),
        ] {
            let found = items.iter().filter(|item| matches(&item.action)).count();
            if found > 0 {
                counts.push(count(label, found, detail.to_owned()));
            }
        }
        let profiles = self.inventory.needed_sources(&self.plan).len();
        if profiles > 0 {
            counts.push(count(
                "Profiles to copy",
                profiles,
                "for the presets being imported".to_owned(),
            ));
        }
        if self.plan.truncated {
            counts.push(PresetImportCount {
                label: "Stopped".into(),
                value: "".into(),
                detail: format!(
                    "at {} files or {} folder levels",
                    preset_import::MAX_FILES,
                    preset_import::MAX_FOLDER_DEPTH
                )
                .into(),
            });
        }
        counts
    }

    /// Why Import is disabled, or "".
    fn problem(&self) -> String {
        if let Some(job) = &self.job {
            return job.progress.clone();
        }
        if let Some(error) = &self.error {
            return error.clone();
        }
        if self.plan.to_import() > 0 {
            return String::new();
        }
        if self
            .plan
            .items
            .iter()
            .all(|item| matches!(item.action, Action::Unreadable(_)))
        {
            "Nothing to import: these files cannot be read as presets (see their rows).".to_owned()
        } else if self
            .plan
            .items
            .iter()
            .any(|item| item.action == Action::ProfileSkipped)
        {
            "Nothing to import with these profile choices.".to_owned()
        } else {
            "Nothing to import: these presets are imported already, or hold nothing Lysarkiv has."
                .to_owned()
        }
    }

    fn import_label(&self) -> String {
        match self.plan.to_import() {
            1 => "Import 1 Preset".to_owned(),
            count => format!("Import {} Presets", thousands(count)),
        }
    }
}

/// The archive step's label for the presets written.
fn step_label(written: &[Written]) -> String {
    match written {
        [one] => format!("Import Preset “{}”", one.name),
        written => format!("Import Presets ({})", thousands(written.len())),
    }
}

fn counted(count: usize, one: &str, many: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        count => format!("{} {many}", thousands(count)),
    }
}

fn preset_row(item: &Planned, open: bool) -> PresetImportRow {
    let (status, mut detail) = match &item.action {
        Action::Import => ("import", String::new()),
        Action::Rename { from } => ("import", format!("as “{}”, not “{from}”; ", item.name)),
        Action::AlreadyImported => ("already imported", String::new()),
        Action::Empty => ("nothing to import", String::new()),
        Action::ProfileSkipped => ("skipped by profile choice", String::new()),
        Action::Unreadable(why) => ("cannot read", why.clone()),
    };
    if let Some(conversion) = &item.conversion {
        let counts = conversion.counts();
        let parts: Vec<String> = [
            (counts.mapped, "mapped"),
            (counts.approximated, "approximated"),
            (counts.skipped, "skipped"),
            (counts.neutral, "neutral"),
        ]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, kind)| format!("{count} {kind}"))
        .collect();
        detail.push_str(&parts.join(", "));
    }
    PresetImportRow {
        kind: "preset".into(),
        label: item.title.as_str().into(),
        value: item.format_label().into(),
        status: status.into(),
        detail: detail.into(),
        expanded: open,
        warn: matches!(item.action, Action::Unreadable(_)),
    }
}

/// Shows the review (or closes it, without one).
pub fn publish(app: &AppWindow, editor: &Editor) {
    let presets = editor.presets.borrow();
    let state = app.global::<PresetImportState>();
    let Some(review) = presets.import.as_ref().filter(|review| !review.closed) else {
        drop(presets);
        if state.get_open() {
            state.set_open(false);
            // The review's FocusScope is gone: the grid or the stage takes
            // the keyboard again.
            app.invoke_focus_current();
        }
        return;
    };
    let rows: Vec<PresetImportRow> = review.rows().into_iter().map(|(_, row)| row).collect();
    let missing: Vec<PresetImportCount> = review
        .plan
        .missing_tools()
        .into_iter()
        .map(|usage| PresetImportCount {
            label: usage.tool.label().into(),
            value: thousands(usage.presets).into(),
            detail: if usage.presets == 1 {
                "preset uses it".into()
            } else {
                "presets use it".into()
            },
        })
        .collect();
    let source_name = review
        .source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| review.source.display().to_string());
    let source_path = review
        .source
        .parent()
        .map(|parent| parent.display().to_string())
        .unwrap_or_default();
    let packs: Vec<&str> = {
        let mut packs: Vec<&str> = review
            .plan
            .items
            .iter()
            .map(|item| item.pack.as_str())
            .collect();
        packs.dedup();
        packs
    };
    state.set_source_name(source_name.into());
    state.set_source_path(source_path.into());
    state.set_counts(ModelRc::new(VecModel::from(review.counts())));
    state.set_profiles(import_profiles::rows(&review.profiles));
    state.set_rows(ModelRc::new(VecModel::from(rows)));
    state.set_missing(ModelRc::new(VecModel::from(missing)));
    if state.get_group().as_str() != review.group {
        state.set_group(review.group.as_str().into());
    }
    state.set_group_placeholder(
        match packs.as_slice() {
            [pack] => format!("The pack's own: {pack}"),
            _ => "Each pack's own name".to_owned(),
        }
        .into(),
    );
    state.set_problem(review.problem().into());
    state.set_busy(review.job.is_some());
    state.set_import_label(review.import_label().into());
    state.set_open(true);
}

/// Shows how far the job is, without building the review's rows again.
fn publish_progress(app: &AppWindow, editor: &Editor) {
    let presets = editor.presets.borrow();
    if let Some(review) = presets.import.as_ref().filter(|review| !review.closed) {
        app.global::<PresetImportState>()
            .set_problem(review.problem().into());
    }
}

/// The review for `ui.inspect`.
pub fn inspect(editor: &Editor) -> Value {
    let presets = editor.presets.borrow();
    let Some(review) = presets.import.as_ref() else {
        return Value::Null;
    };
    let busy = review.job.as_ref().map(|job| job.progress.clone());
    if review.closed {
        return json!({ "stopping": true, "busy": busy });
    }
    let items: Vec<Value> = review
        .plan
        .items
        .iter()
        .map(|item| {
            json!({
                "file": item.source.file_name().map(|name| name.to_string_lossy().into_owned()),
                "format": item.format_label(),
                "pack": item.pack,
                "group": item.group,
                "name": item.name,
                "action": item.action.label(),
                "imports": item.action.imports(),
                "counts": item.conversion.as_ref().map(|conversion| {
                    let counts = conversion.counts();
                    json!({
                        "mapped": counts.mapped,
                        "approximated": counts.approximated,
                        "skipped": counts.skipped,
                        "neutral": counts.neutral,
                        "ignored": counts.ignored,
                    })
                }),
                "missing_tools": item.conversion.as_ref().map(|conversion| {
                    conversion.missing_tools().iter().map(|tool| tool.label()).collect::<Vec<_>>()
                }),
            })
        })
        .collect();
    let rows: Vec<Value> = review
        .rows()
        .into_iter()
        .map(|(_, row)| {
            json!({
                "kind": row.kind.as_str(),
                "label": row.label.as_str(),
                "value": row.value.as_str(),
                "status": row.status.as_str(),
                "detail": row.detail.as_str(),
                "expanded": row.expanded,
            })
        })
        .collect();
    json!({
        "source": review.source.display().to_string(),
        "problem": review.problem(),
        "group": review.group,
        "to_import": review.plan.to_import(),
        "groups": review.plan.groups(),
        "items": items,
        "rows": rows,
        "profiles": import_profiles::inspect(&review.profiles),
        "missing_tools": review.plan.missing_tools().iter().map(|usage| json!({
            "tool": usage.tool.label(),
            "presets": usage.presets,
        })).collect::<Vec<_>>(),
        "import_label": review.import_label(),
        "busy": busy,
    })
}

/// Registers the `preset_import.*` commands.
pub(super) fn register(ui: &Ui, registry: &Registry) {
    UI.with(|slot| *slot.borrow_mut() = Some(ui.clone()));
    let reviewing = ui.when(|app| app.global::<PresetImportState>().get_open());
    registry.register(
        import_profiles::command("preset_import.profile_choice"),
        ui.when(|app| app.global::<PresetImportState>().get_open()),
        ui.run(|ui, params| {
            ui.import_profile_choice(
                params.text("problem").unwrap_or_default(),
                params.text("choice").unwrap_or_default(),
            )
        }),
    );
    registry.register(
        CommandSpec::new(
            "preset_import.open",
            "Import Presets…",
            "Reads develop presets (Lysarkiv's own, Lightroom templates and Lightroom or Camera \
             Raw XMP presets; a file, or a folder's .json, .lrtemplate and .xmp files read \
             recursively), each file's format by its content, without running or \
             changing them, and opens the review: each preset's format and what importing \
             does with it, what became of each of its fields, and the tools Lysarkiv does not \
             have yet. A path that cannot be read or holds no presets opens the review \
             with why. The presets are read in the background (ui.settle waits for \
             it); nothing is written until preset_import.import.",
        )
        .param(ParamSpec::optional(
            "path",
            ParamKind::Text,
            "The preset file or folder; without it, a picker asks.",
        ))
        .param(ParamSpec::optional(
            "group",
            ParamKind::Text,
            "Import every preset into this group; by default each pack (its folder, or \
             a Camera Raw preset's own group) becomes a group.",
        )),
        || true,
        ui.run_async(|ui, params| async move {
            let path = match params.text("path") {
                Some(path) => PathBuf::from(path),
                None => match crate::library::picker::pick_presets().await {
                    Ok(Some(path)) => path,
                    Ok(None) => return Ok(()),
                    Err(error) => return ui.fail(error),
                },
            };
            ui.open_import(&path, params.text("group"))
        }),
    );
    registry.register(
        CommandSpec::new(
            "preset_import.group",
            "Import Presets into Group",
            "Imports every preset of the review into one group; \"\" puts each into its \
             pack's own.",
        )
        .param(ParamSpec::required("group", ParamKind::Text, "The group.")),
        ui.when(|app| app.global::<PresetImportState>().get_open()),
        ui.run(|ui, params| ui.import_group(params.text("group").unwrap_or_default())),
    );
    registry.register(
        CommandSpec::new(
            "preset_import.toggle",
            "Open or Close a Review Row",
            "Opens or closes a group (its presets) or a preset (its fields) of the review, \
             by its row index in ui.inspect's presets.import.rows.",
        )
        .param(ParamSpec::required(
            "row",
            ParamKind::Integer {
                min: 0,
                max: i64::from(i32::MAX),
            },
            "The row.",
        )),
        ui.when(|app| app.global::<PresetImportState>().get_open()),
        ui.run(|ui, params| ui.toggle_import_row(params.integer("row").unwrap_or(0) as usize)),
    );
    registry.register(
        CommandSpec::new(
            "preset_import.import",
            "Import the Reviewed Presets",
            "Writes the presets the review imports, in the background (ui.settle waits \
             for it), as one archive undo step, and closes the review when it is done.",
        ),
        reviewing,
        ui.run(Live::confirm_import),
    );
    registry.register(
        CommandSpec::new(
            "preset_import.close",
            "Close the Preset Import Review",
            "Closes the review without writing anything. During the import it stops \
             before the next preset: the presets written stay, as one archive undo \
             step, and ui.settle waits until the import has stopped.",
        ),
        ui.when(|app| app.global::<PresetImportState>().get_open()),
        ui.run(|ui, _| {
            ui.close_import();
            Ok(())
        }),
    );
}

/// Connects the review's callbacks.
pub(super) fn install(app: &AppWindow, ui: &Ui) {
    let state = app.global::<PresetImportState>();
    let handle = ui.clone();
    state.on_toggle(move |row| {
        if let Some(live) = handle.live() {
            let _ = live.run("preset_import.toggle", &json!({ "row": row }));
        }
    });
    let handle = ui.clone();
    state.on_group_edited(move |group| {
        if let Some(live) = handle.live() {
            let _ = live.run("preset_import.group", &json!({ "group": group.as_str() }));
        }
    });
    let handle = ui.clone();
    state.on_profile_chosen(move |problem, choice| {
        if let Some(live) = handle.live() {
            let _ = live.run(
                "preset_import.profile_choice",
                &json!({
                    "problem": problem.as_str(), "choice": choice.as_str()
                }),
            );
        }
    });
    let handle = ui.clone();
    state.on_confirm(move || {
        if let Some(live) = handle.live() {
            let _ = live.run("preset_import.import", &Value::Null);
        }
    });
    let handle = ui.clone();
    state.on_cancel(move || {
        if let Some(live) = handle.live() {
            let _ = live.run("preset_import.close", &Value::Null);
        }
    });
}

impl Live {
    fn publish_import(&self) {
        publish(&self.app, &self.editor);
    }

    /// Refuses a second import while one writes (or stops), this one or
    /// File ▸ Import from Lightroom / Camera Raw…'s.
    pub(super) fn import_running(&self) -> Result<(), String> {
        if writing(&self.editor) {
            return Err("an import is still running or stopping".to_owned());
        }
        Ok(())
    }

    /// Opens the review and starts reading the presets; its rows fill in
    /// when they are read. A path that cannot be read or holds no presets
    /// leaves the review open with why.
    pub(super) fn open_import(&self, path: &Path, group: Option<&str>) -> Result<(), String> {
        self.import_running()?;
        let store = match self.store() {
            Ok(store) => store,
            Err(error) => return self.fail(error),
        };
        let path = path.to_path_buf();
        let group = group.map(str::trim).unwrap_or_default().to_owned();
        let mut review = Review::new(path.clone(), group.clone());
        let catalog = self.library.borrow().catalog_path().map(Path::to_path_buf);
        let profile_store = self.editor.profiles.borrow().store().cloned();
        match worker::start(
            "preset-import",
            false,
            "Reading presets:",
            wake,
            move |progress| {
                Done::Planned((|| {
                    let path = path.canonicalize().unwrap_or(path);
                    let (files, mut sources, truncated) = preset_import::find_pack(&path)
                        .map_err(|error| format!("Cannot read {error}"))?;
                    if files.is_empty() {
                        return Err(format!(
                            "No presets found in {}: it has no .json, .lrtemplate or .xmp files.",
                            path.display()
                        ));
                    }
                    let existing = Existing::read(&store);
                    let asked = Some(group.as_str()).filter(|group| !group.is_empty());
                    if profile_store.is_none() {
                        sources.clear();
                    }
                    let presets = files.len();
                    let work = presets + sources.len();
                    let mut plan = preset_import::plan_found(
                        &path,
                        files,
                        truncated,
                        &existing,
                        asked,
                        &mut |done, _| progress(done, work),
                    );
                    let (inventory, profiles) =
                        if plan.items.iter().any(|item| item.profile_name().is_some()) {
                            let inventory = Inventory::read(
                                import_profiles::cameras(catalog.as_deref())?,
                                camera_profiles::indexed_profiles(),
                                sources
                                    .into_iter()
                                    .enumerate()
                                    .take_while(|(index, _)| progress(presets + index, work))
                                    .map(|(_, path)| path),
                            );
                            let profiles = ProfileReview::new(&plan, &inventory, true);
                            plan.regroup_reviewed(&existing, asked, &profiles);
                            (inventory, profiles)
                        } else {
                            (Inventory::default(), ProfileReview::default())
                        };
                    Ok(Box::new(Scanned {
                        plan,
                        existing,
                        inventory,
                        profiles,
                    }))
                })())
            },
        ) {
            Ok(job) => review.job = Some(job),
            Err(error) => review.error = Some(error),
        }
        let error = review.error.clone();
        // Replacing a review drops its job: a scan stops before its next
        // file.
        self.editor.presets.borrow_mut().import = Some(review);
        self.publish_import();
        if let Some(error) = error {
            self.show(format!("Import Presets: {error}"));
            return Err(error);
        }
        Ok(())
    }

    fn import_profile_choice(&self, problem: &str, choice: &str) -> Result<(), String> {
        let mut presets = self.editor.presets.borrow_mut();
        let review = presets.import.as_mut().ok_or("the review is not open")?;
        if review.job.is_some() {
            return Err("wait for the presets to be reviewed or written".to_owned());
        }
        let mut profiles = review.profiles.clone();
        profiles.choose(problem, choice)?;
        let mut plan = review.plan.clone();
        let existing = review.existing.clone();
        let group = review.group().map(str::to_owned);
        review.job = Some(worker::start(
            "preset-import",
            false,
            "Updating review:",
            wake,
            move |_| {
                plan.regroup_reviewed(&existing, group.as_deref(), &profiles);
                Done::Replanned(plan, profiles)
            },
        )?);
        drop(presets);
        self.publish_import();
        Ok(())
    }

    fn import_group(&self, group: &str) -> Result<(), String> {
        let mut presets = self.editor.presets.borrow_mut();
        let Some(review) = presets.import.as_mut() else {
            return Err("the review is not open".to_owned());
        };
        if review.job.is_some() {
            return Err("wait for the presets to be read or written".to_owned());
        }
        review.group = group.to_owned();
        let asked = review.group().map(str::to_owned);
        review
            .plan
            .regroup_reviewed(&review.existing, asked.as_deref(), &review.profiles);
        let groups: Vec<String> = review.groups().into_iter().map(str::to_owned).collect();
        review.open_groups.retain(|open| groups.contains(open));
        if let [only] = groups.as_slice()
            && review.open_groups.is_empty()
            && review.plan.items.len() <= OPEN_AT_MOST
        {
            review.open_groups.push(only.clone());
        }
        drop(presets);
        self.publish_import();
        Ok(())
    }

    fn toggle_import_row(&self, index: usize) -> Result<(), String> {
        let mut presets = self.editor.presets.borrow_mut();
        let Some(review) = presets.import.as_mut() else {
            return Err("the review is not open".to_owned());
        };
        let rows = review.rows();
        let Some((row, _)) = rows.get(index) else {
            return Err(format!("no row {index}; the review has {}", rows.len()));
        };
        match row {
            Row::Group(group) => {
                if let Some(at) = review.open_groups.iter().position(|open| open == group) {
                    review.open_groups.remove(at);
                } else {
                    review.open_groups.push(group.clone());
                }
            }
            Row::Preset(preset) => {
                review.open_preset = (review.open_preset != Some(*preset)).then_some(*preset);
            }
            Row::Field => return Ok(()),
        }
        drop(presets);
        self.publish_import();
        Ok(())
    }

    /// Cancel: closes the review. A scan writes nothing, so dropping it is
    /// enough; an import stops before its next preset, and until it says
    /// what it wrote the review stays, busy, and no other import starts.
    fn close_import(&self) {
        let mut presets = self.editor.presets.borrow_mut();
        let writing = presets
            .import
            .as_mut()
            .filter(|review| review.job.as_ref().is_some_and(|job| job.writes));
        if let Some(review) = writing {
            review.closed = true;
            if let Some(job) = &review.job {
                job.stop();
            }
            drop(presets);
            self.show("Stopping the import…".to_owned());
            // It may have ended already (or died): take what it said.
            self.pump_import(false);
        } else {
            presets.import = None;
            drop(presets);
        }
        self.publish_import();
    }

    /// Starts writing the presets the review imports; the review closes
    /// when it is done.
    fn confirm_import(&self, _: &crate::commands::Params) -> Result<(), String> {
        self.import_running()?;
        let store = match self.store() {
            Ok(store) => store,
            Err(error) => return self.fail(error),
        };
        let mut presets = self.editor.presets.borrow_mut();
        let Some(review) = presets.import.as_mut() else {
            return Err("the review is not open".to_owned());
        };
        if review.job.is_some() {
            return Err("wait for the presets to be read or written".to_owned());
        }
        if review.plan.to_import() == 0 {
            drop(presets);
            self.publish_import();
            return self.fail("nothing to import");
        }
        let mut plan = review.plan.clone();
        let asked = review.group().map(str::to_owned);
        let profile_store = self.editor.profiles.borrow().store().cloned();
        let profiles = review.profiles.clone();
        let inventory = review.inventory.clone();
        let job = worker::start("preset-import", true, "Importing:", wake, move |progress| {
            // The presets folder may have changed since the review
            // opened.
            plan.regroup_reviewed(&Existing::read(&store), asked.as_deref(), &profiles);
            let total = preset_import::to_write(&plan);
            let sources = inventory.needed_sources(&plan);
            let work = total + sources.len();
            let mut done = 0;
            let mut next = || {
                let more = progress(done, work);
                done += 1;
                more
            };
            let (copied, result) = Self::copy_profiles(profile_store.as_ref(), sources, &mut next);
            let (written, failed) = match result {
                Ok(true) => preset_import::apply_with(&plan, &store, &mut next),
                Ok(false) => (Vec::new(), None),
                Err(error) => (Vec::new(), Some(error)),
            };
            let profiles = profile_store
                .filter(|_| copied)
                .map(|store| store.profiles());
            Done::Applied {
                written,
                failed,
                total,
                groups: plan.groups(),
                folders: store.list(),
                profiles,
            }
        });
        match job {
            Ok(job) => review.job = Some(job),
            Err(error) => {
                drop(presets);
                return self.fail(error);
            }
        }
        drop(presets);
        self.publish_import();
        Ok(())
    }

    fn pump_import(&self, block: bool) {
        loop {
            let message = {
                let presets = self.editor.presets.borrow();
                let Some(job) = presets
                    .import
                    .as_ref()
                    .and_then(|review| review.job.as_ref())
                else {
                    break;
                };
                job.take(block)
            };
            match message {
                Ok(Message::Progress(text)) => {
                    if let Some(job) = self
                        .editor
                        .presets
                        .borrow_mut()
                        .import
                        .as_mut()
                        .and_then(|review| review.job.as_mut())
                    {
                        job.progress = text;
                    }
                    publish_progress(&self.app, &self.editor);
                    continue;
                }
                Ok(Message::Done(Done::Planned(result))) => self.planned(result),
                Ok(Message::Done(Done::Replanned(plan, profiles))) => {
                    if let Some(review) = self.editor.presets.borrow_mut().import.as_mut() {
                        review.plan = plan;
                        review.profiles = profiles;
                        review.job = None;
                    }
                }
                Ok(Message::Done(Done::Applied {
                    written,
                    failed,
                    total,
                    groups,
                    folders,
                    profiles,
                })) => {
                    let mut presets = self.editor.presets.borrow_mut();
                    presets.import = None;
                    presets.set_folders(folders);
                    drop(presets);
                    if let Some(profiles) = profiles {
                        self.editor.profiles.borrow_mut().set_profiles(profiles);
                        camera_profiles::rescan();
                        crate::camera_profile::store::publish(&self.app, &self.editor);
                    }
                    self.imported(written, failed, total, &groups);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    let writes = self
                        .editor
                        .presets
                        .borrow_mut()
                        .import
                        .take()
                        .and_then(|review| review.job)
                        .is_some_and(|job| job.writes);
                    let text = if writes {
                        self.refresh();
                        "the import stopped unexpectedly; the presets written stay"
                    } else {
                        "reading the presets stopped unexpectedly"
                    };
                    eprintln!("presets: {text}");
                    let _ = self.fail(text);
                }
            }
            self.publish_import();
        }
    }

    /// The presets are read: the review shows them.
    fn planned(&self, result: Result<Box<Scanned>, String>) {
        let mut presets = self.editor.presets.borrow_mut();
        let Some(review) = presets.import.as_mut() else {
            return;
        };
        review.job = None;
        match result {
            Ok(scanned) => review.planned(*scanned),
            Err(error) => {
                review.error = Some(error.clone());
                drop(presets);
                let _ = self.fail(error);
                return;
            }
        }
        let found = review.plan.items.len();
        drop(presets);
        self.report(format!(
            "Import Presets: {} to review",
            counted(found, "preset", "presets")
        ));
    }

    fn copy_profiles<'a>(
        store: Option<&camera_profiles::ProfileStore>,
        files: impl IntoIterator<Item = &'a Path>,
        next: &mut dyn FnMut() -> bool,
    ) -> (bool, Result<bool, String>) {
        let mut copied = false;
        let mut known = camera_profiles::KnownFiles::default();
        for path in files {
            if !next() {
                return (copied, Ok(false));
            }
            let Some(store) = store else {
                return (copied, Err("the profile store is not available".to_owned()));
            };
            match store.import_with(path, &mut known) {
                Ok(done) => copied |= done.added,
                Err(error) => {
                    return (
                        copied,
                        Err(format!("Could not copy {}: {error}", path.display())),
                    );
                }
            }
        }
        (copied, Ok(true))
    }

    /// The import is done or stopped: the presets written are one Library
    /// step, and the status line says how many.
    fn imported(
        &self,
        written: Vec<Written>,
        failed: Option<String>,
        total: usize,
        groups: &[String],
    ) {
        let count = written.len();
        let label = step_label(&written);
        self.library.borrow_mut().presets_imported(&label, written);
        self.publish_import();
        super::publish_rows(&self.app, &self.editor);
        let presets = counted(count, "preset", "presets");
        if let Some(error) = failed {
            let _ = self.fail(format!("imported {presets}, then stopped: {error}"));
        } else if count < total {
            self.report(format!(
                "Imported {presets} of {}; stopped before the rest",
                thousands(total)
            ));
        } else if count == 0 {
            self.report("Imported no presets: they are imported already".to_owned());
        } else {
            self.report(format!(
                "Imported {presets} into {}",
                match groups {
                    [group] => format!("“{group}”"),
                    groups => format!("{} groups", groups.len()),
                }
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixtures() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/preset-import/tests/fixtures")
    }

    fn review() -> Review {
        let store = develop_settings::presets::PresetStore::in_dir(
            &std::env::temp_dir()
                .join(format!("lysarkiv175-desktop-review-{}", std::process::id())),
        );
        let mut review = Review::new(fixtures(), String::new());
        review.plan = preset_import::plan(&fixtures(), &store, None).expect("plan");
        review
    }

    fn labels(review: &Review) -> Vec<String> {
        review
            .rows()
            .into_iter()
            .map(|(_, row)| format!("{} {}", row.kind, row.label))
            .collect()
    }

    #[test]
    fn rows_are_packs_then_their_presets_then_the_open_presets_fields() {
        let mut review = review();
        assert_eq!(
            labels(&review),
            ["group Synthetic Pack", "group Synthetic Camera Raw Pack"]
        );
        review.open_groups.push("Synthetic Pack".to_owned());
        review.open_preset = Some(0);
        let rows = labels(&review);
        assert_eq!(
            rows[..4],
            [
                "group Synthetic Pack",
                "preset Synthetic Fade",
                "field ToneCurvePV2012",
                "preset Synthetic Film",
            ]
        );
        assert_eq!(
            rows.last().map(String::as_str),
            Some("group Synthetic Camera Raw Pack")
        );
        let counts: Vec<String> = review
            .counts()
            .iter()
            .map(|count| format!("{} {}", count.label, count.value))
            .collect();
        assert_eq!(counts, ["Found 4", "To import 3", "Nothing to import 1"]);
        assert_eq!(review.import_label(), "Import 3 Presets");
    }
}
