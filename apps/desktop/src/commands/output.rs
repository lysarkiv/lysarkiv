//! Output commands: copying, pasting, syncing and resetting develop
//! settings, updating their process, and exporting. Their dialogs keep
//! their own buttons; the commands invoke the same callbacks.

use std::path::Path;

use render_core::export::KeywordExport;
use slint::ComponentHandle;

use super::{CommandSpec, ParamKind, ParamSpec, Params, Registry};
use crate::{AppWindow, CompareState, ExportState, LibraryState, SettingsSync};

pub(super) fn when(
    app: &AppWindow,
    predicate: impl Fn(&AppWindow) -> bool + 'static,
) -> impl Fn() -> bool + 'static {
    let ui = app.as_weak();
    move || ui.upgrade().is_some_and(|app| predicate(&app))
}

pub(super) fn on_app(
    app: &AppWindow,
    action: impl Fn(&AppWindow) + 'static,
) -> impl Fn(&Registry, &super::Params) -> Result<(), String> + 'static {
    let ui = app.as_weak();
    move |_, _| {
        if let Some(app) = ui.upgrade() {
            action(&app);
        }
        Ok(())
    }
}

pub(super) fn on_app_with(
    app: &AppWindow,
    action: impl Fn(&AppWindow, &Params) -> Result<(), String> + 'static,
) -> impl Fn(&Registry, &Params) -> Result<(), String> + 'static {
    let ui = app.as_weak();
    move |_, params| ui.upgrade().map_or(Ok(()), |app| action(&app, params))
}

/// The grid with a folder, or Develop with live controls; not while
/// comparing (#106) nor in the Loupe (#190), where nothing edits a photo.
fn has_photos(app: &AppWindow) -> bool {
    if app.global::<LibraryState>().get_active() {
        app.global::<LibraryState>().get_has_source()
    } else {
        app.get_controls_enabled() && !comparing(app) && !crate::loupe::active(app)
    }
}

fn comparing(app: &AppWindow) -> bool {
    app.global::<CompareState>().get_active()
}

