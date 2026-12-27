//! The Develop panel's Presets section (#188, step 2): the rows, the
//! hover and key previews, the Amount row, the row and heading menus, the
//! Save / Move / Update / Delete dialog and Photo ▸ Apply Preset.
//!
//! Every action runs a `develop.preset.*` command, so the control channel
//! and the tests drive the section as a click does. A preview (a preset
//! under the pointer for `DevelopMetrics.preset-hover-delay`, or highlighted by
//! the arrow keys, or its Amount being dragged) is the open photo's live
//! state only: nothing is recorded, and any other edit drops it first
//! ([`crate::edits::EditController::preview_preset`]).
//!
//! The rows are rebuilt ([`publish_rows`]) when the presets, the filter,
//! the highlight or a group's collapse change; [`sync_state`] runs with
//! every other edit and only updates the Amount row and the heading's
//! note.

use std::rc::Rc;

use develop_settings::presets::{FULL_AMOUNT, PresetGroup};
use serde_json::{Value, json};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use super::{Live, Ui, editing, has_photos};
use crate::commands::{CommandSpec, ParamKind, ParamSpec, Registry};
use crate::{
    AppWindow, ControlRow, CropState, DropdownItem, Editor, LayoutState, MaskState,
    PresetMenuGroup, PresetMenuItem, PresetRow, PresetState, SettingsGroup,
};

/// The label of presets kept in the presets folder itself, not a group.
const UNGROUPED: &str = "Ungrouped";
/// The Favourites group's key (#439), for `develop.preset.group` and the
/// layout. No group folder can have it: the store skips names starting
/// with a dot.
pub const FAVOURITES: &str = ".favourites";
const FAVOURITES_LABEL: &str = "Favourites";
/// How many setting groups a row names before "+N".
const SUMMARY_GROUPS: usize = 2;
/// The Amount row's control id.
const AMOUNT_ID: &str = "preset.amount";

/// A row of the list: a group (no name) or one of its presets. A preset
/// in the Favourites group keeps its own group, and is `favourite`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowKey {
    pub group: String,
    pub name: Option<String>,
    pub favourite: bool,
}

impl RowKey {
    pub fn preset(group: &str, name: &str) -> Self {
        Self {
            group: group.to_owned(),
            name: Some(name.to_owned()),
            favourite: false,
        }
    }

    fn favourite(group: &str, name: &str) -> Self {
        Self {
            favourite: true,
            ..Self::preset(group, name)
        }
    }

    fn group(group: &str) -> Self {
        Self {
            group: group.to_owned(),
            name: None,
            favourite: false,
        }
    }

    /// The group whose heading the row is under.
    fn heading(&self) -> &str {
        if self.favourite {
            FAVOURITES
        } else {
            &self.group
        }
    }

    fn params(&self) -> Value {
        json!({"name": self.name.as_deref().unwrap_or_default(), "group": self.group})
    }

    fn to_json(&self) -> Value {
        let mut value = json!({"group": self.group, "name": self.name});
        if self.favourite {
            value["favourite"] = json!(true);
        }
        value
    }
}

/// What the dialog is for.
#[derive(Clone, Debug, PartialEq)]
enum DialogKind {
    Save,
    Move(RowKey),
    Update(RowKey),
    Delete(RowKey),
}

#[derive(Clone, Debug)]
struct Dialog {
    kind: DialogKind,
    /// The Save dialog's setting groups and whether each is ticked.
    parts: Vec<(PresetGroup, bool)>,
    /// A Save that would replace a preset of that name was confirmed once.
    replace: bool,
}

/// The section's state, kept with the presets.
#[derive(Debug, Default)]
pub struct PanelState {
    filter: String,
    highlighted: Option<RowKey>,
    /// The preset the photo previews (a hover or the keys).
    previewing: Option<RowKey>,
    /// The pointer resting on a row showed the preview, so leaving the
    /// list ends it; the keys' preview lasts until the filter lets go.
    hover_preview: bool,
    /// L expanded the section, so Esc collapses it again.
    opened_by_key: bool,
    focus_request: i32,
    /// The rows last published, in order.
    shown: Vec<RowKey>,
    dialog: Option<Dialog>,
    /// The preset the Amount belongs to.
    pub applied_from: Option<RowKey>,
    /// The Amount while it is dragged.
    amount_drag: Option<f32>,
}

/// One visible row, before it is dressed for the window.
#[derive(Clone, Debug, PartialEq)]
struct Visible {
    key: RowKey,
    expanded: bool,
    count: usize,
}

/// The rows shown: the Favourites (#439), when there are any, then each
/// group (sorted by name, the presets folder's own presets first), each
/// followed by its presets if it is open. A filter shows only presets
/// whose name contains it (ignoring case), under their groups, which open
/// while it does.
fn visible_rows(
    folders: &[develop_settings::presets::PresetFolder],
    filter: &str,
    collapsed: &[String],
) -> Vec<Visible> {
    let filter = filter.trim().to_lowercase();
    let mut rows = Vec::new();
    let mut favourites: Vec<(&str, &str)> = folders
        .iter()
        .flat_map(|folder| {
            folder
                .presets
                .iter()
                .filter(|entry| {
                    entry
                        .preset
                        .as_ref()
                        .is_ok_and(|preset| preset.is_favourite())
                })
                .map(|entry| (folder.group.as_str(), entry.name.as_str()))
        })
        .filter(|(_, name)| filter.is_empty() || name.to_lowercase().contains(&filter))
        .collect();
    favourites.sort_by_cached_key(|(group, name)| (name.to_lowercase(), group.to_lowercase()));
    if !favourites.is_empty() {
        let expanded = !filter.is_empty() || !collapsed.iter().any(|group| group == FAVOURITES);
        rows.push(Visible {
            key: RowKey::group(FAVOURITES),
            expanded,
            count: favourites.len(),
        });
        if expanded {
            rows.extend(favourites.into_iter().map(|(group, name)| Visible {
                key: RowKey::favourite(group, name),
                expanded: false,
                count: 0,
            }));
        }
    }
    for folder in folders {
        let matching: Vec<&str> = folder
            .presets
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
                key: RowKey::preset(&folder.group, name),
                expanded: false,
                count: 0,
            }));
        }
    }
    rows
}

