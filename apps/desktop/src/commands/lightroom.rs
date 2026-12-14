//! File ▸ Import Lightroom Catalog… (#185): opening a catalog, pointing a
//! moved root folder at its new place, the conflict policy and the import;
//! Library ▸ Apply Lightroom Collections and Keywords… (#228 step 4), the
//! backfill. The dialog keeps its own buttons; the commands invoke the
//! same callbacks.

use std::path::Path;

use lightroom_import::{DevelopPolicy, Policy};
use slint::{ComponentHandle, Model};

use super::output::{on_app, on_app_with, when};
use super::{CommandSpec, ParamKind, ParamSpec, Registry};
use crate::{AppWindow, CompareState, LibraryState, LightroomState};

fn dialog_idle(app: &AppWindow) -> bool {
    let state = app.global::<LightroomState>();
    state.get_dialog_open() && !state.get_busy()
}

/// The import's dry run is shown, not the backfill's.
fn import_idle(app: &AppWindow) -> bool {
    dialog_idle(app) && !app.global::<LightroomState>().get_backfill()
}

fn can_open(app: &AppWindow) -> bool {
    let state = app.global::<LightroomState>();
    state.get_available()
        && !state.get_dialog_open()
        // One Lightroom import at a time (#364).
        && !state.get_importing()
        && app.global::<LibraryState>().get_active()
        && !app.global::<CompareState>().get_active()
}