/// The settings commands, registered with the copy/paste/sync dialog.
pub fn register_settings(registry: &Registry, app: &AppWindow) {
    registry.register(
        CommandSpec::new(
            "settings.copy",
            "Copy Settings…",
            "Asks which groups of the photo's develop settings to copy (the open photo, \
             or the current grid photo).",
        )
        .menu("Settings"),
        when(app, has_photos),
        on_app(app, |app| app.global::<SettingsSync>().invoke_copy()),
    );
    registry.register(
        CommandSpec::new(
            "settings.paste",
            "Paste Settings",
            "Pastes the copied settings to the photo open in Develop, or to the grid \
             selection as one Library step.",
        )
        .menu("Settings"),
        when(app, |app| {
            app.global::<SettingsSync>().get_can_paste() && has_photos(app)
        }),
        on_app(app, |app| app.global::<SettingsSync>().invoke_paste()),
    );
    registry.register(
        CommandSpec::new(
            "settings.sync",
            "Sync Settings to Selection…",
            "Asks which groups of the current photo's settings to sync to the rest of the \
             selection.",
        )
        .menu("Settings"),
        when(app, |app| {
            app.global::<LibraryState>().get_has_source() && !comparing(app)
        }),
        on_app(app, |app| app.global::<SettingsSync>().invoke_sync()),
    );
    registry.register(
        CommandSpec::new(
            "develop.reset_all",
            "Reset All Settings",
            "Resets every develop setting (white balance, light, colour and crop & \
             rotate) to a never-edited photo's, as one undo step: the photo open in \
             Develop, or the grid selection as one Library step.",
        )
        .menu("Settings"),
        when(app, has_photos),
        on_app(app, |app| app.global::<SettingsSync>().invoke_reset_all()),
    );
    registry.register(
        CommandSpec::new(
            "develop.reset_geometry",
            "Reset Geometry",
            "Returns the crop, aspect, straighten angle, ruler line, perspective \
             guides, Transform (Vertical, Horizontal) and Lens (Distortion, profile \
             corrections on) to as shot, keeping the quarter turns, flip and every \
             other setting (#169). One undo step: the photo open in Develop, or the \
             grid selection as one Library step. In the crop tool it is part of the \
             session, which stays open: Done commits it, Cancel takes it back.",
        )
        .menu("Settings"),
        when(app, has_photos),
        on_app(app, |app| {
            app.global::<SettingsSync>().invoke_reset_geometry()
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.update_process",
            "Update to Current Process",
            "Moves the photo open in Develop, or every photo of the grid selection \
             (one Library step), to the current process version, keeping every \
             setting. One undo step per photo; disabled when they are all on the \
             current process already.",
        )
        .menu("Settings"),
        when(app, |app| {
            has_photos(app)
                && if app.global::<LibraryState>().get_active() {
                    app.global::<LibraryState>().get_selection_outdated() > 0
                } else {
                    app.get_process_version() < app.get_latest_process()
                }
        }),
        on_app(app, |app| {
            app.global::<SettingsSync>().invoke_update_process()
        }),
    );
}

/// The export commands, registered with the export controller.
pub fn register_export(registry: &Registry, app: &AppWindow) {
    registry.register(
        CommandSpec::new(
            "export.open",
            "Export…",
            "Opens the export dialog for the grid selection or the photo in Develop.",
        )
        .menu("File"),
        when(app, |app| {
            let library = app.global::<LibraryState>();
            let export = app.global::<ExportState>();
            (!library.get_active() || library.get_has_source())
                && !comparing(app)
                && !export.get_running()
                && !export.get_dialog_open()
        }),
        on_app(app, |app| app.global::<ExportState>().invoke_open()),
    );
    registry.register(
        CommandSpec::new(
            "export.choose_folder",
            "Choose Export Folder…",
            "Sets the export dialog's destination: `path`, an existing folder, or one \
             chosen in the folder picker.",
        )
        .param(ParamSpec::optional("path", ParamKind::Text, "Folder path.")),
        when(app, |app| {
            let export = app.global::<ExportState>();
            export.get_dialog_open() && !export.get_running()
        }),
        on_app_with(app, |app, params| {
            let state = app.global::<ExportState>();
            match params.text("path") {
                Some(path) if !Path::new(path).is_dir() => {
                    return Err(format!("{path} is not a folder"));
                }
                Some(path) => state.invoke_use_folder(path.into()),
                None => state.invoke_choose_folder(),
            }
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "export.start",
            "Start Export",
            "Starts the export with the dialog's choices; `size` (`original` or a long \
             edge in pixels), `metadata`, `strip_gps` and `keywords` set the dialog's \
             choices first.",
        )
        .param(ParamSpec::optional(
            "size",
            ParamKind::Text,
            "`original`, or the long edge in pixels.",
        ))
        .param(ParamSpec::optional(
            "metadata",
            ParamKind::Bool,
            "Embed Exif, GPS and the catalog's descriptive metadata.",
        ))
        .param(ParamSpec::optional(
            "strip_gps",
            ParamKind::Bool,
            "Leave the GPS position out.",
        ))
        .param(ParamSpec::optional(
            "keywords",
            ParamKind::Text,
            "`hierarchy` (keywords with their parents and synonyms, and their paths) or \
             `leaves` (only the assigned keywords).",
        )),
        when(app, |app| {
            let export = app.global::<ExportState>();
            export.get_dialog_open() && export.get_problem().is_empty() && !export.get_running()
        }),
        on_app_with(app, |app, params| {
            let state = app.global::<ExportState>();
            let keywords = params
                .text("keywords")
                .map(|text| {
                    KeywordExport::parse(text)
                        .ok_or_else(|| format!("keywords `{text}` is not `hierarchy` or `leaves`"))
                })
                .transpose()?;
            match params.text("size").map(str::trim) {
                None => {}
                Some("original") => state.set_size_mode(0),
                Some(edge) if edge.parse::<u32>().is_ok() => {
                    state.set_size_mode(1);
                    state.set_long_edge(edge.into());
                }
                Some(other) => return Err(format!("size `{other}` is not `original` or pixels")),
            }
            if let Some(metadata) = params.bool("metadata") {
                state.set_metadata(metadata);
            }
            if let Some(strip) = params.bool("strip_gps") {
                state.set_strip_gps(strip);
            }
            if let Some(choice) = keywords {
                state.set_keywords_mode(crate::export::keywords_mode(choice));
            }
            state.invoke_edited();
            let problem = state.get_problem();
            if !problem.is_empty() {
                return Err(problem.to_string());
            }
            state.invoke_start();
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "export.cancel",
            "Cancel Export",
            "Stops the running export after the photo in progress.",
        ),
        when(app, |app| app.global::<ExportState>().get_running()),
        on_app(app, |app| {
            app.global::<ExportState>().invoke_cancel_export()
        }),
    );
}
