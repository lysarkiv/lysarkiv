//! Missing photos and relinking (#227 step 4): Find Missing Folder…
//! (`library.relink.folder`), Locate… (`library.relink.photos`), the
//! relink sheet's buttons, the detected moves' Review… and Dismiss, and
//! Remove from Catalog… (`library.folder.remove`).

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use catalog_sqlite::VolumeId;
use slint::ComponentHandle;

use super::library::{Context, always};
use super::{CommandSpec, ParamKind, ParamSpec, Params, Registry};
use crate::library::{LibraryController, Place, RemoveScope};
use crate::{AppWindow, RelinkState};

fn apply_param() -> ParamSpec {
    ParamSpec::optional(
        "apply",
        ParamKind::Bool,
        "Relink as soon as the plan is ready, without waiting for Relink.",
    )
}

fn to_param() -> ParamSpec {
    ParamSpec::optional(
        "to",
        ParamKind::Text,
        "The folder that now holds the photos; the folder picker without it.",
    )
}

fn index_param(what: &str) -> ParamSpec {
    ParamSpec::optional(
        "index",
        ParamKind::Integer {
            min: 0,
            max: i64::from(i32::MAX),
        },
        what,
    )
}

/// The first existing folder at or above `path`, for the picker to start
/// in.
fn existing_above(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .skip(1)
        .find(|folder| folder.is_dir())
        .map(Path::to_path_buf)
}

/// `to`, or the folder the user picks (`None`: the picker was cancelled).
async fn destination(
    params: &Params,
    name: &str,
    from: Option<&Path>,
) -> Result<Option<PathBuf>, String> {
    match params.text("to") {
        Some(to) => Ok(Some(PathBuf::from(to))),
        None => {
            crate::library::picker::pick_relink_folder(
                name,
                from.and_then(existing_above).as_deref(),
            )
            .await
        }
    }
}

