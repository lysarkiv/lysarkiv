//! Develop presets (#188): the per-user presets folder, the
//! `develop.preset.*` commands and (in [`panel`]) the Develop panel's
//! Presets section, Save dialog and Photo ▸ Apply Preset menu.
//! `ui.inspect` reports the presets, the last application and the
//! section's state.
//!
//! - **Apply** in Develop is one step of the open photo's history, which
//!   `develop.preset.amount` rescales in place while it is the latest
//!   step. In the Library it applies at 100 % to the selection as one
//!   archive step, like a paste.
//! - **Save** captures groups of the open photo's settings (in the
//!   Library, the current photo's); its LUT is copied to the shared LUT store
//!   so the preset works in any archive.
//! - **Rename, delete, import, export** work on the files; a preset that
//!   cannot be read is listed with why and never rewritten.
//! - **Import Presets…** (in [`import`], #175, #255) imports Lysarkiv,
//!   Lightroom and Camera Raw develop presets, each file's format read
//!   from its content, after a dry-run review, as one archive undo step.
//!   `develop.preset.import` copies one Lysarkiv preset at once (for scripts);
//!   any other file goes to the review.
//! - A failure shows in the problem banner (#255), not only in the
//!   status line and the log.
//!
//! The folder is the per-user data folder's
//! unless `--presets-root` names another; without a window (tests,
//! `--commands`) there is none until one is set, so nothing but the app
//! ever writes to the user's presets.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

mod import;
mod panel;

pub use import::{busy as import_busy, pump as pump_import, writing as import_writing};
pub use panel::{install_panel, publish_rows, sync_state};

use develop_settings::presets::{
    self, DEFAULT_GROUP, FULL_AMOUNT, LutOutcome, Preset, PresetApplication, PresetEntry,
    PresetFolder, PresetGroup, PresetStore,
};
use serde_json::{Value, json};
use slint::ComponentHandle;

use crate::commands::{CommandSpec, ParamKind, ParamSpec, Params, Registry};
use crate::edits::Change;
use crate::library::LibraryController;
use crate::{AppWindow, CompareState, Editor, LibraryState, LoupeState};

/// The per-user data folder presets live in by default, separate from archives.
pub fn default_root() -> Option<PathBuf> {
    presets::user_data_dir()
}

/// The presets, as last listed, and the last preset applied in Develop.
#[derive(Debug, Default)]
pub struct PresetController {
    /// The per-user data folder, which also holds the export profiles
    /// (#298).
    root: Option<PathBuf>,
    store: Option<PresetStore>,
    folders: Vec<PresetFolder>,
    /// The photo it was applied to and the application, while its Amount
    /// may still change.
    applied: Option<(PathBuf, PresetApplication)>,
    /// The Presets section's state (#188, step 2).
    panel: panel::PanelState,
    /// Import Presets…'s review, while it is open (#175, #255).
    import: Option<import::Review>,
    /// Mask presets (#417), in the same per-user data folder.
    pub(crate) masks: crate::mask_presets::MaskPresets,
}

impl PresetController {
    /// Uses the presets folder in `root` (or none).
    pub fn set_root(&mut self, root: Option<&Path>) {
        self.root = root.map(Path::to_path_buf);
        self.store = root.map(PresetStore::in_dir);
        self.masks = crate::mask_presets::MaskPresets::in_dir(root);
        self.applied = None;
        self.panel = panel::PanelState::default();
        self.import = None;
        self.refresh();
    }

    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    /// The presets folder, when there is one.
    pub fn store(&self) -> Option<&PresetStore> {
        self.store.as_ref()
    }

    fn require(&self) -> Result<PresetStore, String> {
        self.store
            .clone()
            .ok_or_else(|| "presets are not available: there is no presets folder".to_owned())
    }

    /// Takes `folders` as the store's, listed off the UI thread after an
    /// import of thousands. The mask presets are left as they are.
    pub fn set_folders(&mut self, folders: Vec<PresetFolder>) {
        self.folders = folders;
    }

