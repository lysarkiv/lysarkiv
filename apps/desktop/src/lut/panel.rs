//! The LUTs panel (#368): the app-wide LUT store's folders and LUTs, like
//! the Presets section. Resting on a LUT (or highlighting it with the
//! arrow keys) previews it on the open photo, recording nothing; a click
//! applies it as one step. The row menu renames, moves, duplicates, shows
//! in the Finder and deletes; ⋯ imports a `.cube` file or a folder of them
//! and shows the LUTs folder.
//!
//! Renaming or moving keeps the file's fingerprint, so photos and presets
//! that use it keep their look; their stored name follows
//! ([`super::LutLibrary::rename_references`]). Deleting asks first and
//! says which photos in this catalog and which presets still use the LUT,
//! and that other catalogs were not checked.
//!
//! Every action runs a `develop.luts.*` command, so the control channel
//! and the checks drive it as a click does.

use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use develop_settings::LutInput;
use develop_settings::luts::{LutEntry, LutFolder, Renamed};
use develop_settings::presets::PresetStore;
use serde_json::{Value, json};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::commands::{CommandSpec, ParamKind, ParamSpec, Params, Registry};
use crate::{
    AppWindow, CompareState, DropdownItem, Editor, LayoutState, LibraryState, LoupeState,
    LutPanelState, LutRow,
};

/// The label of LUTs kept in the LUTs folder itself, not a folder.
const UNGROUPED: &str = "Ungrouped";

/// A row of the list: a folder (no name) or one of its LUTs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowKey {
    pub group: String,
    pub name: Option<String>,
}

impl RowKey {
    fn lut(group: &str, name: &str) -> Self {
        Self {
            group: group.to_owned(),
            name: Some(name.to_owned()),
        }
    }

    fn group(group: &str) -> Self {
        Self {
            group: group.to_owned(),
            name: None,
        }
    }

    fn params(&self) -> Value {
        json!({"name": self.name.as_deref().unwrap_or_default(), "group": self.group})
    }