fn group_label(group: &str) -> &str {
    match group {
        "" => UNGROUPED,
        FAVOURITES => FAVOURITES_LABEL,
        group => group,
    }
}

/// A row's summary of what a preset sets: two groups' short labels, then
/// "+N" for the rest ("Tone, Colour +3").
fn summary(groups: &[PresetGroup]) -> String {
    let mut summary = groups
        .iter()
        .take(SUMMARY_GROUPS)
        .map(|group| group.short_label())
        .collect::<Vec<_>>()
        .join(", ");
    if groups.len() > SUMMARY_GROUPS {
        summary.push_str(&format!(" +{}", groups.len() - SUMMARY_GROUPS));
    }
    summary
}

fn shared<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

/// Replaces `model`'s rows with `rows`, changing only those that differ,
/// so the rows' elements (a hover, a rename in progress) survive.
fn update_model<T: Clone + PartialEq + 'static>(model: &ModelRc<T>, rows: Vec<T>) -> bool {
    let Some(vec) = model.as_any().downcast_ref::<VecModel<T>>() else {
        return false;
    };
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
    true
}

fn set_rows<T: Clone + PartialEq + 'static>(
    current: ModelRc<T>,
    rows: Vec<T>,
    set: impl FnOnce(ModelRc<T>),
) {
    if !update_model(&current, rows.clone()) {
        set(shared(rows));
    }
}

/// The section's heading index in `LayoutState.collapsed`.
fn heading_index() -> usize {
    crate::edits::panel_headings()
        .iter()
        .position(|heading| heading.id == crate::edits::PRESETS_HEADING)
        .unwrap_or(1)
}

fn section_expanded(app: &AppWindow) -> bool {
    !app.global::<LayoutState>()
        .get_collapsed()
        .row_data(heading_index())
        .unwrap_or(false)
}

/// Rebuilds the rows, the menu and the highlight from the presets, the
/// filter and the collapsed groups.
pub fn publish_rows(app: &AppWindow, editor: &Editor) {
    let state = app.global::<PresetState>();
    let collapsed: Vec<String> = state
        .get_collapsed_groups()
        .iter()
        .map(|group| group.to_string())
        .collect();
    let mut presets = editor.presets.borrow_mut();
    let visible = visible_rows(&presets.folders, &presets.panel.filter, &collapsed);
    let store = presets.store.clone();
    let mut rows = Vec::with_capacity(visible.len());
    for row in &visible {
        let Some(name) = &row.key.name else {
            rows.push(PresetRow {
                kind: "group".into(),
                group: row.key.group.as_str().into(),
                name: group_label(&row.key.group).into(),
                expanded: row.expanded,
                count: i32::try_from(row.count).unwrap_or(i32::MAX),
                ..PresetRow::default()
            });
            continue;
        };
        let entry = presets
            .folders
            .iter()
            .find(|folder| folder.group == row.key.group)
            .and_then(|folder| folder.presets.iter().find(|entry| entry.name == *name));
        let mut shown = PresetRow {
            kind: "preset".into(),
            group: row.key.group.as_str().into(),
            name: name.as_str().into(),
            ..PresetRow::default()
        };
        match entry.map(|entry| &entry.preset) {
            Some(Ok(preset)) => {
                shown.favourite = preset.is_favourite();
                let groups = preset.groups();
                shown.summary = summary(&groups).into();
                shown.detail = groups
                    .iter()
                    .map(|group| group.label())
                    .collect::<Vec<_>>()
                    .join(", ")
                    .into();
                let missing = store
                    .as_ref()
                    .is_some_and(|store| !store.lut_available(preset));
                if missing && let Some(lut) = preset.lut() {
                    shown.warning =
                        format!("LUT “{}” not found: the rest applies", lut.name).into();
                    shown.status = "LUT missing".into();
                }
            }
            Some(Err(error)) => {
                shown.error = format!("Cannot be read: {error}").into();
                shown.detail = shown.error.clone();
                shown.status = "Unreadable".into();
            }
            None => {}
        }
        rows.push(shown);
    }
    let menu: Vec<PresetMenuGroup> = presets
        .folders
        .iter()
        .filter_map(|folder| {
            let items: Vec<PresetMenuItem> = folder
                .presets
                .iter()
                .filter(|entry| entry.preset.is_ok())
                .map(|entry| PresetMenuItem {
                    name: entry.name.as_str().into(),
                    params: RowKey::preset(&folder.group, &entry.name)
                        .params()
                        .to_string()
                        .into(),
                })
                .collect();
            (!items.is_empty()).then(|| PresetMenuGroup {
                name: group_label(&folder.group).into(),
                presets: shared(items),
            })
        })
        .collect();
    let panel = &mut presets.panel;
    panel.shown = visible.into_iter().map(|row| row.key).collect();
    if panel
        .highlighted
        .as_ref()
        .is_some_and(|key| !panel.shown.contains(key))
    {
        panel.highlighted = None;
    }
    let highlighted = index_of(&panel.shown, panel.highlighted.as_ref());
    let empty = if store.is_none() {
        "No presets folder"
    } else if presets.folders.is_empty() {
        "No presets yet: ＋ saves this photo's settings as one"
    } else {
        "No preset matches the filter"
    };
    state.set_available(store.is_some());
    state.set_heading(i32::try_from(heading_index()).unwrap_or(1));
    state.set_filter(presets.panel.filter.as_str().into());
    state.set_empty_text(empty.into());
    state.set_highlighted(highlighted);
    drop(presets);
    set_rows(state.get_rows(), rows, |model| state.set_rows(model));
    state.set_menu(shared(menu));
    sync_state(app, editor);
}