pub(super) fn register(registry: &Registry, context: &Context) {
    registry.register(
        CommandSpec::new(
            "library.relink.folder",
            "Find Missing Folder…",
            "Plans relinking the photos not present under a folder (`folder`, a path; the \
             source's folder without it) to the folder that now holds them (`to`; the folder \
             picker without it), on a background thread, and shows the plan: matched by \
             relative path (or by name elsewhere in it), size, content fingerprint and capture \
             time. Nothing changes until Relink (`library.relink.confirm`, or `apply`). \
             `ui.inspect` `library.relink` has the plan.",
        )
        .menu("Archive")
        .param(ParamSpec::optional(
            "folder",
            ParamKind::Text,
            "The missing folder's path.",
        ))
        .param(to_param())
        .param(apply_param()),
        context.when(|app| app.global::<RelinkState>().get_folder_relinkable()),
        context.run_async(|app, library, _, params| async move {
            let (place, path) = library
                .borrow()
                .missing_folder(params.text("folder").map(Path::new))?;
            let name = crate::library::folder_name(&path);
            let Some(to) = destination(&params, &name, Some(&path)).await? else {
                return Ok(());
            };
            let apply = params.bool("apply").unwrap_or(false);
            let planned = library.borrow_mut().relink_folder(&place, &to, apply);
            finish(&app, &library, planned.map(|()| String::new()))
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.relink.photos",
            "Locate…",
            "Plans relinking the selected photos (or the Info panel's photo) that are missing \
             or on a volume that is away to the folder that now holds them (`to`; the folder \
             picker without it), and shows the plan, as Find Missing Folder… does.",
        )
        .menu("Archive")
        .param(to_param())
        .param(apply_param()),
        context.when(|app| {
            app.global::<RelinkState>().get_locatable()
                || app.global::<RelinkState>().get_locate_note() != ""
        }),
        context.run_async(|app, library, _, params| async move {
            let photos = library.borrow().locatable_photos();
            if photos.is_empty() {
                return finish(
                    &app,
                    &library,
                    Err("no missing or offline photo is selected".to_owned()),
                );
            }
            let (name, from) = {
                let library = library.borrow();
                let first = library.row(&photos[0]);
                (
                    match photos.len() {
                        1 => first
                            .map(|photo| photo.file_name().to_owned())
                            .unwrap_or_default(),
                        count => format!("{count} photos"),
                    },
                    first.map(|photo| photo.path.clone()),
                )
            };
            let Some(to) = destination(&params, &name, from.as_deref()).await? else {
                return Ok(());
            };
            let apply = params.bool("apply").unwrap_or(false);
            let planned = library.borrow_mut().relink_photos(photos, &to, apply);
            finish(&app, &library, planned.map(|()| String::new()))
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.relink.confirm",
            "Relink",
            "The relink sheet's Relink: points the plan's photos at their files' new place in \
             one archive transaction, on a background thread. Photo ids stay, so culling, \
             settings, metadata, collections and keywords follow; rows a scan registered at \
             the new place are merged away. One undo step.",
        ),
        context.when(|app| app.global::<RelinkState>().get_can_confirm()),
        context.run(|app, library, _, _| {
            let confirmed = library.borrow_mut().confirm_relink();
            finish(app, library, confirmed.map(|()| String::new()))
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.relink.cancel",
            "Cancel Relink",
            "Closes the relink sheet, stopping a plan being made. Nothing has changed.",
        ),
        context.when(|app| app.global::<RelinkState>().get_open()),
        context.run(|_, library, _, _| {
            library.borrow_mut().cancel_relink();
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.relink.conflicts",
            "Keep the Older Photos' Work",
            "For photos the plan found already in the archive at the new place with work of their \
             own: `keep: true` relinks the older photos and merges the new rows (and their \
             work) away; `false` (the default) leaves both.",
        )
        .param(ParamSpec::required(
            "keep",
            ParamKind::Bool,
            "Keep the older photos' work.",
        )),
        context.when(|app| app.global::<RelinkState>().get_open()),
        context.run(|app, library, _, params| {
            let keep = params.bool("keep").unwrap_or(false);
            let set = library.borrow_mut().set_keep_older(keep);
            finish(app, library, set.map(|()| String::new()))
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.relink.review",
            "Review Detected Moves…",
            "Opens the relink plan for a detected move (`index` in `ui.inspect` \
             `library.move_candidates`; the banner's, the first, without it): the moved \
             folder's missing photos, to where they were found. Detected moves are never \
             relinked without this.",
        )
        .menu("Archive")
        .param(index_param("The detected move."))
        .param(ParamSpec::optional(
            "destination",
            ParamKind::Integer {
                min: 0,
                max: i64::from(i32::MAX),
            },
            "Where to relink to when copies are in several folders: 0 (the default) is the \
             move's own, 1 and on its `alternatives`, as the sheet's To list orders them.",
        )),
        context.when(|app| app.global::<RelinkState>().get_has_moves()),
        context.run(|app, library, _, params| {
            let index = params.integer("index").unwrap_or(0) as usize;
            let destination = params.integer("destination").unwrap_or(0) as usize;
            let reviewed = library.borrow_mut().review_move(index, destination);
            finish(app, library, reviewed.map(|()| String::new()))
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.relink.dismiss",
            "Dismiss Detected Move",
            "Dismisses a detected move (`index`; the banner's without it): it is not proposed \
             again. Find Missing Folder… still relinks its photos.",
        )
        .param(index_param("The detected move.")),
        context.when(|app| app.global::<RelinkState>().get_has_moves()),
        context.run(|app, library, _, params| {
            let index = params.integer("index").unwrap_or(0) as usize;
            let dismissed = library.borrow_mut().dismiss_move(index);
            finish(app, library, dismissed)
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.folder.remove",
            "Remove from Archive…",
            "Removes photos from the archive, never touching their files: the grid's \
             selection, or a folder in the archive and everything below it (`folder`, a path), a \
             volume's photos and folders (`volume`) or Missing Photos (`missing: true`). \
             Their culling, settings, metadata and collection memberships go with them. Asks \
             first, saying what is lost, unless `confirm` is true. One undo step.",
        )
        .menu("Archive")
        .param(ParamSpec::optional(
            "folder",
            ParamKind::Text,
            "The path of a folder in the archive.",
        ))
        .param(ParamSpec::optional(
            "volume",
            ParamKind::Integer {
                min: 1,
                max: i64::MAX,
            },
            "A volume's id.",
        ))
        .param(ParamSpec::optional(
            "missing",
            ParamKind::Bool,
            "Every missing photo.",
        ))
        .param(ParamSpec::optional(
            "confirm",
            ParamKind::Bool,
            "Remove without asking.",
        )),
        context.when(always),
        context.run(|app, library, _, params| {
            let scope = if params.bool("missing").unwrap_or(false) {
                RemoveScope::Missing
            } else if let Some(volume) = params.integer("volume") {
                RemoveScope::Place(Place::Volume(VolumeId::from_catalog(volume)))
            } else if let Some(folder) = params.text("folder") {
                RemoveScope::Place(library.borrow().place_for(Some(Path::new(folder)), None)?)
            } else {
                let photos = library.borrow().selection_ids();
                if photos.is_empty() {
                    return finish(app, library, Err("no photo is selected".to_owned()));
                }
                RemoveScope::Photos(photos)
            };
            let removed = remove(library, scope, params.bool("confirm").unwrap_or(false));
            finish(app, library, removed)
        }),
    );
}

/// Remove from Catalog… on `scope`: the confirmation, or with `confirm`
/// the removal. What it did, for the status line.
pub(super) fn remove(
    library: &RefCell<LibraryController>,
    scope: RemoveScope,
    confirm: bool,
) -> Result<String, String> {
    let plan = library.borrow().removal_plan(&scope)?;
    if confirm {
        return library.borrow_mut().remove_from_catalog(plan);
    }
    library
        .borrow_mut()
        .open_remove_dialog(plan)
        .map(|()| String::new())
}

fn finish(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    outcome: Result<String, String>,
) -> Result<(), String> {
    super::collections::finish(app, library, outcome)
}