pub fn register(registry: &Registry, app: &AppWindow) {
    registry.register(
        CommandSpec::new(
            "lightroom.open",
            "Import Lightroom Catalog…",
            "Reads a Lightroom Classic catalog (`path`, or one chosen in the file picker) \
             without changing it, and shows what importing its flags, ratings, colour \
             labels, keywords (as Lightroom's keyword tree), collections, title, caption, \
             creator and copyright would do. Nothing is written until `lightroom.import`.",
        )
        .menu("File")
        .param(ParamSpec::optional(
            "path",
            ParamKind::Text,
            "The catalog's `.lrcat` file.",
        )),
        when(app, can_open),
        on_app_with(app, |app, params| {
            let state = app.global::<LightroomState>();
            match params.text("path") {
                Some(path) if !Path::new(path).is_file() => {
                    return Err(format!("{path} is not a file"));
                }
                Some(path) => state.invoke_use_catalog(path.into()),
                None => state.invoke_open(),
            }
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "lightroom.remap",
            "Choose Lightroom Folder…",
            "Matches the photos of the dry run's root folder `index` (as numbered in \
             `lightroom.root.<index>.choose`) under `path` instead of the folder Lightroom \
             recorded, or under a folder chosen in the picker; `volume` points it at a \
             volume that is not connected (its id, as in `ui.inspect`'s \
             `lightroom.root_choices`), so its photos import as offline; `reset` goes \
             back to the recorded folder.",
        )
        .param(ParamSpec::required(
            "index",
            ParamKind::Integer {
                min: 0,
                max: i64::from(i32::MAX),
            },
            "The root folder's index.",
        ))
        .param(ParamSpec::optional("path", ParamKind::Text, "Folder path."))
        .param(ParamSpec::optional(
            "reset",
            ParamKind::Bool,
            "Use the recorded folder again.",
        ))
        .param(ParamSpec::optional(
            "volume",
            ParamKind::Integer {
                min: 1,
                max: i64::MAX,
            },
            "A volume that is not connected.",
        )),
        when(app, import_idle),
        on_app_with(app, |app, params| {
            let state = app.global::<LightroomState>();
            let index = i32::try_from(params.integer("index").unwrap_or_default())
                .map_err(|_| "index is out of range".to_owned())?;
            if !state.get_roots().iter().any(|root| root.index == index) {
                return Err(format!("the report has no root folder {index}"));
            }
            if let Some(volume) = params.integer("volume") {
                let choice = format!("volume-{volume}");
                if !state
                    .get_root_choices()
                    .iter()
                    .any(|item| item.id.as_str() == choice)
                {
                    return Err(format!("volume {volume} is connected or unknown"));
                }
                state.invoke_choose_root_volume(index, choice.into());
                return Ok(());
            }
            match (params.bool("reset"), params.text("path")) {
                (Some(true), _) => state.invoke_reset_root(index),
                (_, Some(path)) if !Path::new(path).is_dir() => {
                    return Err(format!("{path} is not a folder"));
                }
                (_, Some(path)) => state.invoke_use_root(index, path.into()),
                (_, None) => state.invoke_choose_root(index),
            }
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "lightroom.policy",
            "Lightroom Conflict Policy",
            "Sets what the import does where a photo already has a value: `fill-empty` \
             (the default) fills only empty fields, `take-lightroom` replaces ours with \
             Lightroom's where Lightroom has one, `keep-ours` leaves photos whose values \
             differ as they are.",
        )
        .param(ParamSpec::required(
            "policy",
            ParamKind::Choice(
                Policy::ALL
                    .iter()
                    .map(|policy| policy.id().to_owned())
                    .collect(),
            ),
            "The policy.",
        )),
        when(app, import_idle),
        on_app_with(app, |app, params| {
            let id = params.text("policy").unwrap_or_default();
            let policy = Policy::ALL
                .iter()
                .position(|policy| policy.id() == id)
                .ok_or_else(|| format!("unknown policy `{id}`"))?;
            let state = app.global::<LightroomState>();
            state.set_policy(policy as i32);
            state.invoke_policy_changed();
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "lightroom.unused",
            "Also Import Unused Keywords",
            "Whether the import also brings the Lightroom keywords that are on no photo \
             (`include`); by default only the keywords applied in Lightroom, and their \
             parents, are imported.",
        )
        .param(ParamSpec::required(
            "include",
            ParamKind::Bool,
            "Import the unused keywords too.",
        )),
        when(app, import_idle),
        on_app_with(app, |app, params| {
            let state = app.global::<LightroomState>();
            state.set_include_unused(params.bool("include").unwrap_or_default());
            state.invoke_unused_changed();
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "lightroom.develop",
            "Import Develop Settings",
            "Whether the import also brings each photo's Lightroom develop settings as its \
             starting point (`import`): crop and straighten, lens corrections on or off, white \
             balance, linear and radial masks, spots and the other sliders, onto this app's \
             own tools; AI masks and AI Denoise never (no AI). `policy` says which photos: \
             `unedited` (the default) only those not edited here, `overwrite` also those \
             edited here, replacing their edits. The first time, the dialog reads every \
             photo's settings in the background for the dry run's DEVELOP SETTINGS.",
        )
        .param(ParamSpec::optional(
            "import",
            ParamKind::Bool,
            "Import develop settings.",
        ))
        .param(ParamSpec::optional(
            "policy",
            ParamKind::Choice(
                DevelopPolicy::ALL
                    .iter()
                    .map(|policy| policy.id().to_owned())
                    .collect(),
            ),
            "Which photos take Lightroom's develop.",
        )),
        when(app, import_idle),
        on_app_with(app, |app, params| {
            let state = app.global::<LightroomState>();
            if let Some(id) = params.text("policy") {
                let policy = DevelopPolicy::ALL
                    .iter()
                    .position(|policy| policy.id() == id)
                    .ok_or_else(|| format!("unknown develop policy `{id}`"))?;
                state.set_develop_policy(policy as i32);
                state.invoke_develop_policy_changed();
            }
            if let Some(import) = params.bool("import") {
                state.set_import_develop(import);
                state.invoke_develop_changed();
            }
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "lightroom.backfill",
            "Apply Lightroom Collections and Keywords…",
            "For photos imported from Lightroom before collections and keywords were: \
             shows the dry run of turning their flat keywords into Lightroom's keyword \
             paths and adding them to Lightroom's collections, from what their links stored \
             (and the catalog, read only, where it is still there). `apply` (once the dry \
             run is shown) applies it as one Library undo step, as `lightroom.import` does.",
        )
        .menu("Library")
        .param(ParamSpec::optional(
            "apply",
            ParamKind::Bool,
            "Apply the dry run shown; false (the default) shows it.",
        )),
        when(app, |app| {
            can_open(app) || (dialog_idle(app) && app.global::<LightroomState>().get_backfill())
        }),
        on_app_with(app, |app, params| {
            let state = app.global::<LightroomState>();
            let showing = state.get_dialog_open() && state.get_backfill();
            match params.bool("apply").unwrap_or_default() {
                false if showing => Ok(()),
                false => {
                    state.invoke_open_backfill();
                    Ok(())
                }
                true if !showing || !state.get_has_report() => {
                    Err("run the dry run first: `lightroom.backfill` without `apply`".to_owned())
                }
                true if !state.get_problem().is_empty() => Err(state.get_problem().to_string()),
                true => {
                    state.invoke_start_import();
                    Ok(())
                }
            }
        }),
    );
    registry.register(
        CommandSpec::new(
            "lightroom.import",
            "Import from Lightroom",
            "Imports the dry run's matched photos under the chosen policy, with Lightroom's \
             keyword tree and collections, as one Library undo step, and links each photo to \
             its Lightroom image. Lightroom's root folders join FOLDERS; photos on a volume \
             that is not connected are imported as offline and get thumbnails from \
             Lightroom's previews in the background. In the backfill's dialog, applies it.",
        ),
        when(app, |app| {
            dialog_idle(app) && app.global::<LightroomState>().get_problem().is_empty()
        }),
        on_app(app, |app| {
            app.global::<LightroomState>().invoke_start_import()
        }),
    );
    registry.register(
        CommandSpec::new(
            "lightroom.cancel",
            "Close Lightroom Import",
            "Closes the dialog, cancelling a read. A running import keeps going in the \
             background, with its progress and Cancel Import in the Library's status bar \
             (`lightroom.stop`, `lightroom.show`). The backfill's write cannot be left.",
        ),
        when(app, |app| {
            let state = app.global::<LightroomState>();
            state.get_dialog_open() && (!state.get_importing() || !state.get_backfill())
        }),
        on_app(app, |app| {
            app.global::<LightroomState>().invoke_close_dialog()
        }),
    );
    registry.register(
        CommandSpec::new(
            "lightroom.stop",
            "Cancel Lightroom Import",
            "Cancels the running import, in its dialog or in the background. It rolls back, \
             so the catalog is not changed.",
        ),
        when(app, |app| {
            let state = app.global::<LightroomState>();
            state.get_importing() && !state.get_backfill() && state.get_cancellable()
        }),
        on_app(app, |app| {
            app.global::<LightroomState>().invoke_cancel_import()
        }),
    );
    registry.register(
        CommandSpec::new(
            "lightroom.show",
            "Show Lightroom Import",
            "Reopens the dialog of an import running in the background, with its progress.",
        )
        .menu("File"),
        when(app, |app| {
            let state = app.global::<LightroomState>();
            state.get_importing() && !state.get_backfill() && !state.get_dialog_open()
        }),
        on_app(app, |app| {
            app.global::<LightroomState>().invoke_show_dialog()
        }),
    );
    registry.register(
        CommandSpec::new(
            "lightroom.dismiss",
            "Dismiss Lightroom Import Problem",
            "Hides the status bar that says why a background import stopped.",
        ),
        when(app, |app| {
            !app.global::<LightroomState>()
                .get_status_problem()
                .is_empty()
        }),
        on_app(app, |app| {
            app.global::<LightroomState>().invoke_dismiss_status()
        }),
    );
    registry.register(
        CommandSpec::new(
            "lightroom.confirm",
            "Answer Cancel Import?",
            "Answers Cancel import?, asked before quitting or switching catalogs while a \
             Lightroom import runs. `cancel` rolls the import back, then quits or switches; \
             `keep` stays and keeps importing.",
        )
        .param(ParamSpec::required(
            "answer",
            ParamKind::choice(&["cancel", "keep"]),
            "Whether to cancel the import.",
        )),
        when(app, |app| {
            !app.global::<LightroomState>().get_confirm().is_empty()
        }),
        on_app_with(app, |app, params| {
            let cancel = params.text("answer") == Some("cancel");
            app.global::<LightroomState>().invoke_answer_confirm(cancel);
            Ok(())
        }),
    );
}