fn index_of(shown: &[RowKey], key: Option<&RowKey>) -> i32 {
    key.and_then(|key| shown.iter().position(|row| row == key))
        .and_then(|index| i32::try_from(index).ok())
        .unwrap_or(-1)
}

/// The Amount row and the collapsed heading's note, after every edit.
pub fn sync_state(app: &AppWindow, editor: &Editor) {
    let state = app.global::<PresetState>();
    let photo = editor.photo();
    let Ok(edits) = editor.edits.try_borrow() else {
        return;
    };
    let Ok(presets) = editor.presets.try_borrow() else {
        return;
    };
    let latest = presets
        .applied
        .as_ref()
        .filter(|(applied_to, _)| photo.as_ref() == Some(applied_to))
        .map(|(_, application)| application)
        .filter(|application| application.is_latest(edits.document()));
    let previewing = if edits.previewing_preset() {
        index_of(&presets.panel.shown, presets.panel.previewing.as_ref())
    } else {
        -1
    };
    state.set_previewing(previewing);
    match latest {
        Some(application) => {
            let amount = presets.panel.amount_drag.unwrap_or(application.amount());
            let summary = if application.amount() >= FULL_AMOUNT {
                application.name().to_owned()
            } else {
                format!("{} {:.0} %", application.name(), application.amount())
            };
            state.set_summary(summary.into());
            state.set_amount(amount_row(amount));
            state.set_amount_note(amount_note(&application.switched_parts()).into());
            state.set_amount_shown(true);
        }
        None => {
            state.set_summary(SharedString::new());
            state.set_amount_note(SharedString::new());
            state.set_amount_shown(false);
        }
    }
}

/// The line under the Amount (#256): what the preset switches at any
/// Amount above 0 rather than fading; empty when everything fades.
fn amount_note(switched: &[&str]) -> String {
    if switched.is_empty() {
        String::new()
    } else {
        format!(
            "Applied fully at any amount above 0: {}",
            switched.join(", ")
        )
    }
}

fn amount_row(amount: f32) -> ControlRow {
    let amount = amount.round().clamp(0.0, FULL_AMOUNT);
    ControlRow {
        id: AMOUNT_ID.into(),
        label: "Preset Amount".into(),
        short_label: "Amount".into(),
        section: SharedString::new(),
        heading: -1,
        heading_id: crate::edits::PRESETS_HEADING.into(),
        minimum: 0.0,
        maximum: FULL_AMOUNT,
        step: 1.0,
        default_value: FULL_AMOUNT,
        value: amount,
        display: format!("{amount:.0} %").into(),
        is_default: amount == FULL_AMOUNT,
        enabled: true,
        disclosure: -1,
        hosts_disclosure: -1,
        group_opens: -1,
        ..ControlRow::default()
    }
}

