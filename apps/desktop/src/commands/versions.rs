use std::cell::RefCell;

use catalog_sqlite::{PhotoId, Version, VersionId};
use serde_json::{Value, json};
use slint::{ComponentHandle, ModelRc, VecModel};

use super::library::{Context, comparing, in_grid, surveying};
use super::{CommandSpec, ParamKind, ParamSpec, Params, Registry};
use crate::library::LibraryController;
use crate::{AppWindow, DropdownItem, Editor, VersionsState, browse};

const COMMANDS: &[(&str, &str, &str)] = &[
    (
        "library.versions.new",
        "New Version",
        "Copies the selected or open look and makes the copy current.",
    ),
    (
        "library.versions.open",
        "Open Version…",
        "Opens one look without making it current.",
    ),
    (
        "library.versions.rename",
        "Rename Version…",
        "Changes the name of one look.",
    ),
    (
        "library.versions.current",
        "Make Current",
        "Makes this look the one the grid shows.",
    ),
    (
        "library.versions.delete",
        "Delete Version",
        "Removes one look, never the original file.",
    ),
    (
        "library.versions.compare",
        "Compare Versions…",
        "Compares two looks side by side.",
    ),
];

fn spec((id, label, description): (&'static str, &'static str, &'static str)) -> CommandSpec {
    let mut spec = CommandSpec::new(id, label, description)
        .menu("Photo")
        .param(ParamSpec::optional(
            "id",
            ParamKind::Text,
            "A version ID; defaults to the open or selected look.",
        ));
    if matches!(id, "library.versions.new" | "library.versions.rename") {
        spec = spec.param(ParamSpec::optional(
            "name",
            ParamKind::Text,
            "The new name.",
        ));
    }
    if id == "library.versions.compare" {
        spec = spec.param(ParamSpec::optional(
            "right",
            ParamKind::Text,
            "The right-hand version ID.",
        ));
    }
    spec
}

pub(super) fn register(registry: &Registry, context: &Context) {
    for &command @ (id, _, _) in COMMANDS {
        let (app, library, editor) = (
            context.app.clone(),
            context.library.clone(),
            context.editor.clone(),
        );
        registry.register(
            spec(command),
            move || {
                let (Some(app), Some(editor)) = (app.upgrade(), editor.upgrade()) else {
                    return false;
                };
                // Menu bindings need to follow the selected photo and its versions.
                app.global::<VersionsState>().get_revision();
                app.get_file_label();
                let Ok(library) = library.try_borrow() else {
                    return false;
                };
                let Some(version) = focused(&app, &library, &editor) else {
                    return false;
                };
                match id {
                    "library.versions.delete"
                    | "library.versions.open"
                    | "library.versions.compare" => library
                        .versions(&version.photo)
                        .is_ok_and(|versions| versions.len() > 1),
                    "library.versions.current" => !version.current,
                    _ => true,
                }
            },
            context.run(move |app, library, editor, params| run(app, library, editor, id, params)),
        );
    }

    let confirm = context.run(confirm);
    let weak = context.app.clone();
    let editor = context.editor.clone();
    if let Some(app) = weak.upgrade() {
        let state = app.global::<VersionsState>();
        state.on_cancel({
            let weak = weak.clone();
            move || {
                if let Some(app) = weak.upgrade() {
                    close(&app);
                }
            }
        });
        state.on_confirm(move || {
            if let (Some(app), Some(editor)) = (weak.upgrade(), editor.upgrade())
                && let Err(error) = confirm(&editor.commands, &Params::from_object(json!({})))
            {
                app.global::<VersionsState>().set_error(error.into());
            }
        });
    }
}

fn focused(app: &AppWindow, library: &LibraryController, editor: &Editor) -> Option<Version> {
    if surveying(app) || comparing(app) {
        return None;
    }
    if in_grid(app) {
        let photo = library.selected_photo()?;
        if LibraryController::develop_blocker(photo).is_some() || library.moving_to_trash(&photo.id)
        {
            return None;
        }
        // An open stack's cell (#320 step 3) names its own version.
        return library.selected_version().ok().flatten();
    }
    library
        .version(&editor.edits.borrow().version()?.id)
        .ok()
        .flatten()
}

fn known(library: &LibraryController, id: &str) -> Result<Version, String> {
    library
        .version(&VersionId::from_catalog(id))?
        .ok_or_else(|| format!("version {id} is not in this catalog"))
}

pub(crate) fn control(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    action: &str,
    params: &Value,
) -> Result<Value, String> {
    let command = COMMANDS
        .iter()
        .copied()
        .find(|&(id, _, _)| id == action)
        .ok_or_else(|| format!("unknown version action {action}"))?;
    let args = spec(command).validate(params)?;
    let photo = if let Some(id) = args.text("id") {
        // An explicit version need not be the focused one (e.g. Make Current from the grid).
        let photo = known(&library.borrow(), id)?.photo;
        run(app, library, editor, action, &args)?;
        Some(photo)
    } else {
        editor
            .commands
            .execute(action, params)
            .map_err(|error| error.to_string())?;
        None
    };
    list(
        app,
        &library.borrow(),
        editor,
        photo.as_ref().map(PhotoId::as_str),
    )
}

fn run(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    action: &str,
    params: &Params,
) -> Result<(), String> {
    let version = {
        let library = library.borrow();
        match params.text("id") {
            Some(id) => known(&library, id)?,
            None => focused(app, &library, editor).ok_or("Select a photo first")?,
        }
    };
    editor.finish_crop();
    editor.finish_spots();
    editor.finish_masks();
    match action {
        "library.versions.new" => {
            LibraryController::develop_blocker(&library.borrow().version_photo(&version.id)?)
                .map_or(Ok(()), Err)?;
            let created = library
                .borrow_mut()
                .new_version(&version.id, params.text("name"))?;
            crate::compare::end(library, editor);
            browse::show_version(app, library, editor, &created)?;
        }
        "library.versions.rename" => {
            if let Some(name) = params.text("name") {
                library.borrow_mut().rename_version(&version, name)?;
            } else {
                dialog(app, action, &version, Vec::new());
                return Ok(());
            }
        }
        "library.versions.current" => library.borrow_mut().make_version_current(&version)?,
        "library.versions.delete" => library.borrow_mut().delete_version(&version.id)?,
        "library.versions.open" if params.text("id").is_some() => {
            browse::show_version(app, library, editor, &version)?;
            crate::compare::end(library, editor);
            crate::layout::sync(app);
        }
        "library.versions.compare" if let Some(right) = params.text("right") => {
            let right = known(&library.borrow(), right)?;
            crate::compare::start_versions(app, library, editor, &version, &right)?;
        }
        "library.versions.open" | "library.versions.compare" => {
            let versions = library.borrow().versions(&version.photo)?;
            dialog(app, action, &version, versions);
            return Ok(());
        }
        _ => return Err(format!("unknown version action {action}")),
    }
    browse::sync_open_version(app, library, editor, &version.photo)
}

fn dialog(app: &AppWindow, action: &str, version: &Version, versions: Vec<Version>) {
    let state = app.global::<VersionsState>();
    let items = versions
        .into_iter()
        .filter(|other| other.id != version.id)
        .map(|version| DropdownItem {
            id: version.id.to_string().into(),
            label: version.name.into(),
            ..DropdownItem::default()
        })
        .collect::<Vec<_>>();
    if let Some(first) = items.first() {
        state.set_choice(first.clone());
    }
    state.set_options(ModelRc::new(VecModel::from(items)));
    state.set_target(version.id.to_string().into());
    state.set_name(version.name.as_str().into());
    state.set_error("".into());
    state.set_action(action.into());
}

fn confirm(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    _params: &Params,
) -> Result<(), String> {
    let state = app.global::<VersionsState>();
    let action = state.get_action();
    let arguments = match action.as_str() {
        "library.versions.rename" => {
            json!({"id": state.get_target().as_str(), "name": state.get_name().as_str()})
        }
        "library.versions.open" => json!({"id": state.get_choice().id.as_str()}),
        "library.versions.compare" => {
            json!({"id": state.get_target().as_str(), "right": state.get_choice().id.as_str()})
        }
        _ => return Err("No version dialog is open".to_owned()),
    };
    run(
        app,
        library,
        editor,
        action.as_str(),
        &Params::from_object(arguments),
    )?;
    close(app);
    Ok(())
}

fn close(app: &AppWindow) {
    app.global::<VersionsState>().set_action("".into());
    app.invoke_focus_current();
}

pub(crate) fn list(
    app: &AppWindow,
    library: &LibraryController,
    editor: &Editor,
    photo: Option<&str>,
) -> Result<Value, String> {
    let photo = photo
        .map(PhotoId::from_catalog)
        .or_else(|| {
            if in_grid(app) {
                library.selected_photo().map(|photo| photo.id.clone())
            } else {
                editor.edits.borrow().photo_id().cloned()
            }
        })
        .ok_or("Select a photo first")?;
    let versions = library.versions(&photo)?;
    if versions.is_empty() {
        return Err(format!("photo {photo} is not in this catalog"));
    }
    let open = editor.edits.borrow();
    let candidate = editor.candidate_version();
    Ok(json!({
        "photo": photo.as_str(),
        "open": open.version().map(|version| version.id.as_str()),
        "candidate": candidate.as_ref().map(|version| version.id.as_str()),
        "versions": versions.into_iter().map(|version| json!({
            "id": version.id.as_str(), "name": version.name, "current": version.current
        })).collect::<Vec<_>>(),
    }))
}
