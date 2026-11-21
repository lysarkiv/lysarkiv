//! File ▸ Import Lightroom Catalog… (#185): opening a catalog, pointing a
//! moved root folder at its new place, the conflict policy and the import.
//! The dialog keeps its own buttons; the commands invoke the same
//! callbacks.

use std::path::Path;

use lightroom_import::Policy;
use slint::{ComponentHandle, Model};

use super::output::{on_app, on_app_with, when};
use super::{CommandSpec, ParamKind, ParamSpec, Registry};
use crate::{AppWindow, CompareState, LibraryState, LightroomState};

fn dialog_idle(app: &AppWindow) -> bool {
    let state = app.global::<LightroomState>();
    state.get_dialog_open() && !state.get_busy()
}

pub fn register(registry: &Registry, app: &AppWindow) {
    registry.register(
        CommandSpec::new(
            "lightroom.open",
            "Import Lightroom Catalog…",
            "Reads a Lightroom Classic catalog (`path`, or one chosen in the file picker) \
             without changing it, and shows what importing its flags, ratings, colour \
             labels, keywords, title, caption, creator and copyright would do. Nothing is \
             written until `lightroom.import`.",
        )
        .menu("File")
        .param(ParamSpec::optional(
            "path",
            ParamKind::Text,
            "The catalog's `.lrcat` file.",
        )),
        when(app, |app| {
            let state = app.global::<LightroomState>();
            state.get_available()
                && !state.get_dialog_open()
                && app.global::<LibraryState>().get_active()
                && !app.global::<CompareState>().get_active()
        }),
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
             recorded, or under a folder chosen in the picker; `reset` goes back to the \
             recorded folder.",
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
        )),
        when(app, dialog_idle),
        on_app_with(app, |app, params| {
            let state = app.global::<LightroomState>();
            let index = i32::try_from(params.integer("index").unwrap_or_default())
                .map_err(|_| "index is out of range".to_owned())?;
            if !state.get_roots().iter().any(|root| root.index == index) {
                return Err(format!("the report has no root folder {index}"));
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
        when(app, dialog_idle),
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
            "lightroom.import",
            "Import from Lightroom",
            "Imports the dry run's matched photos under the chosen policy, as one Library \
             undo step, and links each photo to its Lightroom image.",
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
            "Closes the import dialog without importing.",
        ),
        when(app, |app| {
            let state = app.global::<LightroomState>();
            state.get_dialog_open() && !state.get_importing()
        }),
        on_app(app, |app| {
            app.global::<LightroomState>().invoke_close_dialog()
        }),
    );
}