/// The section's state for `ui.inspect`'s `presets.panel`.
pub fn inspect(app: &AppWindow, editor: &Editor) -> Value {
    let state = app.global::<PresetState>();
    let presets = editor.presets.borrow();
    let panel = &presets.panel;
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
                value["summary"] = json!(row.summary.as_str());
                if row.favourite {
                    value["favourite"] = json!(true);
                }
                if !row.status.is_empty() {
                    value["status"] = json!(row.status.as_str());
                }
                value["detail"] = json!(row.detail.as_str());
                if !row.warning.is_empty() {
                    value["warning"] = json!(row.warning.as_str());
                }
                if !row.error.is_empty() {
                    value["error"] = json!(row.error.as_str());
                }
            }
            value
        })
        .collect();
    let dialog = panel.dialog.as_ref().map(|dialog| {
        json!({
            "kind": state.get_dialog().as_str(),
            "title": state.get_dialog_title().as_str(),
            "name": state.get_dialog_name().as_str(),
            "group": state.get_dialog_group().as_str(),
            "parts": dialog
                .parts
                .iter()
                .filter(|(_, ticked)| *ticked)
                .map(|(group, _)| group.id())
                .collect::<Vec<_>>(),
            "error": state.get_dialog_error().as_str(),
        })
    });
    json!({
        "expanded": section_expanded(app),
        "filter": panel.filter,
        "rows": rows,
        "highlighted": panel.highlighted.as_ref().map(RowKey::to_json),
        "previewing": editor
            .edits
            .borrow()
            .previewing_preset()
            .then(|| panel.previewing.as_ref().map(RowKey::to_json))
            .flatten(),
        "amount": state
            .get_amount_shown()
            .then(|| state.get_amount().value),
        "amount_note": state
            .get_amount_shown()
            .then(|| state.get_amount_note().to_string()),
        "summary": state.get_summary().as_str(),
        "collapsed_groups": state
            .get_collapsed_groups()
            .iter()
            .map(|group| group.to_string())
            .collect::<Vec<_>>(),
        "menu": state
            .get_menu()
            .iter()
            .map(|group| json!({
                "group": group.name.as_str(),
                "presets": group.presets.iter().map(|item| item.name.to_string()).collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>(),
        "dialog": dialog,
    })
}

/// Registers the section's commands.
pub(super) fn register(ui: &Ui, registry: &Registry) {
    let name = || ParamSpec::required("name", ParamKind::Text, "The preset's name.");
    let find_group = || {
        ParamSpec::optional(
            "group",
            ParamKind::Text,
            "The group (folder) it is in; needed only when several groups have a preset \
             of that name.",
        )
    };
    registry.register(
        CommandSpec::new(
            "develop.preset.focus",
            "Go to Presets",
            "Shows the Presets section (expanding it, and the side panel, if needed), \
             scrolls it into view and gives its filter the keys (L). Esc in the filter \
             gives them back, collapsing the section again if this expanded it.",
        ),
        ui.when(focusable),
        ui.run(|ui, _| {
            ui.focus();
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.preset.filter",
            "Filter Presets",
            "Shows only presets whose name contains `text` (ignoring case), opening their \
             groups; \"\" shows every preset.",
        )
        .param(ParamSpec::required(
            "text",
            ParamKind::Text,
            "What the names contain.",
        )),
        || true,
        ui.run(|ui, params| {
            ui.set_filter(params.text("text").unwrap_or_default());
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.preset.highlight",
            "Highlight Preset",
            "Moves the Presets section's highlight `delta` rows (Up and Down in its \
             filter), or to a preset by name, and previews a highlighted preset on the \
             open photo without recording it.",
        )
        .param(ParamSpec::optional(
            "delta",
            ParamKind::Number {
                min: -1000.0,
                max: 1000.0,
            },
            "Rows to move: -1 up, 1 down.",
        ))
        .param(ParamSpec::optional("name", ParamKind::Text, "A preset."))
        .param(find_group()),
        ui.when(editing),
        ui.run(|ui, params| {
            match params.text("name") {
                Some(name) => {
                    let (_, entry) = match ui.find(name, params.text("group")) {
                        Ok(found) => found,
                        Err(error) => return ui.fail(error),
                    };
                    ui.highlight(Some(RowKey::preset(&entry.group, &entry.name)));
                }
                None => ui.step(params.number("delta").unwrap_or(1.0) as i32),
            }
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.preset.preview",
            "Preview Preset",
            "Shows a preset on the open photo without recording anything (as resting the \
             pointer on it does); without `name`, ends the preview.",
        )
        .param(ParamSpec::optional("name", ParamKind::Text, "The preset."))
        .param(find_group()),
        ui.when(editing),
        ui.run(|ui, params| match params.text("name") {
            Some(name) => {
                let (_, entry) = match ui.find(name, params.text("group")) {
                    Ok(found) => found,
                    Err(error) => return ui.fail(error),
                };
                ui.preview(&RowKey::preset(&entry.group, &entry.name))
            }
            None => {
                ui.end_preview();
                Ok(())
            }
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.preset.new",
            "Save Current Settings as Preset…",
            "Opens the Save Preset dialog for the open photo's settings (in the grid, \
             the current photo's): a name, a group and the setting groups to save \
             (Shift-Cmd-N).",
        )
        .menu("Photo"),
        ui.when(|app| has_photos(app) && app.global::<PresetState>().get_dialog().is_empty()),
        ui.run(|ui, _| ui.open_dialog(DialogKind::Save)),
    );
    registry.register(
        CommandSpec::new(
            "develop.preset.update",
            "Update Preset",
            "Saves the open photo's settings (in the grid, the current photo's) into a \
             preset, for the same setting groups it has.",
        )
        .param(name())
        .param(find_group()),
        ui.when(has_photos),
        ui.run(|ui, params| {
            ui.update(
                params.text("name").unwrap_or_default(),
                params.text("group"),
            )
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.preset.duplicate",
            "Duplicate Preset",
            "Copies a preset into its group under a name not yet in it (\"Name 2\").",
        )
        .param(name())
        .param(find_group()),
        || true,
        ui.run(|ui, params| {
            ui.duplicate(
                params.text("name").unwrap_or_default(),
                params.text("group"),
            )
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.preset.reveal",
            "Show Presets Folder",
            "Shows the presets folder in the Finder.",
        ),
        || true,
        ui.run(|ui, _| ui.reveal()),
    );
}

/// L reaches the section in Develop, but not while a tool has the panel.
fn focusable(app: &AppWindow) -> bool {
    editing(app)
        && !app.global::<CropState>().get_active()
        && !app.global::<MaskState>().get_active()
}

impl Ui {
    pub(super) fn live(&self) -> Option<Live> {
        Some(Live {
            app: self.app.upgrade()?,
            library: self.library.upgrade()?,
            editor: self.editor.upgrade()?,
        })
    }
}

impl Live {
    fn panel<T>(&self, f: impl FnOnce(&mut PanelState) -> T) -> T {
        f(&mut self.editor.presets.borrow_mut().panel)
    }

    fn publish(&self) {
        publish_rows(&self.app, &self.editor);
    }

    pub(super) fn run(&self, id: &str, params: &Value) -> Result<(), String> {
        self.editor
            .commands
            .execute(id, params)
            .map_err(|error| error.to_string())
    }

    fn focus(&self) {
        if !self.app.global::<LayoutState>().get_side_panel() {
            let _ = self.run("view.side_panel", &json!({"shown": true}));
        }
        // A hidden Presets section (#382) shows again; its filter takes
        // the keys once it is made.
        let hidden = self
            .app
            .global::<crate::PanelLayoutState>()
            .get_sections()
            .iter()
            .any(|section| section.id == crate::edits::PRESETS_HEADING && !section.shown);
        if hidden {
            let _ = self.run(
                "develop.panel.show",
                &json!({"section": crate::edits::PRESETS_HEADING, "shown": true}),
            );
        }
        let collapsed = !section_expanded(&self.app);
        if collapsed {
            let _ = self.run(
                "develop.section",
                &json!({"section": crate::edits::PRESETS_HEADING, "expanded": true}),
            );
        }
        let request = self.panel(|panel| {
            panel.opened_by_key |= collapsed;
            panel.focus_request = panel.focus_request.wrapping_add(1);
            panel.focus_request
        });
        if hidden {
            let weak = self.app.as_weak();
            slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                if let Some(app) = weak.upgrade() {
                    app.global::<PresetState>().set_focus_request(request);
                }
            });
        } else {
            self.app.global::<PresetState>().set_focus_request(request);
        }
    }

    fn set_filter(&self, text: &str) {
        let changed = self.panel(|panel| {
            let changed = panel.filter != text;
            panel.filter = text.to_owned();
            changed
        });
        if !changed {
            return;
        }
        self.publish();
        // Typing highlights the first match, so Enter applies it.
        let first = (!text.trim().is_empty())
            .then(|| self.panel(|panel| panel.shown.iter().find(|key| key.name.is_some()).cloned()))
            .flatten();
        self.panel(|panel| panel.highlighted = first);
        self.publish();
    }

    /// Moves the highlight `delta` rows, previewing a preset.
    fn step(&self, delta: i32) {
        let next = self.panel(|panel| {
            if panel.shown.is_empty() {
                return None;
            }
            let last = panel.shown.len() as i32 - 1;
            let current = index_of(&panel.shown, panel.highlighted.as_ref());
            let index = if current < 0 {
                if delta < 0 { last } else { 0 }
            } else {
                (current + delta).clamp(0, last)
            };
            panel.shown.get(index as usize).cloned()
        });
        self.highlight(next);
    }

    fn highlight(&self, key: Option<RowKey>) {
        self.panel(|panel| panel.highlighted.clone_from(&key));
        self.publish();
        match key {
            Some(key) if key.name.is_some() && editing(&self.app) => {
                let _ = self.preview(&key);
            }
            _ => self.end_preview(),
        }
    }

    fn entry_of(&self, key: &RowKey) -> Option<develop_settings::presets::PresetEntry> {
        let name = key.name.as_deref()?;
        self.editor
            .presets
            .borrow()
            .folders
            .iter()
            .find(|folder| folder.group == key.group)?
            .presets
            .iter()
            .find(|entry| entry.name == name)
            .cloned()
    }

    /// Shows `key`'s preset on the photo, recording nothing.
    fn preview(&self, key: &RowKey) -> Result<(), String> {
        let Some(entry) = self.entry_of(key) else {
            return self.fail(format!(
                "no preset “{}”",
                key.name.as_deref().unwrap_or_default()
            ));
        };
        let Ok(preset) = entry.preset else {
            return Ok(());
        };
        let available = self.store().is_ok_and(|store| store.lut_available(&preset));
        let preset = if available {
            preset
        } else {
            preset.without_lut()
        };
        let change = self.editor.edits.borrow_mut().preview_preset(&preset);
        self.panel(|panel| {
            panel.previewing = Some(key.clone());
            panel.hover_preview = false;
        });
        self.editor.apply(Ok(change));
        Ok(())
    }

    fn end_preview(&self) {
        self.panel(|panel| {
            panel.previewing = None;
            panel.hover_preview = false;
        });
        let change = self.editor.edits.borrow_mut().end_preset_preview();
        self.editor.apply(Ok(change));
    }

    /// Gives the keys back to the photo.
    fn return_focus(&self) {
        self.app.invoke_focus_current();
    }

    /// Enter in the filter.
    fn accept(&self) {
        let key = self.panel(|panel| {
            panel.opened_by_key = false;
            panel.highlighted.clone()
        });
        match key {
            Some(key) if key.name.is_some() => {
                let _ = self.run("develop.preset.apply", &key.params());
                self.return_focus();
            }
            Some(key) => self.toggle_group(&key.group, None),
            None => {
                self.end_preview();
                self.return_focus();
            }
        }
    }

    /// Esc in the filter: no preview, no filter, the keys back to the
    /// photo, and the section collapsed again if L expanded it.
    fn escape(&self) {
        let (collapse, had_filter) = self.panel(|panel| {
            panel.highlighted = None;
            let had_filter = !panel.filter.is_empty();
            panel.filter.clear();
            (std::mem::take(&mut panel.opened_by_key), had_filter)
        });
        self.end_preview();
        if had_filter {
            self.app
                .global::<PresetState>()
                .set_filter(SharedString::new());
        }
        self.publish();
        if collapse {
            let _ = self.run(
                "develop.section",
                &json!({"section": crate::edits::PRESETS_HEADING, "expanded": false}),
            );
        }
        self.return_focus();
    }

    fn toggle_group(&self, group: &str, expanded: Option<bool>) {
        let mut params = json!({"group": group});
        if let Some(expanded) = expanded {
            params["expanded"] = json!(expanded);
        }
        let _ = self.run("develop.preset.group", &params);
        self.publish();
    }

    /// Left (false) or Right (true): closes or opens the highlighted row's
    /// group; on a preset, Left closes its group and highlights it.
    fn expand(&self, expanded: bool) {
        let Some(key) = self.panel(|panel| panel.highlighted.clone()) else {
            return;
        };
        if key.name.is_some() && !expanded {
            self.end_preview();
            self.panel(|panel| panel.highlighted = Some(RowKey::group(key.heading())));
        }
        if key.name.is_none() || !expanded {
            self.toggle_group(key.heading(), Some(expanded));
        }
    }

    fn row_key(&self, index: i32) -> Option<RowKey> {
        let index = usize::try_from(index).ok()?;
        self.editor.presets.borrow().panel.shown.get(index).cloned()
    }

    fn activate(&self, index: i32) {
        let Some(key) = self.row_key(index) else {
            return;
        };
        if key.name.is_some() {
            let _ = self.run("develop.preset.apply", &key.params());
        } else {
            self.toggle_group(&key.group, None);
        }
    }

    /// The pointer rested on row `index` (previewing it), or left the
    /// list (-1), which ends a preview the pointer showed, not the keys'.
    fn hovered(&self, index: i32) {
        match self.row_key(index) {
            Some(key) if key.name.is_some() && editing(&self.app) => {
                if self.preview(&key).is_ok() {
                    self.panel(|panel| panel.hover_preview = panel.previewing.is_some());
                }
            }
            Some(_) => {}
            None => {
                if self.panel(|panel| panel.hover_preview) {
                    self.end_preview();
                }
            }
        }
    }

    fn amount_changed(&self, amount: f32) {
        let photo = self.editor.photo();
        let presets = self.editor.presets.borrow();
        let Some((_, application)) = presets
            .applied
            .as_ref()
            .filter(|(applied_to, _)| Some(applied_to) == photo.as_ref())
        else {
            return;
        };
        let change = self
            .editor
            .edits
            .borrow_mut()
            .preview_preset_amount(application, amount);
        drop(presets);
        self.panel(|panel| panel.amount_drag = Some(amount));
        self.editor.apply(Ok(change));
    }

    fn amount_released(&self) {
        let Some(amount) = self.panel(|panel| panel.amount_drag.take()) else {
            return;
        };
        let _ = self.run("develop.preset.amount", &json!({"amount": amount.round()}));
    }

    fn row_action(&self, index: i32, action: &str) {
        let Some(key) = self.row_key(index).filter(|key| key.name.is_some()) else {
            return;
        };
        let _ = match action {
            "move" => self.open_dialog(DialogKind::Move(key)),
            "update" => self.open_dialog(DialogKind::Update(key)),
            "delete" => self.open_dialog(DialogKind::Delete(key)),
            "duplicate" => self.run("develop.preset.duplicate", &key.params()),
            "export" => self.run("develop.preset.export", &key.params()),
            "favourite" => {
                let favourite = self
                    .entry_of(&key)
                    .and_then(|entry| entry.preset.ok())
                    .is_some_and(|preset| preset.is_favourite());
                let mut params = key.params();
                params["favourite"] = json!(!favourite);
                self.run("develop.preset.favourite", &params)
            }
            _ => Ok(()),
        };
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
        if self.run("develop.preset.rename", &params).is_ok() {
            self.panel(|panel| {
                if panel.highlighted == Some(key.clone()) {
                    panel.highlighted = Some(RowKey {
                        name: Some(to.to_owned()),
                        ..key.clone()
                    });
                }
            });
            self.publish();
        }
    }

    fn open_dialog(&self, kind: DialogKind) -> Result<(), String> {
        let store = match self.store() {
            Ok(store) => store,
            Err(error) => return self.fail(error),
        };
        self.end_preview();
        let state = self.app.global::<PresetState>();
        let groups: Vec<String> = self
            .editor
            .presets
            .borrow()
            .folders
            .iter()
            .map(|folder| folder.group.clone())
            .filter(|group| !group.is_empty())
            .collect();
        let mut items: Vec<DropdownItem> = groups
            .iter()
            .map(|group| DropdownItem {
                label: group.as_str().into(),
                id: group.as_str().into(),
                removable: false,
            })
            .collect();
        if !groups.iter().any(|group| group == presets::DEFAULT_GROUP) {
            items.insert(
                0,
                DropdownItem {
                    label: presets::DEFAULT_GROUP.into(),
                    id: presets::DEFAULT_GROUP.into(),
                    removable: false,
                },
            );
        }
        items.push(DropdownItem {
            label: "New Group…".into(),
            id: "new".into(),
            removable: false,
        });
        let (title, note, confirm, name, group) = match &kind {
            DialogKind::Save => {
                let name = store.unique_name(presets::DEFAULT_GROUP, "Untitled Preset");
                (
                    "Save Current Settings as Preset".to_owned(),
                    String::new(),
                    "Save",
                    name,
                    presets::DEFAULT_GROUP.to_owned(),
                )
            }
            DialogKind::Move(key) => (
                format!("Move “{}”", key.name.as_deref().unwrap_or_default()),
                "To the group:".to_owned(),
                "Move",
                String::new(),
                key.group.clone(),
            ),
            DialogKind::Update(key) => {
                let parts = self
                    .entry_of(key)
                    .and_then(|entry| entry.preset.ok())
                    .map(|preset| {
                        preset
                            .groups()
                            .iter()
                            .map(|group| group.label())
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                (
                    format!("Update “{}”", key.name.as_deref().unwrap_or_default()),
                    format!(
                        "Saves {} settings into it again: {parts}.",
                        if self.in_library() {
                            "the current photo's"
                        } else {
                            "this photo's"
                        }
                    ),
                    "Update",
                    String::new(),
                    key.group.clone(),
                )
            }
            DialogKind::Delete(key) => (
                format!("Delete “{}”", key.name.as_deref().unwrap_or_default()),
                "Its file is deleted from the presets folder. This cannot be undone.".to_owned(),
                "Delete",
                String::new(),
                key.group.clone(),
            ),
        };
        let parts: Vec<(PresetGroup, bool)> = PresetGroup::all()
            .into_iter()
            .map(|group| (group, group.saved_by_default()))
            .collect();
        state.set_dialog_title(title.into());
        state.set_dialog_note(note.into());
        state.set_confirm_label(confirm.into());
        state.set_dialog_name(name.into());
        state.set_dialog_group(group.into());
        state.set_new_group(false);
        state.set_group_items(shared(items));
        state.set_dialog_error(SharedString::new());
        let kind_name = match kind {
            DialogKind::Save => "save",
            DialogKind::Move(_) => "move",
            DialogKind::Update(_) => "update",
            DialogKind::Delete(_) => "delete",
        };
        self.panel(|panel| {
            panel.dialog = Some(Dialog {
                kind,
                parts,
                replace: false,
            });
        });
        self.publish_parts();
        state.set_dialog(kind_name.into());
        Ok(())
    }

    fn publish_parts(&self) {
        let parts: Vec<SettingsGroup> = self.panel(|panel| {
            panel
                .dialog
                .as_ref()
                .map(|dialog| {
                    dialog
                        .parts
                        .iter()
                        .map(|(group, ticked)| SettingsGroup {
                            id: group.id().into(),
                            label: group.label().into(),
                            checked: *ticked,
                        })
                        .collect()
                })
                .unwrap_or_default()
        });
        let state = self.app.global::<PresetState>();
        set_rows(state.get_parts(), parts, |model| state.set_parts(model));
    }

    fn toggle_part(&self, index: i32, all: Option<bool>) {
        self.panel(|panel| {
            if let Some(dialog) = &mut panel.dialog {
                for (place, (_, ticked)) in dialog.parts.iter_mut().enumerate() {
                    match all {
                        Some(all) => *ticked = all,
                        None if usize::try_from(index).ok() == Some(place) => *ticked = !*ticked,
                        None => {}
                    }
                }
            }
        });
        self.publish_parts();
    }

    fn close_dialog(&self) {
        self.panel(|panel| panel.dialog = None);
        self.app
            .global::<PresetState>()
            .set_dialog(SharedString::new());
        self.return_focus();
    }

    fn confirm_dialog(&self) {
        let Some(dialog) = self.panel(|panel| panel.dialog.clone()) else {
            return;
        };
        let state = self.app.global::<PresetState>();
        let name = state.get_dialog_name().trim().to_owned();
        let group = state.get_dialog_group().trim().to_owned();
        let result = match &dialog.kind {
            DialogKind::Save => {
                let groups: Vec<&str> = dialog
                    .parts
                    .iter()
                    .filter(|(_, ticked)| *ticked)
                    .map(|(group, _)| group.id())
                    .collect();
                if name.is_empty() {
                    Err("Name the preset.".to_owned())
                } else if groups.is_empty() {
                    Err("Choose at least one setting group.".to_owned())
                } else if !dialog.replace
                    && self
                        .store()
                        .is_ok_and(|store| store.find(&name, Some(&group)).is_ok())
                {
                    self.panel(|panel| {
                        if let Some(dialog) = &mut panel.dialog {
                            dialog.replace = true;
                        }
                    });
                    state.set_confirm_label("Replace".into());
                    Err(format!(
                        "“{}” already has a preset “{name}”. Replace it?",
                        super::panel::group_label(&group)
                    ))
                } else {
                    self.run(
                        "develop.preset.save",
                        &json!({
                            "name": name,
                            "group": group,
                            "groups": groups.join(","),
                            "replace": dialog.replace,
                        }),
                    )
                }
            }
            DialogKind::Move(key) => {
                let mut params = key.params();
                params["to_group"] = json!(group);
                self.run("develop.preset.rename", &params)
            }
            DialogKind::Update(key) => self.run("develop.preset.update", &key.params()),
            DialogKind::Delete(key) => self.run("develop.preset.delete", &key.params()),
        };
        match result {
            Ok(()) => self.close_dialog(),
            Err(error) => state.set_dialog_error(error.into()),
        }
    }

    fn update(&self, name: &str, group: Option<&str>) -> Result<(), String> {
        self.writable()?;
        let (store, entry) = match self.find(name, group) {
            Ok(found) => found,
            Err(error) => return self.fail(error),
        };
        let groups = match &entry.preset {
            Ok(preset) => preset.groups(),
            Err(error) => return self.fail(format!("“{name}” cannot be read: {error}")),
        };
        let source = match self.source() {
            Ok(source) => source,
            Err(error) => return self.fail(error),
        };
        let preset = presets::Preset::capture(&entry.name, &source, &groups);
        if let Err(error) = self.editor.luts.borrow().keep_for_preset(&preset, &store) {
            return self.fail(error);
        }
        if let Err(error) = store.save(&entry.group, &preset, true) {
            return self.fail(error);
        }
        self.refresh();
        self.report(format!("Updated preset “{}”", entry.name));
        Ok(())
    }

    fn duplicate(&self, name: &str, group: Option<&str>) -> Result<(), String> {
        self.writable()?;
        let (store, entry) = match self.find(name, group) {
            Ok(found) => found,
            Err(error) => return self.fail(error),
        };
        let result = store.duplicate(&entry);
        self.refresh();
        match result {
            Ok((copy, _)) => {
                self.report(format!("Duplicated preset “{name}” as “{}”", copy.name()));
                Ok(())
            }
            Err(error) => self.fail(error),
        }
    }

    fn reveal(&self) -> Result<(), String> {
        let store = match self.store() {
            Ok(store) => store,
            Err(error) => return self.fail(error),
        };
        let dir = store.presets_dir().to_path_buf();
        if let Err(error) = std::fs::create_dir_all(&dir) {
            return self.fail(format!("{}: {error}", dir.display()));
        }
        // The checks never open the Finder.
        if crate::test_support::enabled() {
            self.report(format!("Presets folder: {}", dir.display()));
            return Ok(());
        }
        let opener = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        match std::process::Command::new(opener).arg(&dir).spawn() {
            Ok(_) => Ok(()),
            Err(error) => self.fail(format!("cannot show {}: {error}", dir.display())),
        }
    }
}

use develop_settings::presets;

/// Routes `PresetState`'s callbacks to the section's commands and state.
pub fn install_panel(
    app: &AppWindow,
    library: &Rc<std::cell::RefCell<crate::library::LibraryController>>,
    editor: &Rc<Editor>,
) {
    let ui = Ui {
        app: app.as_weak(),
        library: Rc::downgrade(library),
        editor: Rc::downgrade(editor),
    };
    let state = app.global::<PresetState>();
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
    state.on_amount_released(with(Live::amount_released));
    state.on_dialog_cancel(with(Live::close_dialog));
    state.on_dialog_confirm(with(Live::confirm_dialog));
    state.on_refresh(with(Live::publish));
    state.on_amount_reset(with(|live| {
        let _ = live.run("develop.preset.amount", &json!({"amount": FULL_AMOUNT}));
    }));
    state.on_blurred(with(|live| {
        let keys = live.panel(|panel| panel.previewing.is_some() && !panel.hover_preview);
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
    state.on_dialog_toggle(with_int(|live, index| live.toggle_part(index, None)));
    let handle = ui.clone();
    state.on_expand(move |expanded| {
        if let Some(live) = handle.live() {
            live.expand(expanded);
        }
    });
    let handle = ui.clone();
    state.on_dialog_set_all(move |all| {
        if let Some(live) = handle.live() {
            live.toggle_part(-1, Some(all));
        }
    });
    let handle = ui.clone();
    state.on_filter_edited(move |text| {
        if let Some(live) = handle.live() {
            let _ = live.run("develop.preset.filter", &json!({"text": text.as_str()}));
        }
    });
    let handle = ui.clone();
    state.on_amount_changed(move |amount| {
        if let Some(live) = handle.live() {
            live.amount_changed(amount);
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
    super::import::install(app, &ui);
    publish_rows(app, editor);
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use develop_settings::presets::{PresetEntry, PresetFolder};

    use super::*;

    fn folder(group: &str, names: &[&str]) -> PresetFolder {
        PresetFolder {
            group: group.to_owned(),
            presets: names
                .iter()
                .map(|name| PresetEntry {
                    name: (*name).to_owned(),
                    group: group.to_owned(),
                    path: PathBuf::from(format!("{name}.json")),
                    preset: Err("unread".to_owned()),
                    warnings: Vec::new(),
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
    fn rows_are_groups_then_their_presets_unless_collapsed() {
        let folders = [
            folder("", &["Loose"]),
            folder("Film", &["Classic Neg", "Velvia"]),
            folder("My Looks", &["Punch"]),
        ];
        assert_eq!(
            names(&visible_rows(&folders, "", &[])),
            [
                " (1)",
                "  Loose",
                "Film (2)",
                "  Classic Neg",
                "  Velvia",
                "My Looks (1)",
                "  Punch"
            ]
        );
        let collapsed = ["Film".to_owned()];
        let rows = visible_rows(&folders, "", &collapsed);
        assert_eq!(
            names(&rows),
            [" (1)", "  Loose", "Film (2)", "My Looks (1)", "  Punch"]
        );
        assert!(!rows[2].expanded);
    }

    #[test]
    fn favourites_come_first_by_name_and_stay_in_their_groups() {
        use develop_settings::presets::Preset;
        let mut folders = [
            folder("Film", &["Velvia", "Classic Neg"]),
            folder("My Looks", &["Punch", "Neon"]),
        ];
        for (folder, index) in [(0, 0), (1, 1)] {
            let entry = &mut folders[folder].presets[index];
            let mut preset =
                Preset::capture(&entry.name, &develop_settings::Adjustments::default(), &[]);
            preset.set_favourite(true);
            entry.preset = Ok(preset);
        }
        let rows = visible_rows(&folders, "", &[]);
        assert_eq!(
            names(&rows)[..3],
            [
                format!("{FAVOURITES} (2)"),
                "  Neon".into(),
                "  Velvia".into()
            ]
        );
        assert_eq!(rows[1].key, RowKey::favourite("My Looks", "Neon"));
        assert_eq!(rows[1].key.heading(), FAVOURITES);
        assert_eq!(rows.len(), 3 + 6, "each also in its own group");
        assert!(rows[4..].iter().all(|row| !row.key.favourite));
        let collapsed = [FAVOURITES.to_owned()];
        assert_eq!(visible_rows(&folders, "", &collapsed).len(), 1 + 6);
        assert_eq!(
            names(&visible_rows(&folders, "vel", &collapsed)),
            [
                format!("{FAVOURITES} (1)"),
                "  Velvia".into(),
                "Film (1)".into(),
                "  Velvia".into()
            ]
        );
        // None: no Favourites group.
        folders[0].presets[0].preset = Err("unread".to_owned());
        folders[1].presets[1].preset = Err("unread".to_owned());
        assert_eq!(names(&visible_rows(&folders, "", &[]))[0], "Film (2)");
    }

    #[test]
    fn a_filter_shows_matching_presets_with_their_groups_open() {
        let folders = [
            folder("Film", &["Classic Neg", "Velvia"]),
            folder("My Looks", &["Punch", "Neon"]),
        ];
        let collapsed = ["Film".to_owned()];
        assert_eq!(
            names(&visible_rows(&folders, " ne", &collapsed)),
            ["Film (1)", "  Classic Neg", "My Looks (1)", "  Neon"]
        );
        assert!(visible_rows(&folders, "zzz", &[]).is_empty());
    }

    #[test]
    fn the_summary_names_two_groups_then_counts() {
        use develop_settings::Section;
        let groups = [
            PresetGroup::Section(Section::WhiteBalance),
            PresetGroup::Tone,
            PresetGroup::Section(Section::Color),
            PresetGroup::Section(Section::Lut),
            PresetGroup::Section(Section::Effects),
        ];
        assert_eq!(summary(&groups), "WB, Tone +3");
        assert_eq!(summary(&groups[..2]), "WB, Tone");
        assert_eq!(summary(&groups[2..3]), "Colour");
        assert_eq!(summary(&[]), "");
    }
}