    /// Reads the folder again.
    pub fn refresh(&mut self) {
        self.folders = self
            .store
            .as_ref()
            .map(PresetStore::list)
            .unwrap_or_default();
        self.masks.refresh();
    }

    pub fn folders(&self) -> &[PresetFolder] {
        &self.folders
    }

    fn count(&self) -> usize {
        self.folders.iter().map(|folder| folder.presets.len()).sum()
    }
}

/// The presets for `ui.inspect`: the folders, each preset's groups, LUT
/// and whether it can be read, and the last application in Develop.
pub fn inspect(app: &AppWindow, editor: &Editor) -> Value {
    let presets = editor.presets.borrow();
    let folders: Vec<Value> = presets
        .folders
        .iter()
        .map(|folder| {
            json!({
                "group": folder.group,
                "presets": folder.presets.iter().map(inspect_entry).collect::<Vec<_>>(),
            })
        })
        .collect();
    let applied = presets.applied.as_ref().map(|(photo, application)| {
        let latest = editor.photo().as_deref() == Some(photo.as_path())
            && application.is_latest(editor.edits.borrow().document());
        json!({
            "name": application.name(),
            "amount": application.amount(),
            "amount_editable": latest,
        })
    });
    let panel = {
        drop(presets);
        panel::inspect(app, editor)
    };
    let presets = editor.presets.borrow();
    json!({
        "panel": panel,
        "root": presets.store.as_ref().map(|store| store.presets_dir().display().to_string()),
        "luts_root": presets.store.as_ref().map(|store| store.lut_store().dir().display().to_string()),
        "folders": folders,
        "applied": applied,
        "import": import::inspect(editor),
        "groups": PresetGroup::all()
            .into_iter()
            .map(|group| json!({
                "id": group.id(),
                "label": group.label(),
                "default": group.saved_by_default(),
            }))
            .collect::<Vec<_>>(),
    })
}

fn inspect_entry(entry: &PresetEntry) -> Value {
    let file = entry
        .path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    match &entry.preset {
        Ok(preset) => json!({
            "name": entry.name,
            "file": file,
            "groups": preset.groups().iter().map(|group| group.id()).collect::<Vec<_>>(),
            "controls": preset.controls().len(),
            "lut": preset.lut().map(|lut| json!({
                "id": lut.id,
                "name": lut.name,
            })),
            "recipe": preset.recipe().is_some(),
            "favourite": preset.is_favourite(),
            "warnings": entry.warnings,
        }),
        Err(error) => json!({
            "name": entry.name,
            "file": file,
            "error": error,
        }),
    }
}

