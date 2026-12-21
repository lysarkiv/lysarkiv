//! Settings › Profiles (#368): the app's camera profile store
//! (`camera_profiles::ProfileStore`, `Profiles` in the per-user data
//! folder), listed by camera, with Import Profile… (a file or a folder)
//! and removal. Removing first says which photos in this catalog and which
//! presets use a profile of that name, and that other catalogs were not
//! checked. The library searches the store before any other folder.
//!
//! The list is kept in the main window's `ProfileSettingsState` and copied
//! into the Settings window whenever it changes.

use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use camera_profiles::{ProfileStore, StoredProfile};
use serde_json::{Value, json};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::commands::{CommandSpec, ParamKind, ParamSpec, Params};
use crate::{AppWindow, Editor, ProfileSettingsRow, ProfileSettingsState, SettingsWindow};

/// The store, its profiles as last listed, and a removal waiting for
/// confirmation.
#[derive(Debug, Default)]
pub struct ProfileSettings {
    store: Option<ProfileStore>,
    profiles: Vec<StoredProfile>,
    /// The profile whose removal waits, and what removing it affects.
    confirm: Option<(StoredProfile, String)>,
    status: String,
}

impl ProfileSettings {
    /// Uses the store in the per-user data folder `root` (or none), and
    /// has the library search it first.
    pub fn set_root(&mut self, root: Option<&Path>) {
        self.store = root.map(ProfileStore::in_dir);
        camera_profiles::set_store(self.store.as_ref().map(|store| store.dir().to_path_buf()));
        self.confirm = None;
        self.status.clear();
        self.refresh();
    }

    pub fn refresh(&mut self) {
        self.profiles = self
            .store
            .as_ref()
            .map(ProfileStore::profiles)
            .unwrap_or_default();
    }

    pub fn store(&self) -> Option<&ProfileStore> {
        self.store.as_ref()
    }

    pub fn profiles(&self) -> &[StoredProfile] {
        &self.profiles
    }

    /// For `ui.inspect`'s `profiles_store`.
    pub fn inspect(&self) -> Value {
        json!({
            "dir": self.store.as_ref().map(|store| store.dir().display().to_string()),
            "adobe_folders": camera_profiles::adobe_folders(),
            "profiles": self.profiles.iter().map(|profile| json!({
                "camera": profile.camera_model,
                "name": profile.name,
                "file": profile.path.file_name().map(|name| name.to_string_lossy().into_owned()),
            })).collect::<Vec<_>>(),
            "confirm": self.confirm.as_ref().map(|(profile, note)| json!({
                "camera": profile.camera_model,
                "name": profile.name,
                "note": note,
            })),
            "status": self.status,
        })
    }
}

/// The rows: each camera, then its profiles.
fn rows(profiles: &[StoredProfile]) -> Vec<ProfileSettingsRow> {
    let mut rows = Vec::new();
    let mut camera: Option<&str> = None;
    for profile in profiles {
        if camera != Some(profile.camera_model.as_str()) {
            camera = Some(profile.camera_model.as_str());
            rows.push(ProfileSettingsRow {
                kind: "camera".into(),
                camera: profile.camera_model.as_str().into(),
                name: profile.camera_model.as_str().into(),
                params: SharedString::new(),
            });
        }
        rows.push(ProfileSettingsRow {
            kind: "profile".into(),
            camera: profile.camera_model.as_str().into(),
            name: profile.name.as_str().into(),
            params: json!({"camera": profile.camera_model, "name": profile.name})
                .to_string()
                .into(),
        });
    }
    rows
}

/// Publishes the list into the main window's state and the Settings
/// window, when it is open.
pub fn publish(app: &AppWindow, editor: &Editor) {
    let Ok(settings) = editor.profiles.try_borrow() else {
        return;
    };
    let rows = rows(&settings.profiles);
    let confirm_index = settings
        .confirm
        .as_ref()
        .and_then(|(profile, _)| {
            rows.iter().position(|row| {
                row.kind == "profile"
                    && row.camera == profile.camera_model.as_str()
                    && row.name == profile.name.as_str()
            })
        })
        .and_then(|index| i32::try_from(index).ok())
        .unwrap_or(-1);
    let (note, params) = settings
        .confirm
        .as_ref()
        .map(|(profile, note)| {
            (
                note.clone(),
                json!({"camera": profile.camera_model, "name": profile.name, "confirm": true})
                    .to_string(),
            )
        })
        .unwrap_or_default();
    let state = app.global::<ProfileSettingsState>();
    state.set_available(settings.store.is_some());
    state.set_rows(ModelRc::new(VecModel::from(rows)));
    state.set_adobe_folders(camera_profiles::adobe_folders());
    state.set_status(settings.status.as_str().into());
    state.set_confirm_index(confirm_index);
    state.set_confirm_note(note.into());
    state.set_confirm_params(params.into());
    drop(settings);
    crate::preferences::with_window(|window| show_settings(app, window));
}

