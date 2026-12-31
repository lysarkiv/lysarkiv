//! Output commands: copying, pasting, syncing and resetting develop
//! settings, updating their process, and exporting. Their dialogs keep
//! their own buttons; the commands invoke the same callbacks.

use std::path::Path;

use render_core::OutputSpace;
use render_core::export::{KeywordExport, MetadataMode};
use slint::{ComponentHandle, Model};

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
        .menu("Photo"),
        when(app, has_photos),
        on_app(app, |app| app.global::<SettingsSync>().invoke_copy()),
    );
    registry.register(
        CommandSpec::new(
            "settings.paste",
            "Paste Settings",
            "Pastes the copied settings to the photo open in Develop, or to the grid \
             selection as one archive step.",
        )
        .menu("Photo"),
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
        .menu("Photo"),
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
             Develop, or the grid selection as one archive step.",
        )
        .menu("Photo"),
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
             grid selection as one archive step. In the crop tool it is part of the \
             session, which stays open: Done commits it, Cancel takes it back.",
        )
        .menu("Photo"),
        when(app, has_photos),
        on_app(app, |app| {
            app.global::<SettingsSync>().invoke_reset_geometry()
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.update_process",
            "Update to Current Process",
            "Previews the current process on one photo, or shows how many selected \
             photos would update. Confirm to keep every setting and update as one \
             undo step.",
        )
        .menu("Photo"),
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
            "export.with_profile",
            "Export with Profile",
            "Exports the grid selection or the photo in Develop at once with an export \
             profile (File > Export with), chosen by `index` or `name`. A profile whose \
             folder is missing or cannot be written to opens the export dialog instead, \
             with the problem shown.",
        )
        .menu("File > Export with")
        .param(ParamSpec::optional(
            "index",
            ParamKind::Integer {
                min: 0,
                max: i64::MAX,
            },
            "The profile's position in File > Export with, from 0.",
        ))
        .param(ParamSpec::optional(
            "name",
            ParamKind::Text,
            "The profile's name.",
        )),
        when(app, |app| {
            let library = app.global::<LibraryState>();
            let export = app.global::<ExportState>();
            (!library.get_active() || library.get_has_source())
                && !comparing(app)
                && !export.get_running()
                && !export.get_dialog_open()
                && export.get_profile_names().row_count() > 0
        }),
        on_app_with(app, |app, params| {
            let state = app.global::<ExportState>();
            let names = state.get_profile_names();
            let index = match (params.integer("index"), params.text("name")) {
                (Some(index), None) => usize::try_from(index)
                    .ok()
                    .filter(|&index| index < names.row_count())
                    .ok_or_else(|| format!("there is no export profile {index}"))?,
                (None, Some(name)) => profile_index(&names, name)
                    .ok_or_else(|| format!("there is no export profile called “{name}”"))?,
                _ => return Err("give the profile's `index` or its `name`".to_owned()),
            };
            let name = names.row_data(index).unwrap_or_default();
            state.invoke_export_with(name);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "export.profile.choose",
            "Choose Export Profile",
            "Chooses the export dialog's profile by `name`, filling in its choices; \
             without a name, no profile.",
        )
        .param(ParamSpec::optional(
            "name",
            ParamKind::Text,
            "The profile's name.",
        )),
        dialog_open(app),
        on_app_with(app, |app, params| {
            let state = app.global::<ExportState>();
            let index = match params.text("name").filter(|name| !name.is_empty()) {
                None => 0,
                Some(name) => {
                    profile_index(&state.get_profile_names(), name)
                        .ok_or_else(|| format!("there is no export profile called “{name}”"))?
                        + 1
                }
            };
            state.invoke_choose_profile(i32::try_from(index).unwrap_or(i32::MAX));
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "export.profile.save",
            "Save as Export Profile",
            "Saves the export dialog's choices as a new profile called `name` and \
             chooses it; `size`, `template`, `metadata_mode`, `keywords` and the \
             `sharpen` choices set the dialog's choices first.",
        )
        .param(ParamSpec::required(
            "name",
            ParamKind::Text,
            "The new profile's name.",
        ))
        .params(choice_params()),
        dialog_open(app),
        on_app_with(app, |app, params| {
            let state = app.global::<ExportState>();
            set_choices(&state, params)?;
            state.invoke_edited();
            let name = params.text("name").unwrap_or_default();
            failed(state.invoke_save_profile(name.into()))
        }),
    );
    registry.register(
        CommandSpec::new(
            "export.profile.update",
            "Update Export Profile",
            "Stores the export dialog's choices in its chosen profile; `size`, \
             `template`, `metadata_mode`, `keywords` and the `sharpen` choices \
             set them first.",
        )
        .params(choice_params()),
        dialog_open(app),
        on_app_with(app, |app, params| {
            let state = app.global::<ExportState>();
            set_choices(&state, params)?;
            state.invoke_edited();
            failed(state.invoke_update_profile())
        }),
    );
    registry.register(
        CommandSpec::new(
            "export.profile.rename",
            "Rename Export Profile",
            "Renames the export dialog's chosen profile to `name`.",
        )
        .param(ParamSpec::required(
            "name",
            ParamKind::Text,
            "The new name.",
        )),
        dialog_open(app),
        on_app_with(app, |app, params| {
            let name = params.text("name").unwrap_or_default();
            failed(
                app.global::<ExportState>()
                    .invoke_rename_profile(name.into()),
            )
        }),
    );
    registry.register(
        CommandSpec::new(
            "export.profile.delete",
            "Delete Export Profile",
            "Deletes the export dialog's chosen profile; its choices stay in the dialog.",
        ),
        dialog_open(app),
        on_app_with(app, |app, _| {
            failed(app.global::<ExportState>().invoke_delete_profile())
        }),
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
             edge in pixels), `template`, `metadata_mode`, `keywords`, `colour_space` \
             and the `sharpen` choices set the dialog's choices first.",
        )
        .params(choice_params()),
        when(app, |app| {
            let export = app.global::<ExportState>();
            export.get_dialog_open() && export.get_problem().is_empty() && !export.get_running()
        }),
        on_app_with(app, |app, params| {
            let state = app.global::<ExportState>();
            set_choices(&state, params)?;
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

/// The export dialog's choices that `export.start` and the profile
/// commands set first.
fn choice_params() -> [ParamSpec; 12] {
    [
        ParamSpec::optional(
            "size",
            ParamKind::Text,
            "`original`, or the long edge in pixels.",
        ),
        ParamSpec::optional(
            "template",
            ParamKind::Text,
            "The file name without `.jpg`: tokens such as `{original}`, `{date}` and \
             `{YYYY}`, and `/` for subfolders.",
        ),
        ParamSpec::optional(
            "metadata_mode",
            ParamKind::choice(&[
                "all",
                "all-except-location",
                "copyright-and-contact-only",
                "none",
            ]),
            "Which photo metadata the export includes.",
        ),
        ParamSpec::optional(
            "metadata",
            ParamKind::Bool,
            "Legacy option: embed photo metadata.",
        ),
        ParamSpec::optional(
            "strip_gps",
            ParamKind::Bool,
            "Legacy option: leave location out.",
        ),
        ParamSpec::optional(
            "keywords",
            ParamKind::Text,
            "`hierarchy` (keywords with their parents and synonyms, and their paths) or \
             `leaves` (only the assigned keywords).",
        ),
        ParamSpec::optional(
            "colour_space",
            ParamKind::choice(&["srgb", "display-p3"]),
            "The files' colour space: `srgb`, or `display-p3` to keep the colours outside \
             sRGB that Display P3 holds. Each file embeds the matching ICC profile.",
        ),
        ParamSpec::optional(
            "sharpen",
            ParamKind::choice(&["off", "screen"]),
            "Output sharpening after the resize: `off`, or `screen` for viewing on a screen.",
        ),
        ParamSpec::optional(
            "sharpen_level",
            ParamKind::choice(&["low", "standard", "high", "custom"]),
            "How much: `low`, `standard`, `high`, or `custom`, which starts from the level \
             chosen before it.",
        ),
        ParamSpec::optional(
            "sharpen_amount",
            ParamKind::Integer { min: 0, max: 150 },
            "Custom sharpening's amount, in percent; chooses Custom and Screen.",
        ),
        ParamSpec::optional(
            "sharpen_radius",
            ParamKind::Number { min: 0.3, max: 2.0 },
            "Custom sharpening's radius, in output pixels (to 0.1); chooses Custom and \
             Screen.",
        ),
        ParamSpec::optional(
            "sharpen_threshold",
            ParamKind::Integer { min: 0, max: 20 },
            "Custom sharpening's threshold, in levels; chooses Custom and Screen.",
        ),
    ]
}

/// Sets the export dialog's choices named in `params`, all or, when one
/// cannot be used, none.
fn set_choices(state: &ExportState<'_>, params: &Params) -> Result<(), String> {
    let metadata_mode = params
        .text("metadata_mode")
        .map(|value| {
            MetadataMode::parse(value).ok_or_else(|| format!("unknown metadata mode `{value}`"))
        })
        .transpose()?;
    let keywords = params
        .text("keywords")
        .map(|text| {
            KeywordExport::parse(text)
                .ok_or_else(|| format!("keywords `{text}` is not `hierarchy` or `leaves`"))
        })
        .transpose()?;
    let size = match params.text("size").map(str::trim) {
        None => None,
        Some("original") => Some(None),
        Some(edge) if edge.parse::<u32>().is_ok() => Some(Some(edge)),
        Some(other) => return Err(format!("size `{other}` is not `original` or pixels")),
    };
    let colour_space = params
        .text("colour_space")
        .map(|text| {
            OutputSpace::parse(text)
                .ok_or_else(|| format!("colour_space `{text}` is not `srgb` or `display-p3`"))
        })
        .transpose()?;
    let sharpening = SharpenChoice::read(params)?;
    match size {
        None => {}
        Some(None) => state.set_size_mode(0),
        Some(Some(edge)) => {
            state.set_size_mode(1);
            state.set_long_edge(edge.into());
        }
    }
    if let Some(template) = params.text("template") {
        state.set_template(template.into());
    }
    if let Some(mode) = metadata_mode {
        state.set_metadata_index(crate::export::metadata_index(mode));
    } else {
        let current = crate::export::metadata_choice(state.get_metadata_index());
        let (include, strip) = (params.bool("metadata"), params.bool("strip_gps"));
        let mode = match (include, strip) {
            (Some(false), _) => MetadataMode::None,
            (Some(true), strip) => MetadataMode::from_legacy(
                true,
                strip.unwrap_or(current == MetadataMode::AllExceptLocation),
            ),
            (None, Some(strip))
                if matches!(current, MetadataMode::All | MetadataMode::AllExceptLocation) =>
            {
                MetadataMode::from_legacy(true, strip)
            }
            _ => current,
        };
        state.set_metadata_index(crate::export::metadata_index(mode));
    }
    if let Some(choice) = keywords {
        state.set_keywords_mode(crate::export::keywords_mode(choice));
    }
    if let Some(space) = colour_space {
        state.set_colour_space_index(crate::export::colour_space_index(space));
    }
    sharpening.apply(state);
    Ok(())
}

/// The Sharpening row's params, checked before the dialog changes.
struct SharpenChoice {
    /// `sharpen`: off (false) or screen (true).
    screen: Option<bool>,
    /// `sharpen_level` as the dialog's index.
    level: Option<i32>,
    amount: Option<i64>,
    radius: Option<f64>,
    threshold: Option<i64>,
}

impl SharpenChoice {
    fn read(params: &Params) -> Result<Self, String> {
        let mut choice = Self {
            screen: params.text("sharpen").map(|target| target != "off"),
            level: None,
            amount: params.integer("sharpen_amount"),
            radius: params.number("sharpen_radius"),
            threshold: params.integer("sharpen_threshold"),
        };
        if choice.custom() && choice.screen == Some(false) {
            return Err("the Custom sharpening values need `sharpen` `screen`".to_owned());
        }
        if let Some(level) = params.text("sharpen_level") {
            let index = ["low", "standard", "high", "custom"]
                .iter()
                .position(|name| *name == level)
                .ok_or_else(|| format!("sharpen_level `{level}` is not a level"))?;
            choice.level = i32::try_from(index).ok();
        }
        Ok(choice)
    }

    fn custom(&self) -> bool {
        self.amount.is_some() || self.radius.is_some() || self.threshold.is_some()
    }

    /// Sets the dialog's Sharpening row: a Custom value chooses Custom,
    /// from the level chosen before it (or `sharpen_level`), and Screen.
    fn apply(&self, state: &ExportState<'_>) {
        let custom = self.custom();
        match self.screen {
            Some(screen) => state.set_sharpen_mode(i32::from(screen)),
            None if custom => state.set_sharpen_mode(1),
            None => {}
        }
        if let Some(level) = self.level {
            state.invoke_choose_sharpen_level(level);
        }
        if custom {
            state.invoke_choose_sharpen_level(3);
            let whole = |value: i64| f32::from(u8::try_from(value).unwrap_or(0));
            if let Some(amount) = self.amount {
                state.set_sharpen_amount(whole(amount));
            }
            if let Some(radius) = self.radius {
                state.set_sharpen_radius(((radius * 10.0).round() / 10.0) as f32);
            }
            if let Some(threshold) = self.threshold {
                state.set_sharpen_threshold(whole(threshold));
            }
        }
    }
}

fn dialog_open(app: &AppWindow) -> impl Fn() -> bool + 'static {
    when(app, |app| {
        let export = app.global::<ExportState>();
        export.get_dialog_open() && !export.get_running()
    })
}

/// A profile callback's result: its failure, or "".
fn failed(failure: slint::SharedString) -> Result<(), String> {
    if failure.is_empty() {
        Ok(())
    } else {
        Err(failure.to_string())
    }
}

/// The profile called `name` in File > Export with (exactly, else
/// ignoring case).
fn profile_index(names: &slint::ModelRc<slint::SharedString>, name: &str) -> Option<usize> {
    names.iter().position(|other| other == name).or_else(|| {
        let name = name.to_lowercase();
        names.iter().position(|other| other.to_lowercase() == name)
    })
}