/// Registers the `develop.preset.*` commands.
pub fn install(app: &AppWindow, library: &Rc<RefCell<LibraryController>>, editor: &Rc<Editor>) {
    let ui = Ui {
        app: app.as_weak(),
        library: Rc::downgrade(library),
        editor: Rc::downgrade(editor),
    };
    let registry = &editor.commands;
    let name = || ParamSpec::required("name", ParamKind::Text, "The preset's name.");
    let group = |doc: &str| ParamSpec::optional("group", ParamKind::Text, doc);
    let find_group = || {
        group(
            "The group (folder) it is in; needed only when several groups have a preset \
             of that name. \"\" is the presets folder itself.",
        )
    };

    registry.register(
        CommandSpec::new(
            "develop.preset.list",
            "List Presets",
            "Reads the presets folder again and says how many presets it has; ui.inspect \
             lists them under `presets`.",
        ),
        || true,
        ui.run(|ui, _| ui.list()),
    );
    registry.register(
        CommandSpec::new(
            "develop.preset.apply",
            "Apply Preset",
            "Applies a preset: to the photo open in Develop as one step (at `amount`, \
             100 by default), or at 100 % to the grid selection as one archive step. \
             Values the preset does not set are kept, as is the photo's process. A LUT \
             the app's LUT store lacks is left out and the rest applies.",
        )
        .param(name())
        .param(find_group())
        .param(ParamSpec::optional(
            "amount",
            ParamKind::Number {
                min: 0.0,
                max: f64::from(FULL_AMOUNT),
            },
            "How much of the preset, in percent (Develop only).",
        )),
        ui.when(has_photos),
        ui.run(|ui, params| {
            ui.apply(
                params.text("name").unwrap_or_default(),
                params.text("group"),
                params.number("amount").map(|amount| amount as f32),
            )
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.preset.amount",
            "Preset Amount",
            "Changes how much of the preset just applied in Develop shows, as the same \
             undo step, while it is the photo's latest step; 0 takes it off.",
        )
        .param(ParamSpec::required(
            "amount",
            ParamKind::Number {
                min: 0.0,
                max: f64::from(FULL_AMOUNT),
            },
            "In percent.",
        )),
        ui.when(editing),
        ui.run(|ui, params| ui.amount(params.number("amount").unwrap_or(100.0) as f32)),
    );
    registry.register(
        CommandSpec::new(
            "develop.preset.save",
            "Save Preset",
            "Saves groups of the open photo's settings (in the grid, the current \
             photo's) as a preset. Its LUT is named by fingerprint: LUTs are app-wide.",
        )
        .param(name())
        .param(group(&format!(
            "The group (folder) to save in; \"{DEFAULT_GROUP}\" by default."
        )))
        .param(ParamSpec::optional(
            "groups",
            ParamKind::Text,
            format!(
                "Comma-separated setting groups to include: {} (`light` is exposure and \
                 tone). By default the look: {}.",
                PresetGroup::all()
                    .iter()
                    .map(|group| group.id())
                    .collect::<Vec<_>>()
                    .join(", "),
                PresetGroup::defaults()
                    .iter()
                    .map(|group| group.id())
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
        ))
        .param(ParamSpec::optional(
            "replace",
            ParamKind::Bool,
            "Replace a preset of that name in the group.",
        )),
        ui.when(has_photos),
        ui.run(|ui, params| {
            ui.save(
                params.text("name").unwrap_or_default(),
                params.text("group"),
                params.text("groups"),
                params.bool("replace").unwrap_or(false),
            )
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.preset.rename",
            "Rename Preset",
            "Renames a preset and/or moves it to another group.",
        )
        .param(name())
        .param(find_group())
        .param(ParamSpec::optional("to", ParamKind::Text, "The new name."))
        .param(ParamSpec::optional(
            "to_group",
            ParamKind::Text,
            "The group to move it to.",
        )),
        || true,
        ui.run(|ui, params| {
            ui.rename(
                params.text("name").unwrap_or_default(),
                params.text("group"),
                params.text("to"),
                params.text("to_group"),
            )
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.preset.delete",
            "Delete Preset",
            "Deletes a preset's file.",
        )
        .param(name())
        .param(find_group()),
        || true,
        ui.run(|ui, params| {
            ui.delete(
                params.text("name").unwrap_or_default(),
                params.text("group"),
            )
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.preset.favourite",
            "Add Preset to Favourites",
            "Adds a preset to the Favourites group at the top of the Presets section, or \
             removes it (toggles without `favourite`). It is kept in the preset's own \
             file, so it follows a rename or a move.",
        )
        .param(name())
        .param(find_group())
        .param(ParamSpec::optional(
            "favourite",
            ParamKind::Bool,
            "In the Favourites.",
        )),
        || true,
        ui.run(|ui, params| {
            ui.favourite(
                params.text("name").unwrap_or_default(),
                params.text("group"),
                params.bool("favourite"),
            )
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.preset.import",
            "Import Preset",
            "Copies a Lysarkiv preset file into a group, under a name not yet in it. A file \
             whose content is another format (a Lightroom template or a Camera Raw \
             preset, whatever its extension) opens Import Presets…'s review instead, as \
             does the picker without `path`.",
        )
        .param(ParamSpec::optional(
            "path",
            ParamKind::Text,
            "The preset file; without it, Import Presets… asks.",
        ))
        .param(group(&format!(
            "The group to import into; \"{DEFAULT_GROUP}\" by default."
        ))),
        || true,
        ui.run_async(|ui, params| async move {
            let path = match params.text("path") {
                Some(path) => PathBuf::from(path),
                None => match crate::library::picker::pick_presets().await {
                    Ok(Some(path)) => return ui.open_import(&path, params.text("group")),
                    Ok(None) => return Ok(()),
                    Err(error) => return ui.fail(error),
                },
            };
            let format = preset_import::Format::of(&path);
            if path.is_file()
                && format.is_some_and(|format| format != preset_import::Format::Lysarkiv)
            {
                return ui.open_import(&path, params.text("group"));
            }
            ui.import(&path, params.text("group"))
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.preset.export",
            "Export Preset",
            "Writes a preset's file to `path` (a file, or a folder to write <name>.json \
             into). Its LUT is named by hash, not copied.",
        )
        .param(name())
        .param(find_group())
        .param(ParamSpec::optional(
            "path",
            ParamKind::Text,
            "Where to write it; without it, a folder picker asks.",
        )),
        || true,
        ui.run_async(|ui, params| async move {
            let path = match params.text("path") {
                Some(path) => PathBuf::from(path),
                None => match crate::library::picker::pick_preset_export_folder().await {
                    Ok(Some(path)) => path,
                    Ok(None) => return Ok(()),
                    Err(error) => return ui.fail(error),
                },
            };
            ui.export(
                params.text("name").unwrap_or_default(),
                params.text("group"),
                &path,
            )
        }),
    );
    import::register(&ui, registry);
    panel::register(&ui, registry);
}

/// The grid with a folder, or Develop with live controls; not while
/// comparing nor in the Loupe.
fn has_photos(app: &AppWindow) -> bool {
    if app.global::<LibraryState>().get_active() {
        app.global::<LibraryState>().get_has_source() && !app.global::<CompareState>().get_active()
    } else {
        editing(app)
    }
}

/// Develop with a photo whose controls are live.
fn editing(app: &AppWindow) -> bool {
    !app.global::<LibraryState>().get_active()
        && !app.global::<CompareState>().get_active()
        && !app.global::<LoupeState>().get_active()
        && app.get_controls_enabled()
}

#[derive(Clone)]
struct Ui {
    app: slint::Weak<AppWindow>,
    library: Weak<RefCell<LibraryController>>,
    editor: Weak<Editor>,
}

/// What a command runs with.
struct Live {
    app: AppWindow,
    library: Rc<RefCell<LibraryController>>,
    editor: Rc<Editor>,
}

impl Ui {
    fn run_async<F: std::future::Future<Output = Result<(), String>> + 'static>(
        &self,
        action: impl Fn(Live, Params) -> F + 'static,
    ) -> impl Fn(&Registry, &Params) -> Result<(), String> + 'static {
        self.run(move |ui, params| {
            let live = Live {
                app: ui.app.clone_strong(),
                library: Rc::clone(&ui.library),
                editor: Rc::clone(&ui.editor),
            };
            crate::library::picker::run(&ui.app, action(live, params.clone()))
        })
    }

    fn when(
        &self,
        predicate: impl Fn(&AppWindow) -> bool + 'static,
    ) -> impl Fn() -> bool + 'static {
        let app = self.app.clone();
        move || app.upgrade().is_some_and(|app| predicate(&app))
    }

    fn run(
        &self,
        action: impl Fn(&Live, &Params) -> Result<(), String> + 'static,
    ) -> impl Fn(&Registry, &Params) -> Result<(), String> + 'static {
        let ui = self.clone();
        move |_, params| {
            let (Some(app), Some(library), Some(editor)) =
                (ui.app.upgrade(), ui.library.upgrade(), ui.editor.upgrade())
            else {
                return Ok(());
            };
            action(
                &Live {
                    app,
                    library,
                    editor,
                },
                params,
            )
        }
    }
}

impl Live {
    fn in_library(&self) -> bool {
        self.app.global::<LibraryState>().get_active()
    }

    fn report(&self, message: String) {
        crate::help::clear_problem(&self.app);
        self.show(message);
    }

    /// Reports something that worked, but not fully (a missing LUT): in
    /// Develop it shows in the problem banner, as a failure does.
    fn warn(&self, message: String) {
        crate::help::show_problem(&self.app, &format!("Presets: {message}"));
        self.show(message);
    }

    /// Shows `message` in the grid's status line. Develop keeps it for
    /// `ui.inspect` only: the status chip over the photo is for render
    /// status and problems, and the Presets panel shows what changed.
    fn show(&self, message: String) {
        if self.in_library() {
            self.library.borrow_mut().report(message);
        } else {
            self.editor.confirm(message);
        }
    }

    /// Reports a failure, in the problem banner (#255) and the Library's
    /// status line, and returns it.
    fn fail(&self, error: impl ToString) -> Result<(), String> {
        let error = error.to_string();
        let message = format!("Presets: {error}");
        crate::help::show_problem(&self.app, &message);
        self.show(message);
        Err(error)
    }

    fn store(&self) -> Result<PresetStore, String> {
        self.editor.presets.borrow().require()
    }

    /// Refuses to save, rename or delete a preset while an import writes
    /// (see [`import::writing`]), saying why.
    fn writable(&self) -> Result<(), String> {
        match self.import_running() {
            Ok(()) => Ok(()),
            Err(error) => self.fail(error),
        }
    }

    fn refresh(&self) {
        self.editor.presets.borrow_mut().refresh();
        publish_rows(&self.app, &self.editor);
    }

    fn find(&self, name: &str, group: Option<&str>) -> Result<(PresetStore, PresetEntry), String> {
        let store = self.store()?;
        let entry = store.find(name, group).map_err(|error| error.to_string())?;
        Ok((store, entry))
    }

    fn list(&self) -> Result<(), String> {
        if let Err(error) = self.store() {
            return self.fail(error);
        }
        self.refresh();
        let presets = self.editor.presets.borrow();
        let groups = presets.folders().len();
        let count = presets.count();
        drop(presets);
        self.report(match count {
            0 => "No presets yet".to_owned(),
            1 => "1 preset".to_owned(),
            count => format!(
                "{count} presets in {groups} group{}",
                if groups == 1 { "" } else { "s" }
            ),
        });
        Ok(())
    }

    fn apply(&self, name: &str, group: Option<&str>, amount: Option<f32>) -> Result<(), String> {
        let (store, entry) = match self.find(name, group) {
            Ok(found) => found,
            Err(error) => return self.fail(error),
        };
        let preset = match entry.preset {
            Ok(preset) => preset,
            Err(error) => return self.fail(format!("“{name}” cannot be read: {error}")),
        };
        let in_library = self.in_library();
        if in_library && amount.is_some_and(|amount| amount < FULL_AMOUNT) {
            return self.fail("the Amount applies to the photo open in Develop");
        }
        self.editor.finish_crop();
        let (preset, lut_note) = match store.prepare_lut(&preset) {
            LutOutcome::None => (preset, None),
            LutOutcome::Present => {
                let kept = self
                    .editor
                    .luts
                    .borrow_mut()
                    .keep_for_archive(&preset, &store);
                match kept {
                    Ok(true) => crate::lut::publish_rows(&self.app, &self.editor),
                    Ok(false) => {}
                    Err(error) => return self.fail(error),
                }
                (preset, None)
            }
            LutOutcome::Missing { name } => (
                preset.without_lut(),
                Some(format!("; LUT “{name}” missing, so the rest was applied")),
            ),
        };
        let lut_missing = lut_note.is_some();
        let note = lut_note.unwrap_or_default();
        if in_library {
            let targets = self.library.borrow().selection_ids();
            let label = presets::apply_label(preset.name(), FULL_AMOUNT);
            let result = self
                .library
                .borrow_mut()
                .apply_preset(&targets, &preset, &label);
            match result {
                Ok(applied) => {
                    crate::settings_changed(&self.library, &self.editor, &applied.photos);
                    self.report(match applied.label {
                        Some(label) => format!("{label}{note}"),
                        None => format!(
                            "Apply Preset: the photos already have “{}”{note}",
                            preset.name()
                        ),
                    });
                    Ok(())
                }
                Err(error) => self.fail(error),
            }
        } else {
            let Some(photo) = self.editor.photo() else {
                return self.fail("no photo open");
            };
            let amount = amount.unwrap_or(FULL_AMOUNT);
            let (change, application) =
                self.editor.edits.borrow_mut().apply_preset(&preset, amount);
            self.editor.apply(Ok(change));
            let message = match &application {
                Some(application) => {
                    format!("{}{note}", presets::apply_label(application.name(), amount))
                }
                None => format!(
                    "Apply Preset: this photo already has “{}”{note}",
                    preset.name()
                ),
            };
            let mut presets = self.editor.presets.borrow_mut();
            presets.panel.applied_from = application
                .as_ref()
                .map(|_| panel::RowKey::preset(&entry.group, &entry.name));
            presets.applied = application.map(|application| (photo, application));
            drop(presets);
            self.editor.apply(Ok(Change::None));
            // A missing LUT needs attention; anything else the Presets
            // panel shows.
            if lut_missing {
                self.warn(message);
            } else {
                self.report(message);
            }
            Ok(())
        }
    }

    fn amount(&self, amount: f32) -> Result<(), String> {
        let photo = self.editor.photo();
        let mut presets = self.editor.presets.borrow_mut();
        let Some((_, application)) = presets
            .applied
            .as_mut()
            .filter(|(applied_to, _)| Some(applied_to) == photo.as_ref())
        else {
            drop(presets);
            return self.fail("apply a preset to this photo first");
        };
        self.editor.finish_crop();
        let result = self
            .editor
            .edits
            .borrow_mut()
            .set_preset_amount(application, amount);
        let label = presets::apply_label(application.name(), application.amount());
        drop(presets);
        match result {
            Ok(change) => {
                self.editor.apply(Ok(change));
                self.report(label);
                Ok(())
            }
            Err(error) => self.fail(error),
        }
    }

    fn save(
        &self,
        name: &str,
        group: Option<&str>,
        groups: Option<&str>,
        replace: bool,
    ) -> Result<(), String> {
        self.writable()?;
        let store = match self.store() {
            Ok(store) => store,
            Err(error) => return self.fail(error),
        };
        let groups = match groups {
            None => PresetGroup::defaults(),
            Some(ids) => match parse_groups(ids) {
                Ok(groups) => groups,
                Err(error) => return self.fail(error),
            },
        };
        let source = match self.source() {
            Ok(source) => source,
            Err(error) => return self.fail(error),
        };
        let preset = Preset::capture(name, &source, &groups);
        let group = group.unwrap_or(DEFAULT_GROUP);
        if let Err(error) = self.editor.luts.borrow().keep_for_preset(&preset, &store) {
            return self.fail(error);
        }
        if let Err(error) = store.save(group, &preset, replace) {
            return self.fail(error);
        }
        self.refresh();
        self.report(format!("Saved preset “{}”", preset.name()));
        Ok(())
    }

    /// The settings a preset is saved from: the photo open in Develop, or
    /// the Library's current photo.
    fn source(&self) -> Result<develop_settings::Adjustments, String> {
        if self.in_library() {
            let id = self
                .library
                .borrow()
                .selected_id()
                .cloned()
                .ok_or("no photo selected")?;
            return Ok(self.library.borrow_mut().settings_of(&id)?.adjustments);
        }
        if self.editor.photo().is_none() {
            return Err("no photo open".to_owned());
        }
        self.editor.finish_crop();
        Ok(self
            .editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .clone())
    }

    fn rename(
        &self,
        name: &str,
        group: Option<&str>,
        to: Option<&str>,
        to_group: Option<&str>,
    ) -> Result<(), String> {
        self.writable()?;
        let (store, entry) = match self.find(name, group) {
            Ok(found) => found,
            Err(error) => return self.fail(error),
        };
        let to = to.unwrap_or(&entry.name);
        let result = store.rename(&entry, to, to_group);
        self.refresh();
        match result {
            Ok(_) => {
                self.report(format!("Renamed preset “{name}” to “{to}”"));
                Ok(())
            }
            Err(error) => self.fail(error),
        }
    }

    fn delete(&self, name: &str, group: Option<&str>) -> Result<(), String> {
        self.writable()?;
        let (store, entry) = match self.find(name, group) {
            Ok(found) => found,
            Err(error) => return self.fail(error),
        };
        let result = store.delete(&entry);
        self.refresh();
        match result {
            Ok(()) => {
                self.report(format!("Deleted preset “{name}”"));
                Ok(())
            }
            Err(error) => self.fail(error),
        }
    }

    /// Adds a preset to the Favourites or removes it: a write to its file,
    /// so refused while an import writes, like a rename.
    fn favourite(
        &self,
        name: &str,
        group: Option<&str>,
        favourite: Option<bool>,
    ) -> Result<(), String> {
        self.writable()?;
        let (store, entry) = match self.find(name, group) {
            Ok(found) => found,
            Err(error) => return self.fail(error),
        };
        let favourite = match (&entry.preset, favourite) {
            (Err(error), _) => return self.fail(format!("“{name}” cannot be read: {error}")),
            (Ok(_), Some(favourite)) => favourite,
            (Ok(preset), None) => !preset.is_favourite(),
        };
        let result = store.set_favourite(&entry, favourite);
        self.refresh();
        match result {
            Ok(()) => {
                self.report(if favourite {
                    format!("Added “{name}” to Favourites")
                } else {
                    format!("Removed “{name}” from Favourites")
                });
                Ok(())
            }
            Err(error) => self.fail(error),
        }
    }

    fn import(&self, path: &Path, group: Option<&str>) -> Result<(), String> {
        self.writable()?;
        let store = match self.store() {
            Ok(store) => store,
            Err(error) => return self.fail(error),
        };
        let result = store.import(path, group.unwrap_or(DEFAULT_GROUP));
        self.refresh();
        match result {
            Ok((preset, _)) => {
                self.report(format!("Imported preset “{}”", preset.name()));
                Ok(())
            }
            Err(error) => self.fail(format!("{} cannot be imported: {error}", path.display())),
        }
    }

    fn export(&self, name: &str, group: Option<&str>, path: &Path) -> Result<(), String> {
        let (store, entry) = match self.find(name, group) {
            Ok(found) => found,
            Err(error) => return self.fail(error),
        };
        match store.export(&entry, path) {
            Ok(written) => {
                self.report(format!("Exported preset “{name}” to {}", written.display()));
                Ok(())
            }
            Err(error) => self.fail(error),
        }
    }
}

/// Save Preset's `groups`: comma-separated group ids.
fn parse_groups(ids: &str) -> Result<Vec<PresetGroup>, String> {
    let mut groups = Vec::new();
    for id in ids.split(',').map(str::trim).filter(|id| !id.is_empty()) {
        let found = PresetGroup::from_id(id).ok_or_else(|| format!("no setting group “{id}”"))?;
        for group in found {
            if !groups.contains(&group) {
                groups.push(group);
            }
        }
    }
    if groups.is_empty() {
        return Err("choose at least one setting group".to_owned());
    }
    Ok(groups)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_parse_by_id_with_light_as_both() {
        assert_eq!(
            parse_groups("light, color,lut").expect("groups"),
            [
                PresetGroup::Exposure,
                PresetGroup::Tone,
                PresetGroup::Section(develop_settings::Section::Color),
                PresetGroup::Section(develop_settings::Section::Lut),
            ]
        );
        assert!(parse_groups("tone,nope").is_err());
        assert!(parse_groups(" , ").is_err());
    }
}
