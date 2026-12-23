//! Mask presets (#417): a mask's edits saved under a name and applied to
//! any mask in one step, app-wide like develop presets, in groups.
//!
//! The Masks tool's panel lists them under the selected mask's sliders:
//! ＋ names the selected mask's edits and saves them in "My Mask
//! Presets"; a click applies a preset to the selected mask as one undo
//! step and × then deletes it; a double-click renames it. Groups open and
//! close for the session. Lightroom's local adjustment presets come in as
//! mask presets through File ▸ Import from Lightroom / Camera Raw…
//! ([`crate::migrate`]), one group per pack.
//!
//! The name field opens with a fresh editor each time (`name-editor`, a
//! new one-item model) and its text is never set from here (#424).

use std::path::Path;
use std::rc::{Rc, Weak};

use develop_settings::MaskEdits;
use develop_settings::mask_presets::{
    DEFAULT_GROUP, MaskPreset, MaskPresetEntry, MaskPresetFolder, MaskPresetStore,
};
use serde_json::{Value, json};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::commands::develop::{commit_masks, editing, mask_index, mask_index_param};
use crate::commands::{CommandSpec, ParamKind, ParamSpec, Params, Registry};
use crate::{AppWindow, Editor, MaskPresetItem, MaskState};

/// The mask presets folder, as last listed, and the panel's state.
#[derive(Debug, Default)]
pub struct MaskPresets {
    store: Option<MaskPresetStore>,
    folders: Vec<MaskPresetFolder>,
    /// Groups closed this session.
    closed: Vec<String>,
    /// What each row of the list is, as last shown.
    rows: Vec<Row>,
    /// The name field, while it is open.
    naming: Option<Naming>,
    /// The preset last applied or saved, as (group, name): Delete's,
    /// while it holds the selected mask's edits.
    chosen: Option<(String, String)>,
    /// Its row, when it is shown and holds them.
    chosen_row: Option<usize>,
    /// The row Delete was clicked once for; a second click deletes it.
    /// Any other publish of the rows (an edit, another mask or photo, a
    /// view change) disarms it.
    armed: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
enum Row {
    Group(String),
    Preset { group: String, name: String },
}

#[derive(Clone, Debug, PartialEq)]
enum Naming {
    Save,
    Rename { group: String, name: String },
}

impl MaskPresets {
    /// The folder in the per-user data folder `root` (or none).
    pub fn in_dir(root: Option<&Path>) -> Self {
        let mut presets = Self {
            store: root.map(MaskPresetStore::in_dir),
            ..Self::default()
        };
        presets.refresh();
        presets
    }

    pub fn store(&self) -> Option<&MaskPresetStore> {
        self.store.as_ref()
    }

    /// Takes `folders` as the store's, listed off the UI thread (5,000
    /// mask presets take about 0.1 s to read).
    pub fn set_folders(&mut self, folders: Vec<MaskPresetFolder>) {
        self.folders = folders;
    }

    /// Reads the folder again.
    pub fn refresh(&mut self) {
        self.folders = self
            .store
            .as_ref()
            .map(MaskPresetStore::list)
            .unwrap_or_default();
    }

    fn require(&self) -> Result<MaskPresetStore, String> {
        self.store
            .clone()
            .ok_or_else(|| "mask presets are not available: there is no presets folder".to_owned())
    }

    fn count(&self) -> usize {
        self.folders.iter().map(|folder| folder.presets.len()).sum()
    }