/// Copies the main window's list into the Settings window.
pub(crate) fn show_settings(app: &AppWindow, window: &SettingsWindow) {
    let source = app.global::<ProfileSettingsState>();
    let target = window.global::<ProfileSettingsState>();
    target.set_available(source.get_available());
    target.set_rows(source.get_rows());
    target.set_adobe_folders(source.get_adobe_folders());
    target.set_status(source.get_status());
    target.set_confirm_index(source.get_confirm_index());
    target.set_confirm_note(source.get_confirm_note());
    target.set_confirm_params(source.get_confirm_params());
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

/// Registers the `profiles.*` commands.
pub fn install(app: &AppWindow, editor: &Rc<Editor>) {
    let ui = Ui {
        app: app.as_weak(),
        editor: Rc::downgrade(editor),
    };
    let registry = &editor.commands;
    let handle = ui.clone();
    registry.register(
        CommandSpec::new(
            "profiles.list",
            "List Profiles",
            "Reads the profile store again; ui.inspect lists it under `profiles_store`.",
        ),
        || true,
        move |_, _| {
            if let Some((app, editor)) = handle.live() {
                editor.profiles.borrow_mut().refresh();
                publish(&app, &editor);
            }
            Ok(())
        },
    );
    let handle = ui.clone();
    registry.register(
        CommandSpec::new(
            "profiles.import",
            "Import Profile…",
            "Copies a .dcp camera profile, or every one in a folder, into the app's profile \
             store under the camera it is for, so every catalog can use it. A profile \
             already there is not copied again; Adobe's own are refused.",
        )
        .param(ParamSpec::optional(
            "path",
            ParamKind::Text,
            "A .dcp file or a folder; without it, a picker asks.",
        ))
        .param(ParamSpec::optional(
            "folder",
            ParamKind::Bool,
            "Without `path`, the picker asks for a folder rather than a file.",
        )),
        || true,
        move |_, params: &Params| {
            let Some((app, editor)) = handle.live() else {
                return Ok(());
            };
            match params.text("path") {
                Some(path) => import(&app, &editor, Path::new(path)),
                None => {
                    let folder = params.bool("folder").unwrap_or(false);
                    let picker_app = app.clone_strong();
                    crate::library::picker::run(&picker_app, async move {
                        match crate::library::picker::pick_profiles(folder).await {
                            Ok(Some(path)) => import(&app, &editor, &path),
                            Ok(None) => Ok(()),
                            Err(error) => Err(error),
                        }
                    })
                }
            }
        },
    );
    let handle = ui.clone();
    registry.register(
        CommandSpec::new(
            "profiles.remove",
            "Remove Profile…",
            "Without `confirm`, asks first: says which photos in this catalog and which \
             presets use a profile of that name (other catalogs are not checked). With \
             `confirm`, deletes its file from the store. `cancel` lets go of the question.",
        )
        .param(ParamSpec::optional(
            "camera",
            ParamKind::Text,
            "The camera the profile is for.",
        ))
        .param(ParamSpec::optional(
            "name",
            ParamKind::Text,
            "The profile's name.",
        ))
        .param(ParamSpec::optional(
            "confirm",
            ParamKind::Bool,
            "Remove without asking.",
        ))
        .param(ParamSpec::optional(
            "cancel",
            ParamKind::Bool,
            "Do not remove.",
        )),
        || true,
        move |_, params: &Params| {
            let Some((app, editor)) = handle.live() else {
                return Ok(());
            };
            if params.bool("cancel").unwrap_or(false) {
                editor.profiles.borrow_mut().confirm = None;
                publish(&app, &editor);
                return Ok(());
            }
            let name = params.text("name").ok_or("`name` is required")?;
            let profile = find(&editor, params.text("camera"), name)?;
            if params.bool("confirm").unwrap_or(false) {
                remove(&app, &editor, &profile)
            } else {
                let note = usage_note(&editor, &profile);
                editor.profiles.borrow_mut().confirm = Some((profile, note));
                publish(&app, &editor);
                Ok(())
            }
        },
    );
    let handle = ui;
    registry.register(
        CommandSpec::new(
            "profiles.reveal",
            "Show Profiles Folder",
            "Shows the profile store's folder in the Finder.",
        ),
        || true,
        move |_, _| {
            let Some((app, editor)) = handle.live() else {
                return Ok(());
            };
            let dir = editor
                .profiles
                .borrow()
                .store()
                .map(|store| store.dir().to_path_buf())
                .ok_or("there is no profile store")?;
            std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
            if crate::test_support::enabled() {
                set_status(&app, &editor, format!("Profiles folder: {}", dir.display()));
                return Ok(());
            }
            let opener = if cfg!(target_os = "macos") {
                "open"
            } else {
                "xdg-open"
            };
            std::process::Command::new(opener)
                .arg(&dir)
                .spawn()
                .map(|_| ())
                .map_err(|error| format!("cannot show {}: {error}", dir.display()))
        },
    );
    publish(app, editor);
}

fn set_status(app: &AppWindow, editor: &Editor, status: String) {
    editor.profiles.borrow_mut().status.clone_from(&status);
    app.set_status_label(status.into());
    publish(app, editor);
}

fn find(editor: &Editor, camera: Option<&str>, name: &str) -> Result<StoredProfile, String> {
    let settings = editor.profiles.borrow();
    let matches: Vec<&StoredProfile> = settings
        .profiles
        .iter()
        .filter(|profile| {
            profile.name == name && camera.is_none_or(|camera| profile.camera_model == camera)
        })
        .collect();
    match matches.as_slice() {
        [profile] => Ok((*profile).clone()),
        [] => Err(format!("no imported profile “{name}”")),
        _ => Err(format!(
            "several cameras have a profile “{name}”: pass `camera`"
        )),
    }
}

/// Imports `path` (a file or a folder) and says what happened.
fn import(app: &AppWindow, editor: &Editor, path: &Path) -> Result<(), String> {
    let store = editor
        .profiles
        .borrow()
        .store()
        .cloned()
        .ok_or("there is no profile store")?;
    let outcomes: Vec<(PathBuf, Result<camera_profiles::ImportedProfile, String>)> =
        if path.is_dir() {
            store
                .import_folder(path)
                .into_iter()
                .map(|(path, outcome)| (path, outcome.map_err(|error| error.to_string())))
                .collect()
        } else {
            vec![(
                path.to_path_buf(),
                store.import(path).map_err(|error| error.to_string()),
            )]
        };
    editor.profiles.borrow_mut().refresh();
    camera_profiles::rescan();
    if outcomes.is_empty() {
        let message = format!("No .dcp profile in {}", path.display());
        set_status(app, editor, message.clone());
        return Err(message);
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
    let mut message = format!(
        "Imported {added} {}",
        if added == 1 { "profile" } else { "profiles" }
    );
    if already > 0 {
        message.push_str(&format!("; {already} already there"));
    }
    if !failed.is_empty() {
        message.push_str(&format!("; not imported: {}", failed.join("; ")));
    }
    set_status(app, editor, message.clone());
    if added + already == 0 {
        Err(message)
    } else {
        Ok(())
    }
}

/// What removing `profile` affects: the photos in this catalog and the
/// presets that name a profile of its name, and that other catalogs were
/// not checked.
fn usage_note(editor: &Editor, profile: &StoredProfile) -> String {
    let catalog = editor.luts.borrow().catalog().map(Path::to_path_buf);
    let catalog_name = catalog
        .as_deref()
        .and_then(Path::file_stem)
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let photos = match catalog.as_deref().filter(|catalog| catalog.is_file()) {
        Some(catalog) => match catalog_sqlite::EditCatalog::open(catalog)
            .and_then(|catalog| catalog.photos_using_profile(&profile.name))
        {
            Ok(paths) if paths.is_empty() => {
                format!("No photo in this catalog (“{catalog_name}”) uses it.")
            }
            Ok(paths) => format!(
                "{} in this catalog (“{catalog_name}”) {} a profile of this name: {}.",
                counted(paths.len(), "photo", "photos"),
                if paths.len() == 1 { "uses" } else { "use" },
                list_names(paths.iter().map(|path| {
                    path.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                }))
            ),
            Err(error) => format!("This catalog (“{catalog_name}”) could not be checked: {error}."),
        },
        None => "No catalog is open, so no photos were checked.".to_owned(),
    };
    let presets = editor
        .presets
        .borrow()
        .store()
        .map(|store| store.using_profile(&profile.name))
        .unwrap_or_default();
    let presets = if presets.is_empty() {
        "No preset names it.".to_owned()
    } else {
        format!(
            "{} {} it: {}.",
            counted(presets.len(), "preset", "presets"),
            if presets.len() == 1 { "names" } else { "name" },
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
        "{photos} {presets} Other catalogs were not checked. Photos of the {} that use it \
         show “Profile not installed” until it is imported again.",
        profile.camera_model
    )
}

fn remove(app: &AppWindow, editor: &Editor, profile: &StoredProfile) -> Result<(), String> {
    let store = editor
        .profiles
        .borrow()
        .store()
        .cloned()
        .ok_or("there is no profile store")?;
    store
        .remove(profile)
        .map_err(|error| format!("cannot remove {}: {error}", profile.path.display()))?;
    {
        let mut settings = editor.profiles.borrow_mut();
        settings.confirm = None;
        settings.refresh();
    }
    camera_profiles::rescan();
    set_status(
        app,
        editor,
        format!(
            "Removed profile “{}” for the {}",
            profile.name, profile.camera_model
        ),
    );
    Ok(())
}

fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

fn list_names(names: impl Iterator<Item = String>) -> String {
    let names: Vec<String> = names.collect();
    let shown = names.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
    if names.len() > 5 {
        format!("{shown} and {} more", names.len() - 5)
    } else {
        shown
    }
}