    fn to_json(&self) -> Value {
        json!({"group": self.group, "name": self.name})
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Dialog {
    Move(RowKey),
    Delete(RowKey),
}

/// The panel's state, kept with the LUT library.
#[derive(Debug, Default)]
pub struct PanelState {
    filter: String,
    highlighted: Option<RowKey>,
    /// The LUT the photo previews (a hover or the keys).
    previewing: Option<RowKey>,
    /// The pointer showed the preview, so leaving the list ends it.
    hover_preview: bool,
    /// The rows last published, in order.
    shown: Vec<RowKey>,
    dialog: Option<Dialog>,
}

#[derive(Clone, Debug, PartialEq)]
struct Visible {
    key: RowKey,
    expanded: bool,
    count: usize,
}

/// Each folder, then its LUTs while it is open. A filter shows only LUTs
/// whose name contains it (ignoring case), under their folders, which
/// open while it does.
fn visible_rows(folders: &[LutFolder], filter: &str, collapsed: &[String]) -> Vec<Visible> {
    let filter = filter.trim().to_lowercase();
    let mut rows = Vec::new();
    for folder in folders {
        let matching: Vec<&str> = folder
            .luts
            .iter()
            .map(|entry| entry.name.as_str())
            .filter(|name| filter.is_empty() || name.to_lowercase().contains(&filter))
            .collect();
        if !filter.is_empty() && matching.is_empty() {
            continue;
        }
        let expanded = !filter.is_empty() || !collapsed.contains(&folder.group);
        rows.push(Visible {
            key: RowKey::group(&folder.group),
            expanded,
            count: matching.len(),
        });
        if expanded {
            rows.extend(matching.into_iter().map(|name| Visible {
                key: RowKey::lut(&folder.group, name),
                expanded: false,
                count: 0,
            }));
        }
    }
    rows
}

fn group_label(group: &str) -> &str {
    if group.is_empty() { UNGROUPED } else { group }
}

fn index_of(shown: &[RowKey], key: Option<&RowKey>) -> i32 {
    key.and_then(|key| shown.iter().position(|row| row == key))
        .and_then(|index| i32::try_from(index).ok())
        .unwrap_or(-1)
}

fn heading_index() -> usize {
    crate::edits::panel_headings()
        .iter()
        .position(|heading| heading.id == crate::edits::LUTS_HEADING)
        .unwrap_or(2)
}

fn section_expanded(app: &AppWindow) -> bool {
    !app.global::<LayoutState>()
        .get_collapsed()
        .row_data(heading_index())
        .unwrap_or(false)
}

/// Replaces the rows, changing only those that differ, so a row's hover
/// and a rename in progress survive.
fn set_rows(state: &LutPanelState<'_>, rows: Vec<LutRow>) {
    let current = state.get_rows();
    if let Some(vec) = current.as_any().downcast_ref::<VecModel<LutRow>>() {
        for (index, row) in rows.iter().enumerate() {
            if index >= vec.row_count() {
                vec.push(row.clone());
            } else if vec.row_data(index).as_ref() != Some(row) {
                vec.set_row_data(index, row.clone());
            }
        }
        while vec.row_count() > rows.len() {
            vec.remove(vec.row_count() - 1);
        }
    } else {
        state.set_rows(ModelRc::new(VecModel::from(rows)));
    }
}

/// Rebuilds the rows from the store, the filter, the collapsed folders and
/// the photo's LUT. Cheap, so it runs with every edit (the chosen LUT is
/// marked).
pub fn publish_rows(app: &AppWindow, editor: &Editor) {
    let state = app.global::<LutPanelState>();
    let collapsed: Vec<String> = state
        .get_collapsed_groups()
        .iter()
        .map(|group| group.to_string())
        .collect();
    let (chosen, previewing_preset) = match editor.edits.try_borrow() {
        Ok(edits) => (edits.committed_lut().clone(), edits.previewing_preset()),
        Err(_) => return,
    };
    let Ok(mut library) = editor.luts.try_borrow_mut() else {
        return;
    };
    let visible = visible_rows(library.folders(), &library.panel.filter, &collapsed);
    let mut rows = Vec::with_capacity(visible.len());
    for row in &visible {
        let Some(name) = &row.key.name else {
            rows.push(LutRow {
                kind: "group".into(),
                group: row.key.group.as_str().into(),
                name: group_label(&row.key.group).into(),
                expanded: row.expanded,
                count: i32::try_from(row.count).unwrap_or(i32::MAX),
                ..LutRow::default()
            });
            continue;
        };
        let entry = library
            .entries()
            .iter()
            .find(|entry| entry.group == row.key.group && entry.name == *name);
        rows.push(LutRow {
            kind: "lut".into(),
            group: row.key.group.as_str().into(),
            name: name.as_str().into(),
            input: entry
                .filter(|entry| entry.input != LutInput::Display)
                .map(|entry| entry.input.label())
                .unwrap_or_default()
                .into(),
            chosen: entry.is_some_and(|entry| {
                chosen.id.as_deref() == Some(entry.id.as_str()) && chosen.name == entry.name
            }),
            ..LutRow::default()
        });
    }
    let available = library.store().is_some();
    let empty = if !available {
        "No LUTs folder"
    } else if library.entries().is_empty() {
        "No LUTs yet: ⋯ imports a .cube file or a folder of them"
    } else {
        "No LUT matches the filter"
    };
    let panel = &mut library.panel;
    panel.shown = visible.into_iter().map(|row| row.key).collect();
    if panel
        .highlighted
        .as_ref()
        .is_some_and(|key| !panel.shown.contains(key))
    {
        panel.highlighted = None;
    }
    if !previewing_preset {
        panel.previewing = None;
        panel.hover_preview = false;
    }
    state.set_available(available);
    state.set_filter(panel.filter.as_str().into());
    state.set_empty_text(empty.into());
    state.set_highlighted(index_of(&panel.shown, panel.highlighted.as_ref()));
    state.set_previewing(index_of(&panel.shown, panel.previewing.as_ref()));
    drop(library);
    set_rows(&state, rows);
}

/// The panel for `ui.inspect`'s `luts_panel`.
pub fn inspect(app: &AppWindow, editor: &Editor) -> Value {
    let state = app.global::<LutPanelState>();
    let library = editor.luts.borrow();
    let panel = &library.panel;
    let rows: Vec<Value> = state
        .get_rows()
        .iter()
        .map(|row| {
            let mut value = json!({
                "kind": row.kind.as_str(),
                "group": row.group.as_str(),
                "name": row.name.as_str(),
            });
            if row.kind == "group" {
                value["expanded"] = json!(row.expanded);
                value["count"] = json!(row.count);
            } else {
                value["input"] = json!(row.input.as_str());
                value["chosen"] = json!(row.chosen);
            }
            value
        })
        .collect();
    let dialog = panel.dialog.as_ref().map(|_| {
        json!({
            "kind": state.get_dialog().as_str(),
            "title": state.get_dialog_title().as_str(),
            "note": state.get_dialog_note().as_str(),
            "group": state.get_dialog_group().as_str(),
            "new_group": state.get_new_group(),
            "error": state.get_dialog_error().as_str(),
        })
    });
    json!({
        "expanded": section_expanded(app),
        "available": state.get_available(),
        "filter": panel.filter,
        "rows": rows,
        "empty": state.get_empty_text().as_str(),
        "highlighted": panel.highlighted.as_ref().map(RowKey::to_json),
        "previewing": panel.previewing.as_ref().map(RowKey::to_json),
        "collapsed_groups": state
            .get_collapsed_groups()
            .iter()
            .map(|group| group.to_string())
            .collect::<Vec<_>>(),
        "dialog": dialog,
    })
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
    editor: Weak<Editor>,
}

struct Live {
    app: AppWindow,
    editor: Rc<Editor>,
}

impl Ui {
    fn live(&self) -> Option<Live> {
        Some(Live {
            app: self.app.upgrade()?,
            editor: self.editor.upgrade()?,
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
        move |_, params| match ui.live() {
            Some(live) => action(&live, params),
            None => Ok(()),
        }
    }
}

/// Registers the `develop.luts.*` commands and routes the panel's
/// callbacks to them.
pub fn install(app: &AppWindow, editor: &Rc<Editor>) {
    let ui = Ui {
        app: app.as_weak(),
        editor: Rc::downgrade(editor),
    };
    register(&ui, &editor.commands);
    install_callbacks(app, &ui);
    publish_rows(app, editor);
}

fn name_param() -> ParamSpec {
    ParamSpec::required("name", ParamKind::Text, "The LUT's name.")
}

fn group_param() -> ParamSpec {
    ParamSpec::optional(
        "group",
        ParamKind::Text,
        "The folder it is in; needed only when several folders have a LUT of that name. \
         \"\" is the LUTs folder itself.",
    )
}

fn register(ui: &Ui, registry: &Registry) {
    registry.register(
        CommandSpec::new(
            "develop.luts.list",
            "List LUTs",
            "Reads the LUTs folder again; ui.inspect lists them under `luts` and the \
             panel under `luts_panel`.",
        ),
        || true,
        ui.run(|live, _| {
            live.refresh();
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.luts.filter",
            "Filter LUTs",
            "Shows only LUTs whose name contains `text` (ignoring case), opening their \
             folders; \"\" shows every LUT.",
        )
        .param(ParamSpec::required(
            "text",
            ParamKind::Text,
            "What the names contain.",
        )),
        || true,
        ui.run(|live, params| {
            live.set_filter(params.text("text").unwrap_or_default());
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.luts.highlight",
            "Highlight LUT",
            "Moves the LUTs panel's highlight `delta` rows (Up and Down in its filter), or \
             to a LUT by name, and previews a highlighted LUT on the open photo without \
             recording it.",
        )
        .param(ParamSpec::optional(
            "delta",
            ParamKind::Number {
                min: -1000.0,
                max: 1000.0,
            },
            "Rows to move: -1 up, 1 down.",
        ))
        .param(ParamSpec::optional("name", ParamKind::Text, "A LUT."))
        .param(group_param()),
        ui.when(editing),
        ui.run(|live, params| {
            match params.text("name") {
                Some(name) => {
                    let entry = live.find(name, params.text("group"))?;
                    live.highlight(Some(RowKey::lut(&entry.group, &entry.name)));
                }
                None => live.step(params.number("delta").unwrap_or(1.0) as i32),
            }
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.luts.preview",
            "Preview LUT",
            "Shows a LUT on the open photo without recording anything (as resting the \
             pointer on it does); without `name`, ends the preview.",
        )
        .param(ParamSpec::optional("name", ParamKind::Text, "The LUT."))
        .param(group_param()),
        ui.when(editing),
        ui.run(|live, params| match params.text("name") {
            Some(name) => {
                let entry = live.find(name, params.text("group"))?;
                live.preview(&RowKey::lut(&entry.group, &entry.name))
            }
            None => {
                live.end_preview();
                Ok(())
            }
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.luts.apply",
            "Apply LUT",
            "Applies a LUT to the open photo as one step, keeping its strength (full for a \
             first LUT) and taking the LUT's input.",
        )
        .param(name_param())
        .param(group_param()),
        ui.when(editing),
        ui.run(|live, params| {
            let entry = live.find(
                params.text("name").unwrap_or_default(),
                params.text("group"),
            )?;
            live.apply(&entry);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.luts.import",
            "Import LUTs",
            "Copies a .cube file, or every .cube file in a folder, into the LUTs folder \
             (a folder's LUTs go into folders named after theirs). A LUT already there is \
             not copied again. Nothing is applied.",
        )
        .param(ParamSpec::optional(
            "path",
            ParamKind::Text,
            "A .cube file or a folder; without it, a picker asks.",
        ))
        .param(ParamSpec::optional(
            "folder",
            ParamKind::Bool,
            "Without `path`, the picker asks for a folder rather than a file.",
        )),
        || true,
        {
            let ui = ui.clone();
            move |_, params: &Params| {
                let Some(live) = ui.live() else {
                    return Ok(());
                };
                match params.text("path") {
                    Some(path) => live.import(Path::new(path)),
                    None => {
                        let app = live.app.clone_strong();
                        let folder = params.bool("folder").unwrap_or(false);
                        crate::library::picker::run(&app, async move {
                            match crate::library::picker::pick_luts(folder).await {
                                Ok(Some(path)) => live.import(&path),
                                Ok(None) => Ok(()),
                                Err(error) => live.fail(error),
                            }
                        })
                    }
                }
            }
        },
    );
    registry.register(
        CommandSpec::new(
            "develop.luts.rename",
            "Rename LUT",
            "Renames a LUT and/or moves it to another folder (made if needed). Its \
             fingerprint does not change, so photos and presets that use it keep their \
             look; their stored name follows.",
        )
        .param(name_param())
        .param(group_param())
        .param(ParamSpec::optional("to", ParamKind::Text, "The new name."))
        .param(ParamSpec::optional(
            "to_group",
            ParamKind::Text,
            "The folder to move it to; \"\" is the LUTs folder itself.",
        )),
        || true,
        ui.run(|live, params| {
            live.rename(
                params.text("name").unwrap_or_default(),
                params.text("group"),
                params.text("to"),
                params.text("to_group"),
            )
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.luts.move",
            "Move LUT to Folder…",
            "Opens the Move to Folder dialog for a LUT.",
        )
        .param(name_param())
        .param(group_param()),
        || true,
        ui.run(|live, params| {
            let entry = live.find(
                params.text("name").unwrap_or_default(),
                params.text("group"),
            )?;
            live.open_dialog(Dialog::Move(RowKey::lut(&entry.group, &entry.name)));
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.luts.duplicate",
            "Duplicate LUT",
            "Copies a LUT in its folder under a name not yet in it (\"Name 2\").",
        )
        .param(name_param())
        .param(group_param()),
        || true,
        ui.run(|live, params| {
            live.duplicate(
                params.text("name").unwrap_or_default(),
                params.text("group"),
            )
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.luts.delete",
            "Delete LUT",
            "Without `confirm`, opens the Delete dialog, which says which photos in this \
             archive and which presets use the LUT (other archives are not checked). With \
             `confirm`, deletes its file.",
        )
        .param(name_param())
        .param(group_param())
        .param(ParamSpec::optional(
            "confirm",
            ParamKind::Bool,
            "Delete without asking.",
        )),
        || true,
        ui.run(|live, params| {
            let entry = live.find(
                params.text("name").unwrap_or_default(),
                params.text("group"),
            )?;
            if params.bool("confirm").unwrap_or(false) {
                live.delete(&entry)
            } else {
                live.open_dialog(Dialog::Delete(RowKey::lut(&entry.group, &entry.name)));
                Ok(())
            }
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.luts.reveal",
            "Show LUTs Folder",
            "Shows a LUT's file in the Finder, or the LUTs folder without `name`.",
        )
        .param(ParamSpec::optional("name", ParamKind::Text, "The LUT."))
        .param(group_param()),
        || true,
        ui.run(|live, params| {
            let path = match params.text("name") {
                Some(name) => Some(live.find(name, params.text("group"))?.path),
                None => None,
            };
            live.reveal(path.as_deref())
        }),
    );
}

impl Live {
    fn publish(&self) {
        publish_rows(&self.app, &self.editor);
    }

    fn run(&self, id: &str, params: &Value) -> Result<(), String> {
        self.editor
            .commands
            .execute(id, params)
            .map_err(|error| error.to_string())
    }

    /// Keeps `message` for `ui.inspect`; the LUTs panel shows what
    /// changed, so nothing goes over the photo.
    fn report(&self, message: String) {
        crate::help::clear_problem(&self.app);
        self.editor.confirm(message);
    }

    /// Shows a failure in the problem banner (#255) and returns it.
    fn fail(&self, error: impl ToString) -> Result<(), String> {
        let error = error.to_string();
        let message = format!("LUTs: {error}");
        crate::help::show_problem(&self.app, &message);
        self.editor.confirm(message);
        Err(error)
    }

    fn find(&self, name: &str, group: Option<&str>) -> Result<LutEntry, String> {
        let found = self.editor.luts.borrow().find_named(name, group);
        found.inspect_err(|error| {
            let _ = self.fail(error);
        })
    }

    fn presets(&self) -> Option<PresetStore> {
        self.editor.presets.borrow().store().cloned()
    }

    fn refresh(&self) {
        self.editor.luts.borrow_mut().refresh();
        self.publish();
        crate::presets::publish_rows(&self.app, &self.editor);
    }

    fn set_filter(&self, text: &str) {
        {
            let mut library = self.editor.luts.borrow_mut();
            if library.panel.filter == text {
                return;
            }
            library.panel.filter = text.to_owned();
        }
        self.publish();
        let first = if text.trim().is_empty() {
            None
        } else {
            self.editor
                .luts
                .borrow()
                .panel
                .shown
                .iter()
                .find(|key| key.name.is_some())
                .cloned()
        };
        self.editor.luts.borrow_mut().panel.highlighted = first;
        self.publish();
    }

    fn step(&self, delta: i32) {
        let next = {
            let library = self.editor.luts.borrow();
            let panel = &library.panel;
            if panel.shown.is_empty() {
                None
            } else {
                let last = panel.shown.len() as i32 - 1;
                let current = index_of(&panel.shown, panel.highlighted.as_ref());
                let index = if current < 0 {
                    if delta < 0 { last } else { 0 }
                } else {
                    (current + delta).clamp(0, last)
                };
                panel.shown.get(index as usize).cloned()
            }
        };
        self.highlight(next);
    }

    fn highlight(&self, key: Option<RowKey>) {
        self.editor
            .luts
            .borrow_mut()
            .panel
            .highlighted
            .clone_from(&key);
        self.publish();
        match key {
            Some(key) if key.name.is_some() && editing(&self.app) => {
                let _ = self.preview(&key);
            }
            _ => self.end_preview(),
        }
    }

    fn entry_of(&self, key: &RowKey) -> Option<LutEntry> {
        let name = key.name.as_deref()?;
        self.editor
            .luts
            .borrow()
            .entries()
            .iter()
            .find(|entry| entry.group == key.group && entry.name == name)
            .cloned()
    }

    fn preview(&self, key: &RowKey) -> Result<(), String> {
        let Some(entry) = self.entry_of(key) else {
            return self.fail(format!(
                "no LUT “{}”",
                key.name.as_deref().unwrap_or_default()
            ));
        };
        let lut = super::chosen(self.editor.edits.borrow().committed_lut(), &entry);
        let change = self.editor.edits.borrow_mut().preview_lut(lut);
        {
            let mut library = self.editor.luts.borrow_mut();
            library.panel.previewing = Some(key.clone());
            library.panel.hover_preview = false;
        }
        self.editor.apply(Ok(change));
        self.publish();
        Ok(())
    }

    fn end_preview(&self) {
        let previewing = {
            let mut library = self.editor.luts.borrow_mut();
            library.panel.hover_preview = false;
            library.panel.previewing.take().is_some()
        };
        if previewing {
            let change = self.editor.edits.borrow_mut().end_preset_preview();
            self.editor.apply(Ok(change));
        }
        self.publish();
    }

    fn apply(&self, entry: &LutEntry) {
        {
            let mut library = self.editor.luts.borrow_mut();
            library.panel.previewing = None;
            library.panel.hover_preview = false;
        }
        self.editor.finish_crop();
        let lut = super::chosen(self.editor.edits.borrow().committed_lut(), entry);
        let label = format!("LUT: {}", entry.name);
        let change = self.editor.edits.borrow_mut().set_lut(lut, &label);
        self.editor.apply(Ok(change));
        self.publish();
    }

    fn accept(&self) {
        let key = self.editor.luts.borrow().panel.highlighted.clone();
        match key {
            Some(key) if key.name.is_some() => {
                let _ = self.run("develop.luts.apply", &key.params());
                self.app.invoke_focus_current();
            }
            Some(key) => self.toggle_group(&key.group, None),
            None => {
                self.end_preview();
                self.app.invoke_focus_current();
            }
        }
    }

    fn escape(&self) {
        {
            let mut library = self.editor.luts.borrow_mut();
            library.panel.highlighted = None;
            library.panel.filter.clear();
        }
        self.end_preview();
        self.app
            .global::<LutPanelState>()
            .set_filter(SharedString::new());
        self.publish();
        self.app.invoke_focus_current();
    }

    fn toggle_group(&self, group: &str, expanded: Option<bool>) {
        let mut params = json!({"group": group});
        if let Some(expanded) = expanded {
            params["expanded"] = json!(expanded);
        }
        let _ = self.run("develop.luts.group", &params);
        self.publish();
    }

    fn expand(&self, expanded: bool) {
        let Some(key) = self.editor.luts.borrow().panel.highlighted.clone() else {
            return;
        };
        if key.name.is_some() && !expanded {
            self.end_preview();
            self.editor.luts.borrow_mut().panel.highlighted = Some(RowKey::group(&key.group));
        }
        if key.name.is_none() || !expanded {
            self.toggle_group(&key.group, Some(expanded));
        }
    }

    fn row_key(&self, index: i32) -> Option<RowKey> {
        let index = usize::try_from(index).ok()?;
        self.editor.luts.borrow().panel.shown.get(index).cloned()
    }

    fn activate(&self, index: i32) {
        let Some(key) = self.row_key(index) else {
            return;
        };
        if key.name.is_some() {
            let _ = self.run("develop.luts.apply", &key.params());
        } else {
            self.toggle_group(&key.group, None);
        }
    }

    fn hovered(&self, index: i32) {
        match self.row_key(index) {
            Some(key) if key.name.is_some() && editing(&self.app) => {
                if self.preview(&key).is_ok() {
                    self.editor.luts.borrow_mut().panel.hover_preview = true;
                }
            }
            Some(_) => {}
            None => {
                if self.editor.luts.borrow().panel.hover_preview {
                    self.end_preview();
                }
            }
        }
    }

    fn row_action(&self, index: i32, action: &str) {
        let Some(key) = self.row_key(index).filter(|key| key.name.is_some()) else {
            return;
        };
        let command = match action {
            "move" => "develop.luts.move",
            "delete" => "develop.luts.delete",
            "duplicate" => "develop.luts.duplicate",
            "reveal" => "develop.luts.reveal",
            _ => return,
        };
        let _ = self.run(command, &key.params());
    }

    fn rename_row(&self, index: i32, to: &str) {
        let to = to.trim();
        let Some(key) = self.row_key(index) else {
            return;
        };
        if to.is_empty() || key.name.as_deref() == Some(to) {
            return;
        }
        let mut params = key.params();
        params["to"] = json!(to);
        let _ = self.run("develop.luts.rename", &params);
    }

    fn store(&self) -> Result<develop_settings::luts::LutStore, String> {
        let store = self.editor.luts.borrow().store().cloned();
        match store {
            Some(store) => Ok(store),
            None => self
                .fail("there is no LUTs folder")
                .map(|()| unreachable!()),
        }
    }

    fn import(&self, path: &Path) -> Result<(), String> {
        let store = self.store()?;
        let outcomes = if path.is_dir() {
            store.import_folder(path)
        } else {
            vec![(path.to_path_buf(), store.import(path, ""))]
        };
        self.refresh();
        if outcomes.is_empty() {
            return self.fail(format!("no .cube LUT in {}", path.display()));
        }
        let added = outcomes
            .iter()
            .filter(|(_, outcome)| outcome.as_ref().is_ok_and(|imported| imported.added))
            .count();
        let already = outcomes
            .iter()
            .filter(|(_, outcome)| outcome.as_ref().is_ok_and(|imported| !imported.added))
            .count();
        let failed: Vec<String> = outcomes
            .iter()
            .filter_map(|(path, outcome)| {
                outcome.as_ref().err().map(|error| {
                    format!(
                        "{}: {error}",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    )
                })
            })
            .collect();
        let mut message = format!("Imported {}", counted(added, "LUT", "LUTs"));
        if already > 0 {
            message.push_str(&format!("; {already} already there"));
        }
        if failed.is_empty() {
            self.report(message);
            Ok(())
        } else {
            message.push_str(&format!("; not imported: {}", failed.join("; ")));
            self.fail(message)
        }
    }

    fn rename(
        &self,
        name: &str,
        group: Option<&str>,
        to: Option<&str>,
        to_group: Option<&str>,
    ) -> Result<(), String> {
        // A rename rewrites the presets that use the LUT; an import knows
        // the presets it wrote by their bytes, so none change meanwhile.
        if crate::presets::import_writing(&self.editor) {
            return self.fail("an import is still running or stopping");
        }
        let entry = self.find(name, group)?;
        let store = self.store()?;
        let renamed = match store.rename(&entry, to.unwrap_or(&entry.name), to_group) {
            Ok(renamed) => renamed,
            Err(error) => return self.fail(error),
        };
        self.editor.luts.borrow_mut().refresh();
        let change = Renamed {
            id: &entry.id,
            from: &entry.name,
            to: &renamed.name,
        };
        let presets = self.presets();
        let counts = self
            .editor
            .luts
            .borrow()
            .rename_references(Some(change), presets.as_ref());
        let names = store.names_by_id();
        self.editor.edits.borrow_mut().rename_lut(|id, current| {
            develop_settings::luts::pick_name(&names, Some(change), id, current)
        });
        self.editor.presets.borrow_mut().refresh();
        self.refresh();
        self.editor.sync_ui(&self.app);
        let what = if renamed.group != entry.group && renamed.name == entry.name {
            format!(
                "Moved LUT “{}” to {}",
                entry.name,
                group_label(&renamed.group)
            )
        } else {
            format!("Renamed LUT “{}” to “{}”", entry.name, renamed.name)
        };
        match counts {
            Ok((photos, presets)) => {
                self.report(format!(
                    "{what}; {} and {} updated",
                    counted(photos, "photo", "photos"),
                    counted(presets, "preset", "presets")
                ));
                Ok(())
            }
            Err(error) => self.fail(format!(
                "{what}, but the photos' and presets' names were not updated: {error}"
            )),
        }
    }

    fn duplicate(&self, name: &str, group: Option<&str>) -> Result<(), String> {
        let entry = self.find(name, group)?;
        let store = self.store()?;
        match store.duplicate(&entry) {
            Ok(copy) => {
                self.refresh();
                self.report(format!(
                    "Duplicated LUT “{}” as “{}”",
                    entry.name, copy.name
                ));
                Ok(())
            }
            Err(error) => self.fail(error),
        }
    }

    /// What deleting `entry` would affect, for the Delete dialog: the
    /// photos in this catalog and the presets that use it, and that other
    /// catalogs were not checked. A copy with the same fingerprint keeps
    /// them working.
    fn delete_note(&self, entry: &LutEntry) -> String {
        let library = self.editor.luts.borrow();
        let other_copy = library
            .entries()
            .iter()
            .find(|other| other.id == entry.id && other.path != entry.path)
            .map(|other| other.name.clone());
        if let Some(other) = other_copy {
            return format!(
                "A copy of this LUT, “{other}”, stays, so photos and presets that use it \
                 keep their look. The file is deleted."
            );
        }
        let catalog = library.catalog().map(Path::to_path_buf);
        drop(library);
        let catalog_name = catalog
            .as_deref()
            .and_then(Path::file_stem)
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        let photos = catalog
            .as_deref()
            .filter(|catalog| catalog.is_file())
            .map(|catalog| {
                catalog_sqlite::EditCatalog::open(catalog)
                    .and_then(|catalog| catalog.photos_using_lut(&entry.id))
            });
        let presets = self
            .presets()
            .map(|store| store.using_lut(&entry.id))
            .unwrap_or_default();
        let photos_text = match &photos {
            Some(Ok(paths)) if paths.is_empty() => {
                format!("No photo in this archive (“{catalog_name}”) uses it.")
            }
            Some(Ok(paths)) => format!(
                "{} in this archive (“{catalog_name}”) {} it: {}.",
                counted(paths.len(), "photo", "photos"),
                if paths.len() == 1 { "uses" } else { "use" },
                list_names(paths.iter().map(|path| {
                    path.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                }))
            ),
            Some(Err(error)) => {
                format!("This archive (“{catalog_name}”) could not be checked: {error}.")
            }
            None => "No archive is open, so no photos were checked.".to_owned(),
        };
        let presets_text = if presets.is_empty() {
            "No preset uses it.".to_owned()
        } else {
            format!(
                "{} {} it: {}.",
                counted(presets.len(), "preset", "presets"),
                if presets.len() == 1 { "uses" } else { "use" },
                list_names(presets.iter().map(|(group, name)| {
                    if group.is_empty() {
                        name.clone()
                    } else {
                        format!("{group} ▸ {name}")
                    }
                }))
            )
        };
        format!(
            "{photos_text} {presets_text} Other archives were not checked; photos there \
             that use it will show it as missing. The file is deleted."
        )
    }

    fn delete(&self, entry: &LutEntry) -> Result<(), String> {
        let store = self.store()?;
        match store.delete(entry) {
            Ok(()) => {
                self.refresh();
                self.editor.sync_ui(&self.app);
                self.report(format!("Deleted LUT “{}”", entry.name));
                Ok(())
            }
            Err(error) => self.fail(error),
        }
    }

    fn reveal(&self, path: Option<&Path>) -> Result<(), String> {
        let dir = self.store()?.dir().to_path_buf();
        if let Err(error) = std::fs::create_dir_all(&dir) {
            return self.fail(format!("{}: {error}", dir.display()));
        }
        let target: PathBuf = path.map_or(dir, Path::to_path_buf);
        // The checks never open the Finder.
        if crate::test_support::enabled() {
            self.report(format!("Show in Finder: {}", target.display()));
            return Ok(());
        }
        let mut command = std::process::Command::new(if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        });
        if path.is_some() && cfg!(target_os = "macos") {
            command.arg("-R");
        }
        match command.arg(&target).spawn() {
            Ok(_) => Ok(()),
            Err(error) => self.fail(format!("cannot show {}: {error}", target.display())),
        }
    }

    fn open_dialog(&self, dialog: Dialog) {
        let state = self.app.global::<LutPanelState>();
        let (Dialog::Move(key) | Dialog::Delete(key)) = &dialog;
        let Some(entry) = self.entry_of(key) else {
            return;
        };
        state.set_dialog_error(SharedString::new());
        state.set_new_group(false);
        match &dialog {
            Dialog::Move(_) => {
                let mut items = vec![DropdownItem {
                    label: UNGROUPED.into(),
                    id: "root".into(),
                    ..DropdownItem::default()
                }];
                for folder in self.editor.luts.borrow().folders() {
                    if !folder.group.is_empty() {
                        items.push(DropdownItem {
                            label: folder.group.as_str().into(),
                            id: folder.group.as_str().into(),
                            ..DropdownItem::default()
                        });
                    }
                }
                items.push(DropdownItem {
                    label: "New Folder…".into(),
                    id: "new".into(),
                    ..DropdownItem::default()
                });
                state.set_group_items(ModelRc::new(VecModel::from(items)));
                state.set_dialog_group(group_label(&entry.group).into());
                state.set_dialog_title(format!("Move “{}” to Folder", entry.name).into());
                state.set_dialog_note("Photos and presets that use it keep their look.".into());
                state.set_confirm_label("Move".into());
                state.set_dialog("move".into());
            }
            Dialog::Delete(_) => {
                state.set_dialog_title(format!("Delete LUT “{}”?", entry.name).into());
                state.set_dialog_note(self.delete_note(&entry).into());
                state.set_confirm_label("Delete".into());
                state.set_dialog("delete".into());
            }
        }
        self.editor.luts.borrow_mut().panel.dialog = Some(dialog);
    }

    fn close_dialog(&self) {
        self.editor.luts.borrow_mut().panel.dialog = None;
        self.app
            .global::<LutPanelState>()
            .set_dialog(SharedString::new());
    }

    fn confirm_dialog(&self) {
        let Some(dialog) = self.editor.luts.borrow().panel.dialog.clone() else {
            return;
        };
        let state = self.app.global::<LutPanelState>();
        let result = match &dialog {
            Dialog::Move(key) => {
                let new_group = state.get_new_group();
                let typed = state.get_dialog_group().trim().to_owned();
                if new_group && typed.is_empty() {
                    state.set_dialog_error("Name the new folder.".into());
                    return;
                }
                let group = if !new_group && typed == UNGROUPED {
                    String::new()
                } else {
                    typed
                };
                let mut params = key.params();
                params["to_group"] = json!(group);
                self.run("develop.luts.rename", &params)
            }
            Dialog::Delete(key) => {
                let mut params = key.params();
                params["confirm"] = json!(true);
                self.run("develop.luts.delete", &params)
            }
        };
        match result {
            Ok(()) => self.close_dialog(),
            Err(error) => state.set_dialog_error(error.into()),
        }
    }
}

fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// Up to five names, then "and N more".
fn list_names(names: impl Iterator<Item = String>) -> String {
    let names: Vec<String> = names.collect();
    let shown = names.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
    if names.len() > 5 {
        format!("{shown} and {} more", names.len() - 5)
    } else {
        shown
    }
}

fn install_callbacks(app: &AppWindow, ui: &Ui) {
    let state = app.global::<LutPanelState>();
    let with = |action: fn(&Live)| {
        let ui = ui.clone();
        move || {
            if let Some(live) = ui.live() {
                action(&live);
            }
        }
    };
    state.on_accept(with(Live::accept));
    state.on_escape(with(Live::escape));
    state.on_dialog_cancel(with(Live::close_dialog));
    state.on_dialog_confirm(with(Live::confirm_dialog));
    state.on_refresh(with(Live::publish));
    state.on_blurred(with(|live| {
        let keys = {
            let library = live.editor.luts.borrow();
            library.panel.previewing.is_some() && !library.panel.hover_preview
        };
        if keys {
            live.end_preview();
        }
    }));
    let with_int = |action: fn(&Live, i32)| {
        let ui = ui.clone();
        move |value: i32| {
            if let Some(live) = ui.live() {
                action(&live, value);
            }
        }
    };
    state.on_hovered(with_int(Live::hovered));
    state.on_activate(with_int(Live::activate));
    state.on_step(with_int(Live::step));
    let handle = ui.clone();
    state.on_expand(move |expanded| {
        if let Some(live) = handle.live() {
            live.expand(expanded);
        }
    });
    let handle = ui.clone();
    state.on_filter_edited(move |text| {
        if let Some(live) = handle.live() {
            let _ = live.run("develop.luts.filter", &json!({"text": text.as_str()}));
        }
    });
    let handle = ui.clone();
    state.on_row_action(move |index, action| {
        if let Some(live) = handle.live() {
            live.row_action(index, &action);
        }
    });
    let handle = ui.clone();
    state.on_rename(move |index, to| {
        if let Some(live) = handle.live() {
            live.rename_row(index, &to);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(group: &str, names: &[&str]) -> LutFolder {
        LutFolder {
            group: group.to_owned(),
            luts: names
                .iter()
                .map(|name| LutEntry {
                    id: "ab".repeat(32),
                    name: (*name).to_owned(),
                    group: group.to_owned(),
                    input: LutInput::Display,
                    path: PathBuf::from(format!("{name}.cube")),
                })
                .collect(),
        }
    }

    fn names(rows: &[Visible]) -> Vec<String> {
        rows.iter()
            .map(|row| match &row.key.name {
                Some(name) => format!("  {name}"),
                None => format!("{} ({})", row.key.group, row.count),
            })
            .collect()
    }

    #[test]
    fn rows_are_folders_then_their_luts_and_a_filter_opens_matches() {
        let folders = [
            folder("", &["Loose"]),
            folder("Film", &["Eterna", "Provia"]),
        ];
        assert_eq!(
            names(&visible_rows(&folders, "", &["Film".to_owned()])),
            [" (1)", "  Loose", "Film (2)"]
        );
        assert_eq!(
            names(&visible_rows(&folders, "PRO", &["Film".to_owned()])),
            ["Film (1)", "  Provia"]
        );
        assert!(visible_rows(&folders, "zzz", &[]).is_empty());
    }
}