    /// The list's rows: each group's heading, then (while it is open) its
    /// presets. `current` marks those holding `edits`.
    fn items(&mut self, edits: Option<MaskEdits>) -> Vec<MaskPresetItem> {
        let mut rows = Vec::new();
        let mut items = Vec::new();
        self.chosen_row = None;
        for folder in &self.folders {
            let label = if folder.group.is_empty() {
                "Mask Presets".to_owned()
            } else {
                folder.group.clone()
            };
            let expanded = !self.closed.contains(&folder.group);
            rows.push(Row::Group(folder.group.clone()));
            items.push(MaskPresetItem {
                heading: true,
                label: if expanded {
                    label.into()
                } else {
                    format!("{label} ({})", folder.presets.len()).into()
                },
                expanded,
                current: false,
            });
            if !expanded {
                continue;
            }
            for entry in &folder.presets {
                rows.push(Row::Preset {
                    group: entry.group.clone(),
                    name: entry.name.clone(),
                });
                let preset = entry.preset.as_ref().ok();
                let current = preset
                    .zip(edits)
                    .is_some_and(|(preset, edits)| !edits.is_none() && preset.edits() == edits);
                if current
                    && self
                        .chosen
                        .as_ref()
                        .is_some_and(|(group, name)| *group == entry.group && *name == entry.name)
                {
                    self.chosen_row = Some(items.len());
                }
                items.push(MaskPresetItem {
                    heading: false,
                    label: if preset.is_some() {
                        entry.name.as_str().into()
                    } else {
                        format!("{} (cannot be read)", entry.name).into()
                    },
                    expanded: false,
                    current,
                });
            }
        }
        self.rows = rows;
        items
    }
}

/// Shows the presets in the Masks panel, marking those that hold `edits`
/// (the selected mask's).
pub fn publish_rows(app: &AppWindow, editor: &Editor, edits: Option<MaskEdits>) {
    let Ok(mut presets) = editor.presets.try_borrow_mut() else {
        return;
    };
    let items = presets.masks.items(edits);
    let naming = presets.masks.naming.clone();
    let chosen = presets.masks.chosen_row;
    presets.masks.armed = None;
    drop(presets);
    let state = app.global::<MaskState>();
    crate::masks::set_rows(state.get_presets(), items, |rows| state.set_presets(rows));
    state.set_chosen_preset(chosen.and_then(|row| i32::try_from(row).ok()).unwrap_or(-1));
    state.set_delete_armed(false);
    let (kind, label) = match naming {
        None => ("", String::new()),
        Some(Naming::Save) => ("save", "Name for these edits".to_owned()),
        Some(Naming::Rename { name, .. }) => ("rename", format!("New name for “{name}”")),
    };
    state.set_naming(kind.into());
    state.set_naming_label(label.into());
}

/// Republishes the rows with the selected mask's edits.
fn republish(app: &AppWindow, editor: &Editor) {
    let edits = editor.selected_mask().and_then(|index| {
        editor
            .edits
            .borrow()
            .masks()
            .get(index)
            .map(|mask| mask.edits)
    });
    publish_rows(app, editor, edits);
}

/// Opens the name field with `text`, in a fresh editor, or closes it.
fn open_name(app: &AppWindow, editor: &Editor, naming: Option<Naming>, text: &str) {
    let open = naming.is_some();
    {
        let mut presets = editor.presets.borrow_mut();
        presets.masks.naming = naming;
        presets.masks.armed = None;
    }
    let model: Vec<slint::SharedString> = if open { vec![text.into()] } else { Vec::new() };
    app.global::<MaskState>()
        .set_name_editor(ModelRc::new(VecModel::from(model)));
    republish(app, editor);
}

/// Shows a failure in the problem banner and returns it.
fn fail(app: &AppWindow, editor: &Editor, error: impl ToString) -> Result<(), String> {
    let error = error.to_string();
    let message = format!("Mask presets: {error}");
    crate::help::show_problem(app, &message);
    editor.confirm(message);
    Err(error)
}

/// Keeps `message` for `ui.inspect`; the Masks panel shows what changed,
/// so nothing goes over the photo.
fn report(app: &AppWindow, editor: &Editor, message: String) {
    crate::help::clear_problem(app);
    editor.confirm(message);
}

/// The preset `name` (in `group` when given).
fn find(
    editor: &Editor,
    name: &str,
    group: Option<&str>,
) -> Result<(MaskPresetStore, MaskPresetEntry), String> {
    let store = editor.presets.borrow().masks.require()?;
    let entry = store.find(name, group).map_err(|error| error.to_string())?;
    Ok((store, entry))
}

/// Reads the folder again and shows it.
fn refresh(app: &AppWindow, editor: &Editor) {
    editor.presets.borrow_mut().masks.refresh();
    republish(app, editor);
}

fn save(app: &AppWindow, editor: &Editor, params: &Params) -> Result<(), String> {
    let store = editor.presets.borrow().masks.require()?;
    let index = mask_index(editor, params)?;
    let mask = editor.edits.borrow().masks()[index].clone();
    let name = params.text("name").unwrap_or_default();
    let group = params.text("group").unwrap_or(DEFAULT_GROUP);
    let preset = MaskPreset::capture(name, &mask);
    let path = store
        .save(group, &preset, params.bool("replace").unwrap_or(false))
        .map_err(|error| error.to_string())?;
    choose(editor, &path, preset.name());
    refresh(app, editor);
    report(
        app,
        editor,
        format!("Saved mask preset “{}”", preset.name()),
    );
    Ok(())
}

fn apply(app: &AppWindow, editor: &Editor, params: &Params) -> Result<(), String> {
    let (_, entry) = find(
        editor,
        params.text("name").unwrap_or_default(),
        params.text("group"),
    )?;
    let preset = entry
        .preset
        .clone()
        .map_err(|error| format!("“{}” cannot be read: {error}", entry.name))?;
    editor.presets.borrow_mut().masks.chosen = Some((entry.group.clone(), entry.name.clone()));
    let index =
        mask_index(editor, params).map_err(|_| "there is no mask to apply it to".to_owned())?;
    let mut masks = editor.edits.borrow().masks().to_vec();
    if !preset.apply_to(&mut masks[index]) {
        report(
            app,
            editor,
            format!("“{}” is already this mask's edits", preset.name()),
        );
        return Ok(());
    }
    commit_masks(
        editor,
        &masks,
        &format!("Apply Mask Preset ‘{}’", preset.name()),
        Some(index),
    );
    report(
        app,
        editor,
        format!("Applied mask preset “{}”", preset.name()),
    );
    Ok(())
}

fn rename(app: &AppWindow, editor: &Editor, params: &Params) -> Result<(), String> {
    let (store, entry) = find(
        editor,
        params.text("name").unwrap_or_default(),
        params.text("group"),
    )?;
    let to = params.text("to").unwrap_or(&entry.name).to_owned();
    let path = store
        .rename(&entry, &to, params.text("to_group"))
        .map_err(|error| error.to_string())?;
    let renamed = MaskPreset::new(&to, MaskEdits::default());
    choose(editor, &path, renamed.name());
    refresh(app, editor);
    report(
        app,
        editor,
        format!("Renamed mask preset “{}” to “{}”", entry.name, to.trim()),
    );
    Ok(())
}

fn delete(app: &AppWindow, editor: &Editor, params: &Params) -> Result<(), String> {
    let (store, entry) = find(
        editor,
        params.text("name").unwrap_or_default(),
        params.text("group"),
    )?;
    store.delete(&entry).map_err(|error| error.to_string())?;
    refresh(app, editor);
    report(app, editor, format!("Deleted mask preset “{}”", entry.name));
    Ok(())
}

/// Makes the preset saved at `path` under `name` Delete's.
fn choose(editor: &Editor, path: &Path, name: &str) {
    let group = path
        .parent()
        .filter(|dir| {
            editor
                .presets
                .borrow()
                .masks
                .store()
                .is_none_or(|store| *dir != store.dir())
        })
        .and_then(Path::file_name)
        .map(|group| group.to_string_lossy().into_owned())
        .unwrap_or_default();
    editor.presets.borrow_mut().masks.chosen = Some((group, name.to_owned()));
}

/// The mask presets for `ui.inspect`: the folder, each group's presets
/// with their edits (or why one cannot be read), and the panel's name
/// field and closed groups.
pub fn inspect(editor: &Editor) -> Value {
    let presets = editor.presets.borrow();
    let masks = &presets.masks;
    json!({
        "root": masks.store.as_ref().map(|store| store.dir().display().to_string()),
        "folders": masks.folders.iter().map(|folder| json!({
            "group": folder.group,
            "presets": folder.presets.iter().map(|entry| match &entry.preset {
                Ok(preset) => json!({
                    "name": entry.name,
                    "edits": serde_json::to_value(preset.edits()).unwrap_or(Value::Null),
                }),
                Err(error) => json!({ "name": entry.name, "error": error }),
            }).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "naming": match &masks.naming {
            None => Value::Null,
            Some(Naming::Save) => json!({ "kind": "save" }),
            Some(Naming::Rename { group, name }) => json!({ "kind": "rename", "group": group, "name": name }),
        },
        "closed": masks.closed,
        "chosen": masks.chosen_row.and_then(|row| match masks.rows.get(row)? {
            Row::Preset { group, name } => Some(json!({ "group": group, "name": name })),
            Row::Group(_) => None,
        }),
    })
}

/// A command run with the window and editor while both exist; a failure
/// shows in the problem banner.
fn run(
    app: &AppWindow,
    editor: &Rc<Editor>,
    action: fn(&AppWindow, &Editor, &Params) -> Result<(), String>,
) -> impl Fn(&Registry, &Params) -> Result<(), String> + 'static {
    let ui = app.as_weak();
    let weak: Weak<Editor> = Rc::downgrade(editor);
    move |_, params| match (ui.upgrade(), weak.upgrade()) {
        (Some(app), Some(editor)) => {
            action(&app, &editor, params).or_else(|error| fail(&app, &editor, error))
        }
        _ => Ok(()),
    }
}

/// Registers the `develop.mask.preset.*` commands and connects the
/// panel's list and name field.
pub fn install(app: &AppWindow, editor: &Rc<Editor>) {
    let registry = &editor.commands;
    let name = || ParamSpec::required("name", ParamKind::Text, "The mask preset's name.");
    let find_group = || {
        ParamSpec::optional(
            "group",
            ParamKind::Text,
            "The group it is in; needed only when several groups have a preset of that name.",
        )
    };
    let editing_now = {
        let ui = app.as_weak();
        move || ui.upgrade().is_some_and(|app| editing(&app))
    };
    registry.register(
        CommandSpec::new(
            "develop.mask.preset.list",
            "List Mask Presets",
            "Reads the mask presets folder again and says how many presets it has; \
             ui.inspect lists them under `mask_presets`.",
        ),
        || true,
        run(app, editor, |app, editor, _| {
            editor.presets.borrow().masks.require()?;
            refresh(app, editor);
            let count = editor.presets.borrow().masks.count();
            report(
                app,
                editor,
                match count {
                    1 => "1 mask preset".to_owned(),
                    count => format!("{count} mask presets"),
                },
            );
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.mask.preset.save",
            "Save Mask Preset",
            "Saves a mask's edits (the selected mask's by default) as a mask preset, \
             app-wide: Exposure, Contrast, Highlights, Shadows, Temp, Tint, Saturation, \
             Texture and Clarity, not its shape or Amount.",
        )
        .param(name())
        .param(ParamSpec::optional(
            "group",
            ParamKind::Text,
            format!("The group to save in; \"{DEFAULT_GROUP}\" by default."),
        ))
        .param(mask_index_param())
        .param(ParamSpec::optional(
            "replace",
            ParamKind::Bool,
            "Replace a mask preset of that name in the group.",
        )),
        editing_now.clone(),
        run(app, editor, save),
    );
    registry.register(
        CommandSpec::new(
            "develop.mask.preset.apply",
            "Apply Mask Preset",
            "Sets a mask's edits (the selected mask's by default) to a mask preset's, \
             keeping its shape and Amount, as one undo step.",
        )
        .param(name())
        .param(find_group())
        .param(mask_index_param()),
        editing_now,
        run(app, editor, apply),
    );
    registry.register(
        CommandSpec::new(
            "develop.mask.preset.rename",
            "Rename Mask Preset",
            "Renames a mask preset and/or moves it to another group.",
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
        run(app, editor, rename),
    );
    registry.register(
        CommandSpec::new(
            "develop.mask.preset.delete",
            "Delete Mask Preset",
            "Deletes a mask preset's file.",
        )
        .param(name())
        .param(find_group()),
        || true,
        run(app, editor, delete),
    );
    let ui = app.as_weak();
    registry.register(
        CommandSpec::new(
            "develop.mask.preset.close",
            "Close Mask Preset Name",
            "Closes the mask preset name field without saving (Esc, before the \
             Masks tool's own Esc).",
        ),
        move || {
            ui.upgrade()
                .is_some_and(|app| !app.global::<MaskState>().get_naming().is_empty())
        },
        run(app, editor, |app, editor, _| {
            open_name(app, editor, None, "");
            Ok(())
        }),
    );
    install_panel(app, editor);
}

/// The row `index` of the list as last shown.
fn row(editor: &Editor, index: i32) -> Option<Row> {
    let index = usize::try_from(index).ok()?;
    editor.presets.borrow().masks.rows.get(index).cloned()
}

fn install_panel(app: &AppWindow, editor: &Rc<Editor>) {
    let state = app.global::<MaskState>();
    let callback = |action: fn(&AppWindow, &Editor, Row)| {
        let ui = app.as_weak();
        let weak = Rc::downgrade(editor);
        move |index: i32| {
            if let (Some(app), Some(editor)) = (ui.upgrade(), weak.upgrade())
                && let Some(row) = row(&editor, index)
            {
                editor.presets.borrow_mut().masks.armed = None;
                action(&app, &editor, row);
            }
        }
    };
    state.on_preset_clicked(callback(|app, editor, row| match row {
        Row::Group(group) => {
            {
                let mut presets = editor.presets.borrow_mut();
                let closed = &mut presets.masks.closed;
                match closed.iter().position(|known| *known == group) {
                    Some(at) => {
                        closed.remove(at);
                    }
                    None => closed.push(group),
                }
            }
            republish(app, editor);
        }
        Row::Preset { group, name } => {
            let _ = editor.commands.execute(
                "develop.mask.preset.apply",
                &json!({ "name": name, "group": group }),
            );
        }
    }));
    state.on_preset_rename(callback(|app, editor, row| {
        if let Row::Preset { group, name } = row {
            let text = name.clone();
            open_name(app, editor, Some(Naming::Rename { group, name }), &text);
        }
    }));
    let ui = app.as_weak();
    let weak = Rc::downgrade(editor);
    state.on_preset_delete(move || {
        let (Some(app), Some(editor)) = (ui.upgrade(), weak.upgrade()) else {
            return;
        };
        let chosen = app.global::<MaskState>().get_chosen_preset();
        let Some(Row::Preset { group, name }) = row(&editor, chosen) else {
            return;
        };
        let at = usize::try_from(chosen).ok();
        let armed = editor.presets.borrow().masks.armed;
        if armed.is_some() && armed == at {
            let _ = editor.commands.execute(
                "develop.mask.preset.delete",
                &json!({ "name": name, "group": group }),
            );
        } else {
            // There is no undo: the first click only asks. Armed after its
            // own republish, which disarms like any other.
            republish(&app, &editor);
            editor.presets.borrow_mut().masks.armed = at;
            app.global::<MaskState>().set_delete_armed(true);
            // The × itself says so (highlighted, "Click again to delete
            // it"); nothing goes over the photo.
            editor.confirm(format!("Click × again to delete mask preset “{name}”"));
        }
    });
    let ui = app.as_weak();
    let weak = Rc::downgrade(editor);
    state.on_preset_new(move || {
        let (Some(app), Some(editor)) = (ui.upgrade(), weak.upgrade()) else {
            return;
        };
        let Some(index) = editor.selected_mask() else {
            return;
        };
        let mask = editor
            .edits
            .borrow()
            .masks()
            .get(index)
            .map(|mask| mask.name.clone());
        let suggested = {
            let presets = editor.presets.borrow();
            let name = mask.unwrap_or_else(|| "Mask Preset".to_owned());
            presets.masks.store().map_or(name.clone(), |store| {
                store.unique_name(DEFAULT_GROUP, &name)
            })
        };
        open_name(&app, &editor, Some(Naming::Save), &suggested);
    });
    let ui = app.as_weak();
    let weak = Rc::downgrade(editor);
    state.on_preset_named(move |text| {
        let (Some(app), Some(editor)) = (ui.upgrade(), weak.upgrade()) else {
            return;
        };
        let naming = editor.presets.borrow().masks.naming.clone();
        open_name(&app, &editor, None, "");
        match naming {
            Some(Naming::Save) => {
                let _ = editor.commands.execute(
                    "develop.mask.preset.save",
                    &json!({ "name": text.as_str() }),
                );
            }
            Some(Naming::Rename { group, name }) if text.trim() != name => {
                let _ = editor.commands.execute(
                    "develop.mask.preset.rename",
                    &json!({ "name": name, "group": group, "to": text.as_str() }),
                );
            }
            _ => {}
        }
    });
    let ui = app.as_weak();
    let weak = Rc::downgrade(editor);
    state.on_preset_name_closed(move || {
        if let (Some(app), Some(editor)) = (ui.upgrade(), weak.upgrade())
            && editor.presets.borrow().masks.naming.is_some()
        {
            open_name(&app, &editor, None, "");
        }
    });
}
