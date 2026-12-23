//! Folders and volumes (#227 step 2): `library.folder.add` (catalogues a
//! folder; scripts and checks use it, the menus import, #305),
//! `library.folder.sync` (Library ▸ Sync Folder…, #399) and the actions on
//! FOLDERS' rows in the Library sidebar.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use catalog_sqlite::{OfflineMark, VolumeId};
use slint::ComponentHandle;

use super::library::{Context, always};
use super::{CommandSpec, ParamKind, ParamSpec, Registry};
use crate::library::{LibraryController, Place, RemoveScope, Source};
use crate::{AppWindow, Editor, browse};

pub(super) fn register(registry: &Registry, context: &Context) {
    registry.register(
        CommandSpec::new(
            "library.folder.add",
            "Add Folder to Archive",
            "Adds `path` (or a folder chosen in the folder picker) to the archive and \
             synchronises it in the background, leaving the source as it is; with `show`, \
             shows it as `library.open_folder` does. A folder inside one already in the \
             archive is only synchronised; one holding folders in the archive \
             becomes their parent. Not in a menu: File ▸ Import Photos… (#305) brings photos \
             in.",
        )
        .param(ParamSpec::optional(
            "path",
            ParamKind::Text,
            "The folder; the picker without it.",
        ))
        .param(ParamSpec::optional(
            "show",
            ParamKind::Bool,
            "Show it in the grid too.",
        )),
        context.when(always),
        context.run_async(|app, library, editor, params| async move {
            let path = match params.text("path") {
                Some(path) => PathBuf::from(path),
                None => match crate::library::picker::pick_folder().await? {
                    Some(path) => path,
                    None => return Ok(()),
                },
            };
            if params.bool("show").unwrap_or(false) {
                crate::compare::end(&library, &editor);
                browse::open_folder(&app, &library, &path, true);
                return Ok(());
            }
            library.borrow_mut().add_folder(&path)
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.folder.sync",
            "Sync Folder…",
            "Sync Folder… (#399): shows the Import review on a folder (`folder`, a path, or \
             the source's; whether in the archive or not) and its subfolders, in Add; its new photos come in only once \
             Import is clicked. A volume (`volume`, or the source's), or a folder with \
             `check`, is checked in the background instead: its photos already in the archive show as \
             changed, missing or back, and nothing is added. The walk waits while a folder \
             is being opened.",
        )
        .menu("Library")
        .param(ParamSpec::optional(
            "folder",
            ParamKind::Text,
            "The folder's path.",
        ))
        .param(ParamSpec::optional(
            "volume",
            ParamKind::Integer {
                min: 1,
                max: i64::MAX,
            },
            "The volume's id.",
        ))
        .param(ParamSpec::optional(
            "check",
            ParamKind::Bool,
            "Check the folder in the background instead of reviewing its new photos.",
        )),
        context.when(|app| {
            let state = app.global::<crate::LibraryState>();
            state.get_place_source()
        }),
        context.run(|app, library, _, params| {
            let check = params.bool("check").unwrap_or(false);
            // The review goes by path: a folder with nothing catalogued yet
            // has no FOLDERS row.
            let folder = match params.text("folder") {
                Some(folder) => Some(PathBuf::from(folder)),
                None if params.integer("volume").is_none() => match library.borrow().source() {
                    Some(Source::Folder(folder)) => Some(folder.clone()),
                    _ => None,
                },
                None => None,
            };
            if !check && let Some(folder) = folder {
                let outcome = library.borrow_mut().sync_folder(&folder);
                return super::collections::finish(app, library, outcome);
            }
            let place = library.borrow().place_for(
                params.text("folder").map(Path::new),
                params.integer("volume").map(VolumeId::from_catalog),
            )?;
            let outcome = library.borrow_mut().synchronize(place, check);
            super::collections::finish(app, library, outcome)
        }),
    );
}

/// A FOLDERS row's menu item: Connect, Show in Finder, Sync Folder… (or a
/// volume's Check Photos), Include Subfolders, Rename…, Available Offline or Not Offline. `None` when row `index` is not a volume
/// or folder.
pub fn row_action(
    app: &AppWindow,
    library: &Rc<RefCell<LibraryController>>,
    editor: &Editor,
    index: usize,
    action: &str,
) -> Option<Result<String, String>> {
    if library.borrow().row_is_missing(index) {
        return (action == "remove")
            .then(|| super::relink::remove(library, RemoveScope::Missing, false));
    }
    let place = library.borrow().row_place(index)?;
    let volume = LibraryController::place_volume(&place);
    Some(match action {
        "connect" => library
            .borrow_mut()
            .connect_volume(volume)
            .map(|()| String::new()),
        "finder" => library
            .borrow()
            .place_path(&place)
            .ok_or_else(|| "no such folder".to_owned())
            .and_then(|path| show_in_finder(&path, matches!(place, Place::Volume(_)))),
        "sync" => library.borrow_mut().synchronize(place, false),
        "subfolders" => {
            let on = !library.borrow().include_subfolders();
            library.borrow_mut().set_include_subfolders(on);
            let shown = library.borrow().row_source(index);
            if let Some(source) = shown
                && library.borrow().source() != Some(&source)
                && let Err(error) = super::collections::show_source(app, library, editor, source)
            {
                return Some(Err(error));
            }
            Ok(String::new())
        }
        "locate" => {
            let path = library.borrow().place_path(&place);
            let name = path
                .as_deref()
                .map(crate::library::folder_name)
                .unwrap_or_default();
            let start = path
                .as_deref()
                .and_then(|path| path.ancestors().skip(1).find(|folder| folder.is_dir()))
                .map(Path::to_path_buf);
            let controller = Rc::clone(library);
            let weak = app.as_weak();
            crate::library::picker::run(app, async move {
                let result =
                    match crate::library::picker::pick_relink_folder(&name, start.as_deref()).await
                    {
                        Ok(Some(to)) => controller.borrow_mut().relink_folder(&place, &to, false),
                        Ok(None) => return Ok(()),
                        Err(error) => Err(error),
                    };
                // `finish` reports a failure; returning it too would report
                // it a second time.
                if let Some(app) = weak.upgrade() {
                    let _ = super::collections::finish(
                        &app,
                        &controller,
                        result.map(|()| String::new()),
                    );
                    Ok(())
                } else {
                    result
                }
            })
            .map(|()| String::new())
        }
        "remove" => super::relink::remove(library, RemoveScope::Place(place), false),
        "rename-volume" => library
            .borrow_mut()
            .open_rename_volume_dialog(volume)
            .map(|()| String::new()),
        // Available Offline and Not Offline (#227 step 3): choosing the
        // mark it has clears it, so the folder follows its parent again.
        "offline-pin" | "offline-exclude" => {
            let wanted = if action == "offline-pin" {
                OfflineMark::Pin
            } else {
                OfflineMark::Exclude
            };
            let mark =
                (library.borrow().place_offline_mark(&place) != Some(wanted)).then_some(wanted);
            library.borrow_mut().set_place_offline(&place, mark)
        }
        other => Err(format!("unknown sidebar action {other}")),
    })
}

/// Opens a Finder window on a volume, or one showing a folder selected in
/// its parent. `open` returns at once, so a share that does not answer
/// cannot hold up the app.
fn show_in_finder(path: &Path, volume: bool) -> Result<String, String> {
    let mut command = std::process::Command::new("/usr/bin/open");
    if !volume {
        command.arg("-R");
    }
    command
        .arg(path)
        .spawn()
        .map_err(|error| format!("could not open Finder: {error}"))?;
    Ok(String::new())
}

/// The source `library.source` names by `kind` (`volume` or `folder`).
pub fn place_source(
    library: &RefCell<LibraryController>,
    kind: &str,
    id: Option<i64>,
    path: Option<&str>,
) -> Result<Source, String> {
    match (kind, id, path) {
        ("volume", Some(id), _) => Ok(Source::Volume(VolumeId::from_catalog(id))),
        ("volume", None, _) => Err("`id` names the volume".to_owned()),
        ("folder", _, Some(path)) => Ok(Source::Folder(PathBuf::from(path))),
        ("folder", Some(id), None) => library
            .borrow()
            .folder_path(id)
            .map(Source::Folder)
            .ok_or_else(|| format!("no folder {id} in the sidebar")),
        ("folder", None, None) => Err("`path` or `id` names the folder".to_owned()),
        (kind, ..) => Err(format!("unknown source kind {kind}")),
    }
}
