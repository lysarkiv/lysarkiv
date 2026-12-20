//! Develop commands: settings, white balance, black & white, LUTs, photo history, the crop tool,
//! zoom and Before/After. Registered with the edit callbacks, so the
//! develop-only headless checks have them too.

use std::rc::{Rc, Weak};

use develop_pyramid::{AspectPreset, CustomAspect};
use develop_settings::{
    BlackWhiteFilter, CONTROLS, ControlId, LutInput, SectionSwitch, WhiteBalanceMode,
};
use image_domain::{Geometry, VignetteStyle};
use serde_json::Value;
use slint::ComponentHandle;

use super::{CommandSpec, ParamKind, ParamSpec, Params, Registry};
use crate::edits::Change;
use crate::{
    AppWindow, CompareState, CropState, CullState, DevelopInput, Editor, GuidesState, LensState,
    LibraryState, LoupeState, MaskState, RulerState, SpotState, WhiteBalanceState,
};

/// A predicate over the window, false once it is gone.
pub(super) fn when(
    app: &AppWindow,
    predicate: impl Fn(&AppWindow) -> bool + 'static,
) -> impl Fn() -> bool + 'static {
    let ui = app.as_weak();
    move || ui.upgrade().is_some_and(|app| predicate(&app))
}

/// The stage shows photos: Develop, the Loupe, or two compared in the
/// Library.
fn in_stage(app: &AppWindow) -> bool {
    !app.global::<LibraryState>().get_active()
}

/// Develop is showing (not the grid, a comparison, #106, nor the Loupe,
/// which has no develop controls, #190).
pub(super) fn in_develop(app: &AppWindow) -> bool {
    in_stage(app)
        && !app.global::<CompareState>().get_active()
        && !app.global::<LoupeState>().get_active()
}

/// Develop is showing a photo whose controls are live.
pub(super) fn editing(app: &AppWindow) -> bool {
    in_develop(app) && app.get_controls_enabled()
}

fn cropping(app: &AppWindow) -> bool {
    app.global::<CropState>().get_active()
}

/// Runs `action` on the editor while it exists.
pub(super) fn on_editor(
    editor: &Rc<Editor>,
    action: impl Fn(&Editor, &Params) -> Result<(), String> + 'static,
) -> impl Fn(&Registry, &Params) -> Result<(), String> + 'static {
    let weak: Weak<Editor> = Rc::downgrade(editor);
    move |_, params| match weak.upgrade() {
        Some(editor) => action(&editor, params),
        None => Ok(()),
    }
}

/// Runs `action` on the window while it exists.
pub(super) fn on_app(
    app: &AppWindow,
    action: impl Fn(&AppWindow, &Params) + 'static,
) -> impl Fn(&Registry, &Params) -> Result<(), String> + 'static {
    let ui = app.as_weak();
    move |_, params| {
        if let Some(app) = ui.upgrade() {
            action(&app, params);
        }
        Ok(())
    }
}

/// `as_shot` for "As Shot": white balance mode ids.
pub fn white_balance_id(mode: WhiteBalanceMode) -> String {
    mode.label().to_lowercase().replace(' ', "_")
}

fn control_ids() -> ParamKind {
    ParamKind::Choice(
        CONTROLS
            .iter()
            .map(|spec| spec.id.as_str().to_owned())
            .collect(),
    )
}

pub fn register(registry: &Registry, app: &AppWindow, editor: &Rc<Editor>) {
    let mut set = CommandSpec::new(
        "develop.set",
        "Set Develop Controls",
        "Sets one or more develop controls of the open photo, by control id, as one \
         undo step: {\"light.exposure\": 0.5}.",
    );
    for spec in CONTROLS {
        set = set.param(ParamSpec::optional(
            spec.id.as_str(),
            ParamKind::Number {
                min: f64::from(spec.minimum),
                max: f64::from(spec.maximum),
            },
            format!("{} ({}{})", spec.label, spec.group, unit(spec.unit)),
        ));
    }
    registry.register(set, when(app, editing), on_editor(editor, set_controls));

    registry.register(
        CommandSpec::new(
            "develop.toggle_section",
            "Toggle Develop Section",
            "Turns a section on or off for this photo without clearing its settings.",
        )
        .param(ParamSpec::required(
            "section",
            ParamKind::Choice(
                SectionSwitch::ALL
                    .map(|switch| switch.id().to_owned())
                    .into(),
            ),
            "Develop section id.",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let switch = params
                .text("section")
                .and_then(SectionSwitch::from_id)
                .ok_or("Unknown Develop section")?;
            editor.finish_crop();
            let change = editor.edits.borrow_mut().toggle_section(switch);
            editor.apply(Ok(change));
            Ok(())
        }),
    );

    registry.register(
        CommandSpec::new(
            "develop.solo_section",
            "Solo Develop Section",
            "Turns a section on and every other section off for this photo; when it is already the only one on, turns them all back on.",
        )
        .param(ParamSpec::required(
            "section",
            ParamKind::Choice(
                SectionSwitch::ALL
                    .map(|switch| switch.id().to_owned())
                    .into(),
            ),
            "Develop section id.",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let switch = params
                .text("section")
                .and_then(SectionSwitch::from_id)
                .ok_or("Unknown Develop section")?;
            editor.finish_crop();
            let change = editor.edits.borrow_mut().solo_section(switch);
            editor.apply(Ok(change));
            Ok(())
        }),
    );

    registry.register(
        CommandSpec::new(
            "develop.reset",
            "Reset Control",
            "Resets one develop control to its default as one undo step.",
        )
        .param(ParamSpec::required("control", control_ids(), "Control id.")),
        when(app, editing),
        on_editor(editor, |editor, params| {
            editor.reset_control(params.text("control").unwrap_or_default());
            Ok(())
        }),
    );

    let modes: Vec<String> = WhiteBalanceMode::ALL
        .iter()
        .map(|mode| white_balance_id(*mode))
        .collect();
    registry.register(
        CommandSpec::new(
            "develop.white_balance",
            "White Balance Mode",
            "Chooses the white balance mode (As Shot, Auto, a preset or Custom) as one step.",
        )
        .param(ParamSpec::required(
            "mode",
            ParamKind::Choice(modes),
            "Mode id.",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let id = params.text("mode").unwrap_or_default();
            let mode = WhiteBalanceMode::ALL
                .into_iter()
                .find(|mode| white_balance_id(*mode) == id)
                .ok_or_else(|| format!("unknown mode {id}"))?;
            editor.finish_crop();
            let change = editor.edits.borrow_mut().set_white_balance_mode(mode);
            editor.apply(Ok(change));
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.black_white",
            "Black & White",
            "Turns the open photo's black & white conversion on or off as one step \
             (toggles without `enabled`), keeping its mix.",
        )
        .menu("Photo")
        .param(ParamSpec::optional(
            "enabled",
            ParamKind::Bool,
            "On (black & white) or off (colour).",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            editor.finish_crop();
            let mut edits = editor.edits.borrow_mut();
            let enabled = params
                .bool("enabled")
                .unwrap_or(!edits.black_white_enabled());
            let change = edits.set_black_white_enabled(enabled);
            drop(edits);
            editor.apply(Ok(change));
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.lens.profile",
            "Enable Profile Corrections",
            "Turns the open photo's lens profile corrections (Lens panel, #92, #167) \
             on or off as one step (toggles without `enabled`): the distortion profile \
             the camera embedded in the RAW, under process 7 and later, and its lateral \
             chromatic aberration (colour fringe) profile, under process 12 and later. \
             Fails for a photo whose file has no profile its process applies.",
        )
        .menu("Photo")
        .param(ParamSpec::optional(
            "enabled",
            ParamKind::Bool,
            "On (correct the lens's distortion and colour fringes) or off.",
        )),
        when(app, |app| {
            editing(app) && app.global::<LensState>().get_available()
        }),
        on_editor(editor, |editor, params| {
            if let Some(reason) = crate::edits::lens_profile_unavailable(
                editor.develop.lens_profiles(),
                editor.edits.borrow().process_version(),
            ) {
                return Err(reason.to_owned());
            }
            let enabled = params
                .bool("enabled")
                .unwrap_or(!editor.edits.borrow().profile_corrections());
            // In the crop tool it is part of the session, which stays open
            // (#170).
            if editor.crop_profile_corrections(enabled) {
                return Ok(());
            }
            let mut edits = editor.edits.borrow_mut();
            let change = edits.set_profile_corrections(enabled);
            drop(edits);
            editor.apply(Ok(change));
            Ok(())
        }),
    );
    let mut defringe = CommandSpec::new(
        "develop.defringe",
        "Defringe",
        "Sets the open photo's Lens ▸ Defringe (#173) as one step: how strongly the \
         purple and the green fringes a fast lens leaves along high-contrast edges \
         (axial chromatic aberration) are pulled to the neutral colour around them \
         (0 to 20; 0 is off), and the hue ranges in degrees that count as fringe (a \
         range whose maximum is below its minimum wraps through 0°). Omitted values \
         keep theirs; `reset` sets all six back to their defaults first. Needs \
         process 6.",
    )
    .param(ParamSpec::optional(
        "reset",
        ParamKind::Bool,
        "Start from the defaults (both off).",
    ));
    for (name, id) in DEFRINGE_PARAMS {
        let spec = develop_settings::control(id.as_str()).expect("a defringe control");
        defringe = defringe.param(ParamSpec::optional(
            name,
            ParamKind::Number {
                min: f64::from(spec.minimum),
                max: f64::from(spec.maximum),
            },
            format!("{}{}", spec.label, unit(spec.unit)),
        ));
    }
    registry.register(
        defringe,
        when(app, editing),
        on_editor(editor, set_defringe),
    );
    registry.register(
        CommandSpec::new(
            "develop.vignette_style",
            "Post-Crop Vignette Style",
            "Sets the post-crop vignette's style (Effects ▸ Post-Crop Vignette, #197) as one step: \
             exposure (an exposure offset in the scene, before the tone controls, with \
             highlight protection) or paint (darkens or lightens the finished picture).",
        )
        .param(ParamSpec::required(
            "style",
            ParamKind::Choice(
                VignetteStyle::ALL
                    .iter()
                    .map(|style| style.name().to_owned())
                    .collect(),
            ),
            "Style name.",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let name = params.text("style").unwrap_or_default();
            let style =
                VignetteStyle::from_name(name).ok_or_else(|| format!("unknown style {name}"))?;
            editor.finish_crop();
            let change = editor.edits.borrow_mut().set_vignette_style(style);
            editor.apply(Ok(change));
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.black_white_filter",
            "Black & White Filter",
            "Sets the black & white mix to a coloured-filter preset (neutral, red, \
             orange, yellow, green or blue) and turns black & white on, as one step.",
        )
        .param(ParamSpec::required(
            "filter",
            ParamKind::Choice(
                BlackWhiteFilter::ALL
                    .iter()
                    .map(|filter| filter.id().to_owned())
                    .collect(),
            ),
            "Filter id.",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let id = params.text("filter").unwrap_or_default();
            let filter =
                BlackWhiteFilter::from_id(id).ok_or_else(|| format!("unknown filter {id}"))?;
            editor.finish_crop();
            let change = editor.edits.borrow_mut().set_black_white_filter(filter);
            editor.apply(Ok(change));
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.lut.import",
            "Import LUT…",
            "Copies a .cube 3D LUT into the catalog's LUT library (keyed by its \
             content, so the original may move) and applies it to the photo, as one \
             step. Without `path`, asks for the file.",
        )
        .param(ParamSpec::optional(
            "path",
            ParamKind::Text,
            "The .cube file to import.",
        )),
        when(app, editing),
        {
            let editor = Rc::downgrade(editor);
            move |_: &Registry, params: &Params| {
                let Some(editor) = editor.upgrade() else {
                    return Ok(());
                };
                let Some(app) = editor.app.upgrade() else {
                    return Ok(());
                };
                let path = params.text("path").map(std::path::PathBuf::from);
                crate::library::picker::run(&app, async move {
                    crate::lut::import(&editor, path.as_deref()).await
                })
            }
        },
    );
    registry.register(
        CommandSpec::new(
            "develop.lut.set",
            "Set LUT",
            "Chooses the photo's LUT from the catalog's library (by id, unique id \
             prefix or unique name; null or \"none\" for none) and/or sets its strength \
             (0–100 %) and input encoding, as one step.",
        )
        .param(ParamSpec::optional(
            "id",
            ParamKind::Text,
            "LUT id, id prefix or name; null or \"none\" removes the LUT.",
        ))
        .param(ParamSpec::optional(
            "strength",
            ParamKind::Number {
                min: 0.0,
                max: 100.0,
            },
            "Blend with the photo without the LUT, in percent.",
        ))
        .param(ParamSpec::optional(
            "input",
            ParamKind::Choice(
                LutInput::ALL
                    .iter()
                    .map(|input| input.id().to_owned())
                    .collect(),
            ),
            "What the LUT expects: display (sRGB / Rec. 709), f_log or f_log2.",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let lut = match params.text("id") {
                _ if params.is_null("id") => Some(None),
                Some("none") => Some(None),
                Some(key) => Some(Some(key)),
                None => None,
            };
            let request = crate::lut::LutRequest {
                lut,
                strength: params.number("strength").map(|value| value as f32),
                input: params.text("input").and_then(LutInput::from_id),
            };
            crate::lut::set(editor, &request)
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.profile.set",
            "Set Camera Profile",
            "Chooses the photo's camera profile (#254), the DNG camera profile (.dcp) its \
             colour starts from, as one step: by `name`, one installed for the photo's \
             camera (`ui.inspect` lists them under `camera_profiles`), or by `path`, a \
             .dcp file read where it is. A null `name` clears the choice: the profile a \
             DNG embeds where its process renders with one (process 14 and later), else \
             none. \"embedded\" and \"none\" choose explicitly (#293): the embedded \
             profile, or none, Photo Workflow Lab's own colour.",
        )
        .param(ParamSpec::optional(
            "name",
            ParamKind::Text,
            "Profile name, e.g. \"Adobe Standard\"; \"embedded\" or \"none\"; null clears \
             the choice.",
        ))
        .param(ParamSpec::optional(
            "path",
            ParamKind::Text,
            "A .dcp file for the photo's camera.",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let request = match (params.text("name"), params.text("path")) {
                (_, Some(path)) => {
                    crate::camera_profile::ProfileRequest::File(std::path::Path::new(path))
                }
                (Some("none"), None) => crate::camera_profile::ProfileRequest::None,
                (Some("embedded"), None) => crate::camera_profile::ProfileRequest::Embedded,
                (Some(name), None) => crate::camera_profile::ProfileRequest::Named(name),
                (None, None) if params.is_null("name") => {
                    crate::camera_profile::ProfileRequest::Clear
                }
                (None, None) => return Err("pass a `name` or a `path`".into()),
            };
            crate::camera_profile::set(editor, request)
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.pick_white_balance",
            "White Balance Picker",
            "Starts (or stops) the eyedropper: the next click on a neutral area sets the \
             white balance.",
        ),
        when(app, in_develop),
        on_app(app, |app, _| {
            app.global::<WhiteBalanceState>().invoke_toggle_picker();
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.cancel_white_balance_pick",
            "Cancel White Balance Picker",
            "Ends the eyedropper without picking.",
        ),
        when(app, |app| app.global::<WhiteBalanceState>().get_picking()),
        on_app(app, |app, _| {
            app.global::<WhiteBalanceState>().invoke_cancel_picker();
        }),
    );

    register_colour_mixer(registry, app, editor);
    register_colour_grading(registry, app, editor);
    registry.register(
        CommandSpec::new(
            "develop.undo",
            "Undo Develop Step",
            "Undoes the open photo's last develop step.",
        ),
        when(app, |app| editing(app) && app.get_can_undo()),
        on_editor(editor, |editor, _| {
            editor.undo();
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.redo",
            "Redo Develop Step",
            "Redoes the open photo's next develop step.",
        ),
        when(app, |app| editing(app) && app.get_can_redo()),
        on_editor(editor, |editor, _| {
            editor.redo();
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "edit.undo",
            "Undo",
            "In the grid or Compare, undoes the Library's last step; in Develop, the \
             photo's.",
        )
        .menu("Edit"),
        when(app, |app| {
            if in_develop(app) {
                editing(app) && app.get_can_undo()
            } else {
                app.global::<CullState>().get_can_undo()
            }
        }),
        contextual(app, "library.undo", "develop.undo"),
    );
    registry.register(
        CommandSpec::new(
            "edit.redo",
            "Redo",
            "In the grid or Compare, redoes the Library's next step; in Develop, the \
             photo's.",
        )
        .menu("Edit"),
        when(app, |app| {
            if in_develop(app) {
                editing(app) && app.get_can_redo()
            } else {
                app.global::<CullState>().get_can_redo()
            }
        }),
        contextual(app, "library.redo", "develop.redo"),
    );

    register_crop(registry, app, editor);
    register_spots(registry, app, editor);
    register_masks(registry, app, editor);
    register_view(registry, app, editor);
    super::tone_curve::register(registry, app, editor);
}

fn unit(unit: &str) -> String {
    let unit = unit.trim();
    if unit.is_empty() {
        String::new()
    } else {
        format!(", {unit}")
    }
}

/// `develop.set`: one control commits as the slider would; several commit
/// together as one step.
/// `develop.defringe`'s parameters and the controls they set.
const DEFRINGE_PARAMS: [(&str, ControlId); 6] = [
    ("purple", ControlId::DEFRINGE_PURPLE_AMOUNT),
    ("purple_hue_min", ControlId::DEFRINGE_PURPLE_HUE_MIN),
    ("purple_hue_max", ControlId::DEFRINGE_PURPLE_HUE_MAX),
    ("green", ControlId::DEFRINGE_GREEN_AMOUNT),
    ("green_hue_min", ControlId::DEFRINGE_GREEN_HUE_MIN),
    ("green_hue_max", ControlId::DEFRINGE_GREEN_HUE_MAX),
];

fn set_defringe(editor: &Editor, params: &Params) -> Result<(), String> {
    let reset = params.bool("reset").unwrap_or(false);
    let mut values = Vec::new();
    for (name, id) in DEFRINGE_PARAMS {
        let spec = develop_settings::control(id.as_str()).expect("a defringe control");
        let value = match params.number(name) {
            Some(value) if !value.is_finite() => {
                return Err(format!("{name}: not a finite value"));
            }
            Some(value) => value as f32,
            None if reset => spec.default,
            None => continue,
        };
        values.push((id, value));
    }
    if values.is_empty() {
        return Err("no defringe value given".to_owned());
    }
    {
        let edits = editor.edits.borrow();
        if let Some(spec) = develop_settings::control(ControlId::DEFRINGE_PURPLE_AMOUNT.as_str())
            && !spec.applies_to(edits.process_version())
        {
            return Err(format!(
                "Defringe needs process {}: use Photo ▸ Update to Current Process",
                spec.minimum_process().number()
            ));
        }
    }
    editor.finish_crop();
    let mut edits = editor.edits.borrow_mut();
    for (id, value) in &values {
        edits
            .preview(id.as_str(), *value)
            .map_err(|error| error.to_string())?;
    }
    let change = edits.commit("Defringe");
    drop(edits);
    editor.apply(Ok(if change == Change::None {
        Change::Preview
    } else {
        change
    }));
    Ok(())
}

fn set_controls(editor: &Editor, params: &Params) -> Result<(), String> {
    let values: Vec<(&str, f64)> = params.numbers().collect();
    if values.is_empty() {
        return Err("no control given".to_owned());
    }
    // Only crop corrections: they apply in the open crop tool (#170),
    // which stays open.
    if editor.cropping()
        && values
            .iter()
            .all(|(id, _)| crate::crop::is_crop_correction(id))
    {
        if let Some((id, _)) = values.iter().find(|(_, value)| !value.is_finite()) {
            return Err(format!("{id}: not a finite value"));
        }
        for (id, value) in &values {
            editor.crop_correction(id, *value as f32);
        }
        for (id, _) in &values {
            editor.end_crop_correction(id);
        }
        return Ok(());
    }
    editor.finish_crop();
    let mut edits = editor.edits.borrow_mut();
    for (id, value) in &values {
        edits
            .preview(id, *value as f32)
            .map_err(|error| error.to_string())?;
    }
    let change = match values.as_slice() {
        [(id, _)] => edits.release(id).map_err(|error| error.to_string())?,
        _ => {
            let labels: Vec<&str> = values
                .iter()
                .filter_map(|(id, _)| develop_settings::control(id).map(|spec| spec.label))
                .collect();
            edits.commit(&labels.join(", "))
        }
    };
    drop(edits);
    // A value equal to the current one commits nothing but may still have
    // previewed: render whatever is live.
    editor.apply(Ok(if change == Change::None {
        Change::Preview
    } else {
        change
    }));
    Ok(())
}

/// Runs `library` in the grid and `develop` in Develop.
fn contextual(
    app: &AppWindow,
    library: &'static str,
    develop: &'static str,
) -> impl Fn(&Registry, &Params) -> Result<(), String> + 'static {
    let ui = app.as_weak();
    move |registry, _| {
        let Some(app) = ui.upgrade() else {
            return Ok(());
        };
        let id = if in_develop(&app) { develop } else { library };
        registry
            .execute(id, &Value::Null)
            .map_err(|error| error.to_string())
    }
}

fn register_crop(registry: &Registry, app: &AppWindow, editor: &Rc<Editor>) {
    registry.register(
        CommandSpec::new(
            "crop.toggle",
            "Crop & Straighten",
            "Opens the crop tool on the open photo, or commits it when open.",
        )
        .menu("Photo"),
        when(app, editing),
        on_app(app, |app, _| app.global::<CropState>().invoke_toggle()),
    );
    registry.register(
        CommandSpec::new(
            "crop.done",
            "Done Cropping",
            "Commits the crop tool as one undo step.",
        ),
        when(app, cropping),
        on_app(app, |app, _| app.global::<CropState>().invoke_done()),
    );
    registry.register(
        CommandSpec::new(
            "crop.cancel",
            "Cancel Crop",
            "Closes the crop tool without changes.",
        ),
        when(app, cropping),
        on_app(app, |app, _| app.global::<CropState>().invoke_cancel()),
    );
    registry.register(
        CommandSpec::new(
            "crop.swap",
            "Swap Aspect",
            "Swaps the crop aspect between landscape and portrait.",
        ),
        when(app, cropping),
        on_app(app, |app, _| app.global::<CropState>().invoke_swap()),
    );
    registry.register(
        CommandSpec::new(
            "crop.lock",
            "Lock Aspect",
            "Locks the crop's ratio as it is, so dragging a handle keeps it, or \
             unlocks it (Free); toggles without a value (#177).",
        )
        .param(ParamSpec::optional(
            "locked",
            ParamKind::Bool,
            "Locked (true) or free (false).",
        )),
        when(app, cropping),
        on_editor(editor, |editor, params| {
            editor.lock_crop(params.bool("locked"));
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "crop.overlay",
            "Crop Overlay",
            "Chooses the composition overlay over the crop, or the next one \
             without a value (#177). Kept for the app session.",
        )
        .param(ParamSpec::optional(
            "overlay",
            ParamKind::choice(&crate::crop::OVERLAYS),
            "Overlay.",
        )),
        when(app, cropping),
        on_app(app, |app, params| {
            let state = app.global::<CropState>();
            let overlay = match params.text("overlay") {
                Some(overlay) => overlay.to_string(),
                None => crate::crop::next_overlay(&state.get_overlay()).to_string(),
            };
            state.set_overlay(overlay.into());
        }),
    );
    let presets = crop_preset_choices(editor.crop_presets.borrow().saved());
    registry.register(
        CommandSpec::new(
            "crop.preset",
            "Crop Aspect",
            "Chooses the crop tool's aspect ratio: a built-in preset, or a saved custom \
             ratio by its label (e.g. \"12:5\").",
        )
        .param(ParamSpec::required("preset", presets, "Aspect.")),
        when(app, cropping),
        on_app(app, |app, params| {
            let preset = params.text("preset").unwrap_or_default();
            app.global::<CropState>().invoke_set_preset(preset.into());
        }),
    );
    let side = ParamKind::Number {
        min: 0.01,
        max: CustomAspect::LARGEST_SIDE,
    };
    registry.register(
        CommandSpec::new(
            "crop.set_aspect",
            "Custom Aspect",
            "Sets the crop tool to a typed width:height ratio, in the crop's \
             current orientation, optionally saving it as a preset.",
        )
        .param(ParamSpec::required("width", side.clone(), "Ratio width."))
        .param(ParamSpec::required("height", side, "Ratio height."))
        .param(ParamSpec::optional(
            "save",
            ParamKind::Bool,
            "Also save it with the preset buttons.",
        )),
        when(app, cropping),
        on_editor(editor, |editor, params| {
            let side = |name| {
                let value = params.number(name).unwrap_or_default();
                (value * 100.0).round() / 100.0
            };
            let text = format!("{}:{}", side("width"), side("height"));
            if editor.apply_custom(&text, params.bool("save").unwrap_or(false)) {
                Ok(())
            } else {
                Err(format!("{text} is not a usable ratio"))
            }
        }),
    );
    registry.register(
        CommandSpec::new(
            "crop.remove_aspect",
            "Remove Saved Aspect",
            "Removes a saved custom ratio from the crop tool's presets.",
        )
        .param(ParamSpec::required(
            "ratio",
            ParamKind::Text,
            "The saved ratio, as width:height.",
        )),
        when(app, cropping),
        on_editor(editor, |editor, params| {
            let ratio = params.text("ratio").unwrap_or_default();
            if editor.remove_preset(ratio) {
                Ok(())
            } else {
                Err(format!("{ratio} is not a saved ratio"))
            }
        }),
    );
    let limit = f64::from(Geometry::MAX_STRAIGHTEN);
    registry.register(
        CommandSpec::new(
            "crop.straighten",
            "Straighten",
            "Sets the crop tool's straighten angle.",
        )
        .param(ParamSpec::required(
            "degrees",
            ParamKind::Number {
                min: -limit,
                max: limit,
            },
            "Angle in degrees, clockwise.",
        )),
        when(app, cropping),
        on_app(app, |app, params| {
            let state = app.global::<CropState>();
            state.invoke_straighten_changed(params.number("degrees").unwrap_or_default() as f32);
            state.invoke_straighten_released();
        }),
    );
    registry.register(
        CommandSpec::new(
            "crop.reset",
            "Reset Crop",
            "Returns the crop tool to the full frame.",
        ),
        when(app, cropping),
        on_app(app, |app, _| app.global::<CropState>().invoke_reset()),
    );
    registry.register(
        CommandSpec::new(
            "crop.ruler",
            "Straighten Ruler",
            "Turns the crop tool's straighten ruler on or off: drag a line along \
             something level or plumb and the photo turns so it is (#120).",
        ),
        when(app, cropping),
        on_app(app, |app, _| app.global::<RulerState>().invoke_toggle()),
    );
    registry.register(
        CommandSpec::new(
            "crop.ruler_cancel",
            "Leave Straighten Ruler",
            "Leaves the straighten ruler without turning the photo; the crop tool \
             stays open.",
        ),
        when(app, |app| {
            cropping(app) && app.global::<RulerState>().get_active()
        }),
        on_app(app, |app, _| app.global::<RulerState>().invoke_cancel()),
    );
    registry.register(
        CommandSpec::new(
            "crop.guided",
            "Guided Perspective",
            "Turns the crop tool's guided perspective on or off: drag guides along up \
             to two verticals and two horizontals, and Vertical, Horizontal and the \
             straighten angle are solved so they are plumb and level (#129). The \
             guides are kept with the photo's edit and shown again (#136).",
        ),
        when(app, cropping),
        on_app(app, |app, _| app.global::<GuidesState>().invoke_toggle()),
    );
    registry.register(
        CommandSpec::new(
            "crop.guided_cancel",
            "Leave Guided Perspective",
            "Leaves guided perspective, keeping its correction; the crop tool stays \
             open.",
        ),
        when(app, |app| {
            cropping(app) && app.global::<GuidesState>().get_active()
        }),
        on_app(app, |app, _| app.global::<GuidesState>().invoke_cancel()),
    );
    registry.register(
        CommandSpec::new(
            "crop.guide_delete",
            "Delete Guide",
            "Deletes the selected perspective guide (the one last drawn or moved) and \
             solves again without it.",
        ),
        when(app, |app| {
            cropping(app) && app.global::<GuidesState>().get_can_delete()
        }),
        on_app(app, |app, _| app.global::<GuidesState>().invoke_delete()),
    );
    registry.register(
        CommandSpec::new(
            "crop.rotate",
            "Rotate",
            "Turns the photo a quarter turn as one undo step.",
        )
        .menu("Photo")
        .param(ParamSpec::required(
            "clockwise",
            ParamKind::Bool,
            "Right (true) or left (false).",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            editor.rotate(params.bool("clockwise").unwrap_or(true));
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "crop.flip",
            "Flip Horizontal",
            "Mirrors the photo left to right as one undo step.",
        )
        .menu("Photo"),
        when(app, editing),
        on_editor(editor, |editor, _| {
            editor.flip();
            Ok(())
        }),
    );
}

fn spotting(app: &AppWindow) -> bool {
    app.global::<SpotState>().get_active()
}

/// A spot's index parameter, or the selected spot.
fn spot_index(editor: &Editor, params: &Params) -> Result<usize, String> {
    let count = editor.edits.borrow().spots().len();
    let index = match params.integer("index") {
        Some(index) => usize::try_from(index).ok(),
        None => editor
            .spots
            .borrow()
            .as_ref()
            .and_then(|session| session.selected(count)),
    };
    index.filter(|&index| index < count).ok_or_else(|| {
        format!(
            "no spot {} of {count}",
            params.integer("index").unwrap_or(-1)
        )
    })
}

/// A fraction of the stored frame.
fn fraction() -> ParamKind {
    ParamKind::Number { min: 0.0, max: 1.0 }
}

fn spot_modes() -> ParamKind {
    ParamKind::choice(&["heal", "clone"])
}

fn spot_radius() -> ParamKind {
    ParamKind::Number {
        min: f64::from(image_domain::MIN_SPOT_RADIUS),
        max: f64::from(image_domain::MAX_SPOT_RADIUS),
    }
}

fn spot_index_param() -> ParamSpec {
    ParamSpec::optional(
        "index",
        ParamKind::Integer {
            min: 0,
            max: image_domain::MAX_SPOTS as i64 - 1,
        },
        "The spot, in the order placed (0 first); the selected one by default.",
    )
}

/// Spot removal (#131): the tool and the spots, as fractions of the
/// stored (sensor) frame, with the radius a fraction of its long side.
fn register_spots(registry: &Registry, app: &AppWindow, editor: &Rc<Editor>) {
    registry.register(
        CommandSpec::new(
            "develop.spot.toggle",
            "Spot Removal",
            "Opens the spot removal tool on the open photo, or closes it keeping its \
             spots.",
        )
        .menu("Photo"),
        when(app, editing),
        on_app(app, |app, _| app.global::<SpotState>().invoke_toggle()),
    );
    registry.register(
        CommandSpec::new(
            "develop.spot.done",
            "Done Removing Spots",
            "Closes the spot tool; each spot it changed is already its own undo step.",
        ),
        when(app, spotting),
        on_app(app, |app, _| app.global::<SpotState>().invoke_done()),
    );
    registry.register(
        CommandSpec::new(
            "develop.spot.cancel",
            "Cancel Spot Removal",
            "Closes the spot tool, undoing every step it made.",
        ),
        when(app, spotting),
        on_app(app, |app, _| app.global::<SpotState>().invoke_cancel()),
    );
    registry.register(
        CommandSpec::new(
            "develop.spot.add",
            "Add Spot",
            "Heals or clones a spot as one undo step. Without a source, the one around \
             it whose edge matches best is found. Coordinates are fractions of the \
             stored (sensor) frame; the radius is a fraction of its long side.",
        )
        .param(ParamSpec::required("x", fraction(), "Centre, across."))
        .param(ParamSpec::required("y", fraction(), "Centre, down."))
        .param(ParamSpec::optional(
            "source_x",
            fraction(),
            "Source centre, across.",
        ))
        .param(ParamSpec::optional(
            "source_y",
            fraction(),
            "Source centre, down.",
        ))
        .param(ParamSpec::optional(
            "radius",
            spot_radius(),
            "Radius; the brush's by default.",
        ))
        .param(ParamSpec::optional(
            "mode",
            spot_modes(),
            "heal (default: the brush's) or clone.",
        ))
        .param(ParamSpec::optional(
            "feather",
            fraction(),
            "Softened fraction of the radius.",
        ))
        .param(ParamSpec::optional(
            "opacity",
            fraction(),
            "Strength, 0 to 1.",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let count = editor.edits.borrow().spots().len();
            if count >= image_domain::MAX_SPOTS {
                return Err(format!(
                    "a photo holds at most {} spots",
                    image_domain::MAX_SPOTS
                ));
            }
            let brush = editor
                .spots
                .borrow()
                .as_ref()
                .map_or(editor.spot_brush.get(), |session| session.brush);
            let number = |name| params.number(name).map(|value| value as f32);
            let (x, y) = (number("x").unwrap_or(0.5), number("y").unwrap_or(0.5));
            let source = number("source_x").zip(number("source_y"));
            let spot = image_domain::Spot {
                mode: params
                    .text("mode")
                    .and_then(image_domain::SpotMode::from_id)
                    .unwrap_or(brush.mode),
                x,
                y,
                source_x: source.map_or(x, |(sx, _)| sx),
                source_y: source.map_or(y, |(_, sy)| sy),
                radius: number("radius").unwrap_or(brush.radius),
                feather: number("feather").unwrap_or(brush.feather),
                opacity: number("opacity").unwrap_or(brush.opacity),
            };
            editor.change_spots(None, |session, spots| {
                spots.push(spot);
                session.select(Some(spots.len() - 1));
                true
            });
            if source.is_none() {
                editor.auto_source(count);
            }
            let change = editor.edits.borrow_mut().commit("Add Spot");
            editor.apply(Ok(change));
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.spot.move",
            "Move Spot",
            "Moves a spot, its source or both, as one undo step.",
        )
        .param(spot_index_param())
        .param(ParamSpec::optional("x", fraction(), "Centre, across."))
        .param(ParamSpec::optional("y", fraction(), "Centre, down."))
        .param(ParamSpec::optional(
            "source_x",
            fraction(),
            "Source centre, across.",
        ))
        .param(ParamSpec::optional(
            "source_y",
            fraction(),
            "Source centre, down.",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let index = spot_index(editor, params)?;
            let number = |name| params.number(name).map(|value| value as f32);
            let moves_source = number("source_x").is_some() || number("source_y").is_some();
            let label = if moves_source && number("x").is_none() && number("y").is_none() {
                "Move Spot Source"
            } else {
                "Move Spot"
            };
            editor.change_spots(Some(label), |session, spots| {
                let spot = &mut spots[index];
                let before = *spot;
                spot.x = number("x").unwrap_or(spot.x);
                spot.y = number("y").unwrap_or(spot.y);
                spot.source_x = number("source_x").unwrap_or(spot.source_x);
                spot.source_y = number("source_y").unwrap_or(spot.source_y);
                session.select(Some(index));
                *spot != before
            });
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.spot.remove",
            "Remove Spot",
            "Removes a spot (the selected one by default) as one undo step.",
        )
        .param(spot_index_param()),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let index = spot_index(editor, params)?;
            editor.change_spots(Some("Remove Spot"), |session, spots| {
                spots.remove(index);
                session.select(None);
                true
            });
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.spot.set",
            "Set Spot",
            "Sets a spot's mode, radius, feather or opacity as one undo step: the given \
             spot, else the selected one, else (with the tool open) the brush new spots \
             are made with.",
        )
        .param(spot_index_param())
        .param(ParamSpec::optional("mode", spot_modes(), "heal or clone."))
        .param(ParamSpec::optional("radius", spot_radius(), "Radius."))
        .param(ParamSpec::optional(
            "feather",
            fraction(),
            "Softened fraction of the radius.",
        ))
        .param(ParamSpec::optional(
            "opacity",
            fraction(),
            "Strength, 0 to 1.",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let number = |name| params.number(name).map(|value| value as f32);
            let mode = params
                .text("mode")
                .and_then(image_domain::SpotMode::from_id);
            let apply = |brush: &mut crate::spots::SpotBrush| {
                brush.mode = mode.unwrap_or(brush.mode);
                brush.radius = number("radius").unwrap_or(brush.radius);
                brush.feather = number("feather").unwrap_or(brush.feather);
                brush.opacity = number("opacity").unwrap_or(brush.opacity);
            };
            let label = if mode.is_some() {
                "Spot Mode"
            } else {
                "Set Spot"
            };
            match params.integer("index") {
                Some(_) => {
                    let index = spot_index(editor, params)?;
                    editor.change_spots(Some(label), |session, spots| {
                        session.select(Some(index));
                        let spot = &mut spots[index];
                        let mut brush = crate::spots::SpotBrush {
                            mode: spot.mode,
                            radius: spot.radius,
                            feather: spot.feather,
                            opacity: spot.opacity,
                        };
                        apply(&mut brush);
                        let before = *spot;
                        (spot.mode, spot.radius, spot.feather, spot.opacity) =
                            (brush.mode, brush.radius, brush.feather, brush.opacity);
                        *spot != before
                    });
                }
                None if editor.spotting() => editor.adjust_spot(label, true, apply),
                None => return Err("give the spot's index".to_owned()),
            }
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.spot.select",
            "Select Spot",
            "Selects a spot in the spot tool, showing its source, or none.",
        )
        .param(ParamSpec::optional(
            "index",
            ParamKind::Integer {
                min: -1,
                max: image_domain::MAX_SPOTS as i64 - 1,
            },
            "The spot, in the order placed; -1 or none for no selection.",
        )),
        when(app, spotting),
        on_editor(editor, |editor, params| {
            let index = params
                .integer("index")
                .and_then(|index| usize::try_from(index).ok());
            let count = editor.edits.borrow().spots().len();
            if index.is_some_and(|index| index >= count) {
                return Err(format!("no spot {index:?} of {count}"));
            }
            editor.change_spots(None, |session, _| {
                session.select(index);
                false
            });
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.spot.resize",
            "Resize Spot",
            "Scales the selected spot's radius (else the brush's) by a factor, as one \
             undo step.",
        )
        .param(ParamSpec::required(
            "factor",
            ParamKind::Number {
                min: 0.1,
                max: 10.0,
            },
            "Below 1 shrinks, above 1 grows.",
        )),
        when(app, spotting),
        on_editor(editor, |editor, params| {
            let factor = params.number("factor").unwrap_or(1.0) as f32;
            editor.adjust_spot("Resize Spot", true, |brush| brush.radius *= factor);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.spot.reset",
            "Reset Spot Removal",
            "Removes every spot from the open photo as one undo step.",
        ),
        when(app, editing),
        on_editor(editor, |editor, _| {
            editor.reset_spots();
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.spot.visualise",
            "Visualise Spots",
            "Shows the photo's edges in greys, to find dust, or the photo again \
             (toggles without `enabled`). A view mode of the spot tool; never \
             exported.",
        )
        .param(ParamSpec::optional(
            "enabled",
            ParamKind::Bool,
            "On or off.",
        ))
        .param(ParamSpec::optional(
            "threshold",
            ParamKind::Integer { min: 0, max: 100 },
            "Higher shows fainter detail.",
        )),
        when(app, spotting),
        on_editor(editor, |editor, params| {
            let enabled = params.bool("enabled").or_else(|| {
                params
                    .integer("threshold")
                    .is_none()
                    .then(|| !editor.develop.spot_visualise().enabled)
            });
            let threshold = params
                .integer("threshold")
                .map(|value| value.clamp(0, 100) as u8);
            editor.set_spot_visualise(enabled, threshold);
            Ok(())
        }),
    );
}

/// `crop.preset`'s values: the built-in presets, then the saved ratios
/// (#100), as their buttons are labelled.
/// A mask's index parameter, or the last mask (the newest).
fn mask_index(editor: &Editor, params: &Params) -> Result<usize, String> {
    let count = editor.edits.borrow().masks().len();
    let index = match params.integer("index") {
        Some(index) => usize::try_from(index).ok(),
        None => editor.selected_mask().or(count.checked_sub(1)),
    };
    index.filter(|&index| index < count).ok_or_else(|| {
        format!(
            "no mask {} of {count}",
            params.integer("index").unwrap_or(-1)
        )
    })
}

fn mask_index_param() -> ParamSpec {
    ParamSpec::optional(
        "index",
        ParamKind::Integer {
            min: 0,
            max: image_domain::MAX_MASKS as i64 - 1,
        },
        "The mask, in application order (0 first); by default the Masks tool's \
         selected one, else the last.",
    )
}

fn component_param(doc: &str) -> ParamSpec {
    ParamSpec::optional(
        "component",
        ParamKind::Integer {
            min: 0,
            max: image_domain::MAX_PARTS as i64,
        },
        doc,
    )
}

/// The `component` of mask `index` given, or by default the Masks tool's
/// selected one when it is of that mask, else the first.
fn component_index(
    editor: &Editor,
    params: &Params,
    mask: &develop_settings::Mask,
    index: usize,
) -> Result<usize, String> {
    let count = mask.component_count();
    match params.integer("component") {
        Some(component) => usize::try_from(component)
            .ok()
            .filter(|&component| component < count)
            .ok_or_else(|| format!("no component {component} of {count}")),
        None => Ok(editor
            .selected_component()
            .filter(|(selected, _)| *selected == index)
            .map_or(0, |(_, component)| component)),
    }
}

fn mode_param(doc: &str) -> ParamSpec {
    ParamSpec::optional(
        "mode",
        ParamKind::choice(&["add", "subtract", "intersect"]),
        doc,
    )
}

/// A coordinate of the as-shot frame, allowed a frame beyond each edge.
fn mask_coordinate() -> ParamKind {
    ParamKind::Number {
        min: f64::from(-develop_settings::MASK_POINT_REACH),
        max: f64::from(1.0 + develop_settings::MASK_POINT_REACH),
    }
}

fn mask_radius() -> ParamKind {
    ParamKind::Number {
        min: f64::from(develop_settings::MIN_MASK_RADIUS),
        max: f64::from(develop_settings::MAX_MASK_RADIUS),
    }
}

fn brush_radius() -> ParamKind {
    ParamKind::Number {
        min: f64::from(image_domain::MIN_BRUSH_RADIUS),
        max: f64::from(image_domain::MAX_BRUSH_RADIUS),
    }
}

fn percent() -> ParamKind {
    ParamKind::Number {
        min: 0.0,
        max: 100.0,
    }
}

/// The shape parameters of `develop.mask.add` and `develop.mask.shape`,
/// with the label of a change to only those in each group.
const MASK_SHAPE_PARAMS: [(&str, &str); 16] = [
    ("start_x", "Move Mask"),
    ("start_y", "Move Mask"),
    ("end_x", "Move Mask"),
    ("end_y", "Move Mask"),
    ("centre_x", "Move Mask"),
    ("centre_y", "Move Mask"),
    ("radius_x", "Resize Mask"),
    ("radius_y", "Resize Mask"),
    ("angle", "Rotate Mask"),
    ("feather", "Mask Feather"),
    ("roundness", "Mask Roundness"),
    ("low", "Luminance Range"),
    ("high", "Luminance Range"),
    ("hue", "Colour Range"),
    ("saturation", "Colour Range"),
    ("range", "Colour Range"),
];

fn with_mask_shape_params(mut spec: CommandSpec) -> CommandSpec {
    for (name, doc) in [
        ("start_x", "Linear: where the full effect starts, across."),
        ("start_y", "Linear: where the full effect starts, down."),
        ("end_x", "Linear: where the effect ends, across."),
        ("end_y", "Linear: where the effect ends, down."),
        ("centre_x", "Radial: centre, across."),
        ("centre_y", "Radial: centre, down."),
    ] {
        spec = spec.param(ParamSpec::optional(name, mask_coordinate(), doc));
    }
    spec.param(ParamSpec::optional(
        "radius_x",
        mask_radius(),
        "Radial: radius across the mask, a fraction of the long side.",
    ))
    .param(ParamSpec::optional(
        "radius_y",
        mask_radius(),
        "Radial: radius along the mask, a fraction of the long side.",
    ))
    .param(ParamSpec::optional(
        "angle",
        ParamKind::Number {
            min: -180.0,
            max: 180.0,
        },
        "Radial: turn in degrees, clockwise.",
    ))
    .param(ParamSpec::optional(
        "feather",
        percent(),
        "Radial: the softened outer share of the radius, in %. A range: how \
         softly its edges fall off, in %.",
    ))
    .param(ParamSpec::optional(
        "roundness",
        percent(),
        "Radial: 100 an ellipse, lower towards a rounded rectangle.",
    ))
    .param(ParamSpec::optional(
        "low",
        percent(),
        "Luminance: the darkest lightness taken fully (CIE L*, 0 to 100).",
    ))
    .param(ParamSpec::optional(
        "high",
        percent(),
        "Luminance: the brightest lightness taken fully (CIE L*, 0 to 100).",
    ))
    .param(ParamSpec::optional(
        "hue",
        ParamKind::Number {
            min: 0.0,
            max: 360.0,
        },
        "Colour: the hue in degrees (OKLab; 0 red, 90 yellow, 220 sky blue).",
    ))
    .param(ParamSpec::optional(
        "saturation",
        percent(),
        "Colour: the colour's saturation, in %.",
    ))
    .param(ParamSpec::optional(
        "range",
        percent(),
        "Colour: how far from the colour is taken fully, in %.",
    ))
}

/// Applies the shape parameters given to `shape`; an error for one of
/// another kind.
fn reshape(
    shape: develop_settings::MaskShape,
    params: &Params,
) -> Result<develop_settings::MaskShape, String> {
    use develop_settings::{MaskPoint, MaskShape};
    let number = |name| params.number(name).map(|value| value as f32);
    let point = |point: MaskPoint, x, y| MaskPoint {
        x: number(x).unwrap_or(point.x),
        y: number(y).unwrap_or(point.y),
    };
    let points: &[&str] = match shape {
        MaskShape::Linear { .. } => &["start_x", "start_y", "end_x", "end_y"],
        MaskShape::Radial { .. } => &["centre_x", "centre_y", "radius_x", "radius_y"],
        // Painted (develop.mask.stroke) or read off the pixel.
        _ => &[],
    };
    let own = |name: &str| points.contains(&name) || shape.number(name).is_some();
    if let Some((name, _)) = MASK_SHAPE_PARAMS
        .iter()
        .find(|(name, _)| !own(name) && params.number(name).is_some())
    {
        return Err(format!("a {} mask has no {name}", shape.kind()));
    }
    let mut shape = match shape {
        MaskShape::Linear { start, end } => MaskShape::Linear {
            start: point(start, "start_x", "start_y"),
            end: point(end, "end_x", "end_y"),
        },
        MaskShape::Radial {
            centre,
            radius,
            angle,
            feather,
            roundness,
        } => MaskShape::Radial {
            centre: point(centre, "centre_x", "centre_y"),
            radius: point(radius, "radius_x", "radius_y"),
            angle,
            feather,
            roundness,
        },
        other => other,
    };
    for (name, _, _) in MaskShape::NUMBERS {
        if let Some(value) = number(name) {
            shape = shape.with_number(name, value).unwrap_or(shape);
        }
    }
    Ok(shape)
}

/// The undo label of a change to the shape parameters given, or `None`
/// for none.
fn reshape_label(params: &Params) -> Option<&'static str> {
    let mut labels: Vec<&str> = MASK_SHAPE_PARAMS
        .iter()
        .filter(|(name, _)| params.number(name).is_some())
        .map(|(_, label)| *label)
        .collect();
    labels.dedup();
    match labels.as_slice() {
        [] => None,
        [label] => Some(label),
        _ => Some("Reshape Mask"),
    }
}

/// A stroke's points from `text`: `x,y` pairs of the as-shot frame
/// (fractions of its width and height) separated by spaces or `;`.
fn stroke_points(text: &str) -> Result<Vec<[u16; 2]>, String> {
    let points = text
        .split(|c: char| c.is_whitespace() || c == ';')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let parsed = pair.split_once(',').and_then(|(x, y)| {
                let (x, y) = (x.trim().parse::<f32>().ok()?, y.trim().parse::<f32>().ok()?);
                (x.is_finite() && y.is_finite()).then(|| image_domain::BrushStroke::grid(x, y))
            });
            parsed.ok_or_else(|| format!("{pair:?} is not an x,y point"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if points.is_empty() {
        return Err("a stroke needs at least one point".to_owned());
    }
    if points.len() > image_domain::MAX_STROKE_POINTS {
        return Err(format!(
            "a stroke holds at most {} points",
            image_domain::MAX_STROKE_POINTS
        ));
    }
    Ok(points)
}

/// Replaces the masks as one step labelled `label`; the Masks tool, if
/// open, selects `selected`.
fn commit_masks(
    editor: &Editor,
    masks: &[develop_settings::Mask],
    label: &str,
    selected: Option<usize>,
) {
    editor.finish_crop();
    let change = editor.edits.borrow_mut().set_masks(masks, label);
    editor.apply(Ok(change));
    editor.masks_replaced(selected);
}

fn masking(app: &AppWindow) -> bool {
    app.global::<MaskState>().get_active()
}

/// Masked local adjustments (#198): linear and radial masks in the as-shot
/// frame (the photo as shot, before Crop & Rotate's turns and flip), as
/// fractions of its width and height, with radii fractions of its long
/// side. Each change is one undo step.
fn register_masks(registry: &Registry, app: &AppWindow, editor: &Rc<Editor>) {
    registry.register(
        with_mask_shape_params(
            CommandSpec::new(
                "develop.mask.add",
                "Add Mask",
                "Adds a linear, radial, brush, luminance or colour mask, without \
                 edits, as one undo step. Points are fractions of the as-shot frame \
                 (the photo as shot, before Crop & Rotate's turns and flip); without \
                 them, a linear mask darkens from the top edge to a third of the way \
                 down and a radial one is a circle in the middle. A brush mask starts \
                 empty: paint on it with develop.mask.stroke. A luminance mask takes \
                 the brighter half, a colour one a sky blue, until set. Combine it \
                 with others with develop.mask.component.add; set its edits with \
                 develop.mask.set.",
            )
            .param(ParamSpec::required(
                "kind",
                ParamKind::choice(&develop_settings::MaskShape::KINDS),
                "linear, radial, brush, luminance or colour.",
            ))
            .param(ParamSpec::optional("name", ParamKind::Text, "Its name.")),
        ),
        when(app, editing),
        on_editor(editor, |editor, params| {
            use develop_settings::{Mask, MaskShape};
            let mut masks = editor.edits.borrow().masks().to_vec();
            if masks.len() >= image_domain::MAX_MASKS {
                return Err(format!(
                    "a photo holds at most {} masks",
                    image_domain::MAX_MASKS
                ));
            }
            let shape = params
                .text("kind")
                .and_then(MaskShape::of_kind)
                .unwrap_or(MaskShape::LINEAR);
            let shape = reshape(shape, params)?;
            let name = params.text("name").map_or_else(
                || crate::masks::default_mask_name(&masks, &shape),
                str::to_owned,
            );
            masks.push(Mask::new(name, shape));
            let added = masks.len() - 1;
            commit_masks(
                editor,
                &masks,
                &format!("Add {} Mask", shape.label()),
                Some(added),
            );
            Ok(())
        }),
    );
    let mut set = CommandSpec::new(
        "develop.mask.set",
        "Set Mask",
        "Sets a mask's amount, edits, inversion, visibility or name as one undo step \
         (the last mask by default). Exposure is in stops, the other edits in -100 to \
         100, the amount in %.",
    )
    .param(mask_index_param());
    for control in
        std::iter::once(&develop_settings::MASK_AMOUNT).chain(develop_settings::MASK_EDITS)
    {
        let name = control.id.as_str().trim_start_matches("mask.");
        set = set.param(ParamSpec::optional(
            name,
            ParamKind::Number {
                min: f64::from(control.minimum),
                max: f64::from(control.maximum),
            },
            format!("{}{}.", control.label, unit(control.unit)),
        ));
    }
    let set = set
        .param(ParamSpec::optional(
            "invert",
            ParamKind::Bool,
            "Swaps inside and outside.",
        ))
        .param(ParamSpec::optional(
            "visible",
            ParamKind::Bool,
            "Whether the mask renders.",
        ))
        .param(ParamSpec::optional("name", ParamKind::Text, "Its name."));
    registry.register(
        set,
        when(app, editing),
        on_editor(editor, |editor, params| {
            let index = mask_index(editor, params)?;
            let mut masks = editor.edits.borrow().masks().to_vec();
            let mask = &mut masks[index];
            let mut labels = Vec::new();
            for control in
                std::iter::once(&develop_settings::MASK_AMOUNT).chain(develop_settings::MASK_EDITS)
            {
                let name = control.id.as_str().trim_start_matches("mask.");
                if let Some(value) = params.number(name) {
                    let value = control
                        .normalize(value as f32)
                        .ok_or_else(|| format!("{name} is not a number"))?;
                    control.store(mask, value);
                    labels.push(format!("Mask {}", control.label));
                }
            }
            if let Some(invert) = params.bool("invert") {
                mask.invert = invert;
                labels.push("Invert Mask".to_owned());
            }
            if let Some(visible) = params.bool("visible") {
                mask.visible = visible;
                labels.push(if visible { "Show Mask" } else { "Hide Mask" }.to_owned());
            }
            if let Some(name) = params.text("name") {
                mask.name = name.to_owned();
                labels.push("Rename Mask".to_owned());
            }
            let label = match labels.as_slice() {
                [] => return Ok(()),
                [label] => label.clone(),
                _ => "Edit Mask".to_owned(),
            };
            commit_masks(editor, &masks, &label, Some(index));
            Ok(())
        }),
    );
    registry.register(
        with_mask_shape_params(
            CommandSpec::new(
                "develop.mask.shape",
                "Shape Mask",
                "Moves, resizes, turns or softens a mask's component (the selected \
                 mask and component by default, else the last mask's first), or sets \
                 a range's values, as one undo step. Parameters of another kind are \
                 an error.",
            )
            .param(mask_index_param())
            .param(component_param(
                "The component, 0 the first; by default the Masks tool's selected one.",
            )),
        ),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let index = mask_index(editor, params)?;
            let mut masks = editor.edits.borrow().masks().to_vec();
            let component = component_index(editor, params, &masks[index], index)?;
            let shape = masks[index]
                .component(component)
                .ok_or("no such component")?;
            masks[index].set_component(component, reshape(shape, params)?);
            let Some(label) = reshape_label(params) else {
                return Ok(());
            };
            commit_masks(editor, &masks, label, Some(index));
            editor.select_mask_component(index, component);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.mask.stroke",
            "Paint Brush Stroke",
            "Paints one stroke on a brush mask (the selected one by default, else the \
             last) as one undo step, as a drag with the brush (K) does. Points are \
             x,y fractions of the as-shot frame separated by spaces; the size, \
             feather, flow and erase are the brush's unless given.",
        )
        .param(mask_index_param())
        .param(ParamSpec::required(
            "points",
            ParamKind::Text,
            "The stroke's path: \"x,y x,y …\", fractions of the as-shot frame.",
        ))
        .param(ParamSpec::optional(
            "radius",
            brush_radius(),
            "The brush's radius, a fraction of the as-shot long side.",
        ))
        .param(ParamSpec::optional(
            "feather",
            percent(),
            "The softened outer share of the radius, in %.",
        ))
        .param(ParamSpec::optional(
            "flow",
            percent(),
            "How much one stroke adds (or erases), in %.",
        ))
        .param(ParamSpec::optional(
            "erase",
            ParamKind::Bool,
            "Takes away from the mask instead.",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            use develop_settings::MaskShape;
            let index = mask_index(editor, params)?;
            let mut masks = editor.edits.borrow().masks().to_vec();
            let brush = masks[index].brush_component();
            let Some((component, MaskShape::Brush { strokes })) =
                brush.and_then(|component| Some((component, masks[index].component(component)?)))
            else {
                return Err(format!(
                    "mask {index} is a {} mask, without a brush",
                    masks[index].kind()
                ));
            };
            if strokes.len() >= image_domain::MAX_BRUSH_STROKES {
                return Err(format!(
                    "a brush mask holds at most {} strokes",
                    image_domain::MAX_BRUSH_STROKES
                ));
            }
            let brush = editor
                .masks
                .borrow()
                .as_ref()
                .map(crate::masks::MaskSession::brush)
                .unwrap_or_default();
            let number = |name| params.number(name).map(|value| value as f32);
            let brush = brush.with(
                number("radius").unwrap_or(brush.radius),
                number("feather").unwrap_or(brush.feather),
                number("flow").unwrap_or(brush.flow),
                params.bool("erase").unwrap_or(brush.erase),
            );
            let stroke = image_domain::BrushStroke {
                points: stroke_points(params.text("points").unwrap_or_default())?,
                ..brush.dab()
            }
            .sanitized()
            .ok_or("the stroke is empty")?;
            masks[index].set_component(
                component,
                MaskShape::Brush {
                    strokes: strokes.committed().with(stroke),
                },
            );
            let label = if brush.erase {
                "Erase Stroke"
            } else {
                "Brush Stroke"
            };
            commit_masks(editor, &masks, label, Some(index));
            Ok(())
        }),
    );
    register_mask_components(registry, app, editor);
    registry.register(
        CommandSpec::new(
            "develop.mask.remove",
            "Delete Mask",
            "Deletes a mask (the last one by default) as one undo step.",
        )
        .param(mask_index_param()),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let index = mask_index(editor, params)?;
            let mut masks = editor.edits.borrow().masks().to_vec();
            masks.remove(index);
            commit_masks(editor, &masks, "Delete Mask", None);
            Ok(())
        }),
    );
    register_mask_tool(registry, app, editor);
}

/// A mask's components (#198 step 6): each combines with the mask so far
/// by adding, subtracting or intersecting. Each change is one undo step.
fn register_mask_components(registry: &Registry, app: &AppWindow, editor: &Rc<Editor>) {
    registry.register(
        with_mask_shape_params(
            CommandSpec::new(
                "develop.mask.component.add",
                "Add Mask Component",
                "Combines a mask (the selected one by default, else the last) with \
                 another component, as one undo step: a range intersects by default \
                 (the gradient only where it is bright, or blue), a shape or the \
                 brush adds. Shape parameters set it as for develop.mask.add. A mask \
                 holds at most five components and one brush.",
            )
            .param(mask_index_param())
            .param(ParamSpec::required(
                "kind",
                ParamKind::choice(&develop_settings::MaskShape::KINDS),
                "linear, radial, brush, luminance or colour.",
            ))
            .param(mode_param(
                "add, subtract or intersect; by default intersect for a range, else add.",
            )),
        ),
        when(app, editing),
        on_editor(editor, |editor, params| {
            use develop_settings::{MaskMode, MaskShape};
            let index = mask_index(editor, params)?;
            let mut masks = editor.edits.borrow().masks().to_vec();
            let shape = params
                .text("kind")
                .and_then(MaskShape::of_kind)
                .ok_or("an unknown kind")?;
            let shape = reshape(shape, params)?;
            let mode = params
                .text("mode")
                .and_then(MaskMode::of_name)
                .unwrap_or_else(|| crate::masks::default_mode(&shape));
            let mask = &mut masks[index];
            if !mask.add_component(mode, shape) {
                return Err(if shape.is_brush() && mask.has_brush() {
                    "a mask holds one brush".to_owned()
                } else {
                    format!(
                        "a mask holds at most {} components",
                        image_domain::MAX_PARTS + 1
                    )
                });
            }
            let added = mask.component_count() - 1;
            commit_masks(
                editor,
                &masks,
                &format!("Add {} Component", shape.label()),
                Some(index),
            );
            editor.select_mask_component(index, added);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.mask.component.set",
            "Set Component Mode",
            "Sets how a mask's component (the selected one by default) combines with \
             the components before it, as one undo step. The first component starts \
             the mask and has no mode.",
        )
        .param(mask_index_param())
        .param(component_param(
            "The component, 1 or later; by default the Masks tool's selected one.",
        ))
        .param(ParamSpec::required(
            "mode",
            ParamKind::choice(&["add", "subtract", "intersect"]),
            "add, subtract or intersect.",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            use develop_settings::MaskMode;
            let index = mask_index(editor, params)?;
            let mut masks = editor.edits.borrow().masks().to_vec();
            let component = component_index(editor, params, &masks[index], index)?;
            let mode = params
                .text("mode")
                .and_then(MaskMode::of_name)
                .ok_or("an unknown mode")?;
            let Some(slot) = component
                .checked_sub(1)
                .and_then(|slot| masks[index].components.get_mut(slot))
            else {
                return Err("the first component has no mode".to_owned());
            };
            if slot.mode == mode {
                return Ok(());
            }
            slot.mode = mode;
            commit_masks(editor, &masks, "Component Mode", Some(index));
            editor.select_mask_component(index, component);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.mask.component.remove",
            "Delete Mask Component",
            "Deletes a mask's component (the selected one by default) as one undo \
             step; deleting the first makes the next one the first. A mask keeps \
             its last component (delete the mask with develop.mask.remove).",
        )
        .param(mask_index_param())
        .param(component_param(
            "The component, 0 the first; by default the Masks tool's selected one.",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let index = mask_index(editor, params)?;
            let mut masks = editor.edits.borrow().masks().to_vec();
            let component = component_index(editor, params, &masks[index], index)?;
            if !masks[index].remove_component(component) {
                return Err("a mask keeps its last component".to_owned());
            }
            commit_masks(editor, &masks, "Delete Mask Component", Some(index));
            editor.select_mask_component(index, component.saturating_sub(1));
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.mask.pick",
            "Pick Mask Colour",
            "Sets a mask's colour range (the given component, else the selected one, \
             else the mask's first colour range) to the colour around x, y on the \
             photo (fractions of the as-shot frame), as one undo step. Without x \
             and y it arms the Masks tool's Pick: the next click on the photo picks \
             (armed false disarms it).",
        )
        .param(mask_index_param())
        .param(component_param("The colour range component."))
        .param(ParamSpec::optional(
            "x",
            mask_coordinate(),
            "Across the as-shot frame.",
        ))
        .param(ParamSpec::optional(
            "y",
            mask_coordinate(),
            "Down the as-shot frame.",
        ))
        .param(ParamSpec::optional(
            "armed",
            ParamKind::Bool,
            "Without x and y: arms (true, the default) or disarms Pick.",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let index = mask_index(editor, params)?;
            let component = match params.integer("component") {
                Some(component) => {
                    Some(usize::try_from(component).map_err(|_| "no such component".to_owned())?)
                }
                None => None,
            };
            match (params.number("x"), params.number("y")) {
                (Some(x), Some(y)) => editor.pick_mask_colour(index, component, (x, y)),
                (None, None) => {
                    if !editor.masking() {
                        return Err("Pick needs the Masks tool open; give x and y".to_owned());
                    }
                    let masks = editor.edits.borrow().masks().to_vec();
                    let selected = editor
                        .selected_component()
                        .filter(|(mask, _)| *mask == index)
                        .map(|(_, component)| component);
                    let component =
                        crate::masks::colour_component(&masks[index], component, selected)?;
                    editor.select_mask_component(index, component);
                    editor.arm_mask_pick(params.bool("armed").unwrap_or(true));
                    Ok(())
                }
                _ => Err("give both x and y".to_owned()),
            }
        }),
    );
}

/// The Colour Mixer's view and target adjustment tool (#249). Its sliders
/// are `develop.set`'s `color_mixer.*` and Calibration's `calibration.*`.
fn register_colour_mixer(registry: &Registry, app: &AppWindow, editor: &Rc<Editor>) {
    use crate::colour_mixer::{Channel, MixerView};

    registry.register(
        CommandSpec::new(
            "develop.color_mixer.view",
            "Colour Mixer View",
            "Shows one band's Hue, Saturation and Luminance in the Colour Mixer \
             (red … magenta, the swatch row), or one slider of every band (hue, \
             saturation, luminance: H, S and L). Showing a band ends the target tool.",
        )
        .param(ParamSpec::required(
            "view",
            ParamKind::Choice(MixerView::ids()),
            "A band or a channel.",
        )),
        when(app, in_develop),
        on_editor(editor, |editor, params| {
            let id = params.text("view").unwrap_or_default();
            let view = MixerView::from_id(id).ok_or_else(|| format!("unknown view {id}"))?;
            editor.set_mixer_view(view);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.color_mixer.target",
            "Colour Mixer Target Adjustment",
            "Arms (or disarms; toggles without `on`) the Colour Mixer's target tool: \
             a vertical drag on the photo changes the channel shown across the bands \
             (Saturation at first) for the colours under the pointer, as one step. \
             With x and y it makes that change without the pointer: `amount` slider \
             units at x, y (fractions of the as-shot frame), the nearer band fully.",
        )
        .param(ParamSpec::optional("on", ParamKind::Bool, "Armed or not."))
        .param(ParamSpec::optional(
            "channel",
            ParamKind::choice(&["hue", "saturation", "luminance"]),
            "What it changes; the shown channel by default.",
        ))
        .param(ParamSpec::optional(
            "x",
            ParamKind::Number { min: 0.0, max: 1.0 },
            "Across the as-shot frame.",
        ))
        .param(ParamSpec::optional(
            "y",
            ParamKind::Number { min: 0.0, max: 1.0 },
            "Down the as-shot frame.",
        ))
        .param(ParamSpec::optional(
            "amount",
            ParamKind::Number {
                min: -200.0,
                max: 200.0,
            },
            "With x and y: slider units (up is +).",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            if let Some(channel) = params.text("channel") {
                let channel = Channel::from_id(channel)
                    .ok_or_else(|| format!("unknown channel {channel}"))?;
                editor.mixer.borrow_mut().channel = channel;
            }
            if editor.edits.borrow().black_white_enabled() {
                return Err("the photo is black and white: the Colour Mixer is off".to_owned());
            }
            match (params.number("x"), params.number("y")) {
                (Some(x), Some(y)) => {
                    let channel = editor.mixer.borrow().channel;
                    let amount = params.number("amount").unwrap_or_default() as f32;
                    editor.mixer_target_adjust(channel, (x, y), amount)
                }
                (None, None) => {
                    let on = params.bool("on").unwrap_or(!editor.mixer_targeting());
                    editor.set_mixer_target(on);
                    Ok(())
                }
                _ => Err("give both x and y".to_owned()),
            }
        }),
    );
    let weak = Rc::downgrade(editor);
    registry.register(
        CommandSpec::new(
            "develop.color_mixer.target_cancel",
            "End Target Adjustment",
            "Disarms the Colour Mixer's target tool (Esc).",
        ),
        move || {
            weak.upgrade()
                .is_some_and(|editor| editor.mixer_targeting())
        },
        on_editor(editor, |editor, _| {
            editor.set_mixer_target(false);
            Ok(())
        }),
    );
}

/// Colour Grading's range view (#267). Its sliders are `develop.set`'s
/// `color_grading.*`.
fn register_colour_grading(registry: &Registry, app: &AppWindow, editor: &Rc<Editor>) {
    use crate::colour_grading::GradingView;

    registry.register(
        CommandSpec::new(
            "develop.color_grading.view",
            "Colour Grading Range",
            "Shows one range's Hue, Saturation and Luminance in Colour Grading \
             (shadows, midtones, highlights or global), above Blending and Balance.",
        )
        .param(ParamSpec::required(
            "view",
            ParamKind::Choice(GradingView::ids()),
            "A range.",
        )),
        when(app, in_develop),
        on_editor(editor, |editor, params| {
            let id = params.text("view").unwrap_or_default();
            let view = GradingView::from_id(id).ok_or_else(|| format!("unknown range {id}"))?;
            editor.set_grading_view(view);
            Ok(())
        }),
    );
}

/// Toggles a boolean of a mask (the selected one by default) as one step.
fn toggle_mask(
    editor: &Editor,
    params: &Params,
    flip: impl Fn(&mut develop_settings::Mask) -> &'static str,
) -> Result<(), String> {
    let index = mask_index(editor, params)?;
    let mut masks = editor.edits.borrow().masks().to_vec();
    let label = flip(&mut masks[index]);
    commit_masks(editor, &masks, label, Some(index));
    Ok(())
}

/// The Masks tool (#198, step 2): opening and closing it, selecting and
/// drawing, the tint, and the list's actions.
fn register_mask_tool(registry: &Registry, app: &AppWindow, editor: &Rc<Editor>) {
    registry.register(
        CommandSpec::new(
            "develop.mask.toggle",
            "Masks",
            "Opens the Masks tool on the open photo (M), or closes it keeping its \
             masks. The side panel becomes the masks' list and the selected mask's \
             sliders; the photo shows every mask's pin and the selected mask's lines \
             and handles.",
        )
        .menu("Photo"),
        when(app, editing),
        on_editor(editor, |editor, _| {
            if !editor.finish_masks() {
                editor.open_masks();
            }
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.mask.done",
            "Done Masking",
            "Closes the Masks tool; each change it made is already its own undo step.",
        ),
        when(app, masking),
        on_editor(editor, |editor, _| {
            editor.finish_masks();
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.mask.cancel",
            "Cancel Masks",
            "Closes the Masks tool, undoing every step it made (Esc).",
        ),
        when(app, masking),
        on_editor(editor, |editor, _| {
            editor.cancel_masks();
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.mask.disarm",
            "Stop Drawing Mask",
            "Leaves the Masks tool's drawing mode (Esc, before Cancel).",
        ),
        when(app, |app| {
            masking(app) && !app.global::<MaskState>().get_armed().is_empty()
        }),
        on_editor(editor, |editor, _| {
            editor.arm_mask(None);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.mask.draw",
            "Draw Mask",
            "Arms the Masks tool's drawing mode: the next drag on the photo draws a \
             linear (L) or radial (E) gradient; again, or none, disarms. A click with \
             radial armed places a default circle. The brush (K) stays armed: each \
             drag paints a stroke on the selected brush mask, or a new one.",
        )
        .param(ParamSpec::required(
            "kind",
            ParamKind::choice(&["linear", "radial", "brush", "none"]),
            "linear, radial, brush or none.",
        )),
        when(app, masking),
        on_editor(editor, |editor, params| {
            let kind = match params.text("kind") {
                Some("linear") => Some(develop_pyramid::MaskKind::Linear),
                Some("radial") => Some(develop_pyramid::MaskKind::Radial),
                Some("brush") => Some(develop_pyramid::MaskKind::Brush),
                _ => None,
            };
            let armed = editor
                .masks
                .borrow()
                .as_ref()
                .and_then(|session| session.armed());
            let full = editor.edits.borrow().masks().len() >= image_domain::MAX_MASKS;
            // A full photo's brush still paints on its brush masks.
            if kind.is_some_and(|kind| kind != develop_pyramid::MaskKind::Brush) && full {
                return Err(format!(
                    "a photo holds at most {} masks",
                    image_domain::MAX_MASKS
                ));
            }
            editor.arm_mask(if armed == kind { None } else { kind });
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.mask.brush",
            "Brush Settings",
            "Sets the brush's size, feather, flow or erasing for the next strokes \
             (the tool's, not a mask's). factor scales the size, as - (0.8) and + \
             (1.25) do.",
        )
        .param(ParamSpec::optional(
            "radius",
            brush_radius(),
            "The radius, a fraction of the as-shot long side.",
        ))
        .param(ParamSpec::optional(
            "factor",
            ParamKind::Number {
                min: 0.01,
                max: 100.0,
            },
            "Scales the radius.",
        ))
        .param(ParamSpec::optional(
            "feather",
            percent(),
            "The softened outer share of the radius, in %.",
        ))
        .param(ParamSpec::optional(
            "flow",
            percent(),
            "How much one stroke adds (or erases), in %.",
        ))
        .param(ParamSpec::optional(
            "erase",
            ParamKind::Bool,
            "Takes away from the mask instead.",
        )),
        when(app, masking),
        on_editor(editor, |editor, params| {
            let Some(brush) = editor
                .masks
                .borrow()
                .as_ref()
                .map(crate::masks::MaskSession::brush)
            else {
                return Ok(());
            };
            let number = |name| params.number(name).map(|value| value as f32);
            let radius = number("radius").unwrap_or(brush.radius) * number("factor").unwrap_or(1.0);
            editor.set_mask_brush(brush.with(
                radius,
                number("feather").unwrap_or(brush.feather),
                number("flow").unwrap_or(brush.flow),
                params.bool("erase").unwrap_or(brush.erase),
            ));
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.mask.erase",
            "Erase",
            "Toggles the brush between painting and erasing (X).",
        ),
        when(app, masking),
        on_editor(editor, |editor, _| {
            let brush = editor
                .masks
                .borrow()
                .as_ref()
                .map(crate::masks::MaskSession::brush);
            if let Some(brush) = brush {
                editor.set_mask_brush(brush.with(
                    brush.radius,
                    brush.feather,
                    brush.flow,
                    !brush.erase,
                ));
            }
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.mask.select",
            "Select Mask",
            "Selects a mask in the Masks tool, showing its lines and handles and its \
             sliders; without an index, none. With a component, selects that \
             component of the mask (the selected one without an index): its \
             sliders show, and a shape's handles.",
        )
        .param(ParamSpec::optional(
            "index",
            ParamKind::Integer {
                min: 0,
                max: image_domain::MAX_MASKS as i64 - 1,
            },
            "The mask, in application order (0 first).",
        ))
        .param(component_param("The component, 0 the first.")),
        when(app, masking),
        on_editor(editor, |editor, params| {
            let count = editor.edits.borrow().masks().len();
            if params.integer("component").is_some() {
                let index = mask_index(editor, params)?;
                let masks = editor.edits.borrow().masks().to_vec();
                let component = component_index(editor, params, &masks[index], index)?;
                editor.select_mask_component(index, component);
                return Ok(());
            }
            let index = match params.integer("index") {
                Some(index) => Some(
                    usize::try_from(index)
                        .ok()
                        .filter(|&index| index < count)
                        .ok_or_else(|| format!("no mask {index} of {count}"))?,
                ),
                None => None,
            };
            editor.select_mask(index);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.mask.invert",
            "Invert Mask",
            "Swaps a mask's inside and outside (I), as one undo step.",
        )
        .param(mask_index_param()),
        when(app, editing),
        on_editor(editor, |editor, params| {
            toggle_mask(editor, params, |mask| {
                mask.invert = !mask.invert;
                "Invert Mask"
            })
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.mask.visible",
            "Hide or Show Mask",
            "Hides a mask, keeping it, or shows it again (H), as one undo step.",
        )
        .param(mask_index_param()),
        when(app, editing),
        on_editor(editor, |editor, params| {
            toggle_mask(editor, params, |mask| {
                mask.visible = !mask.visible;
                if mask.visible {
                    "Show Mask"
                } else {
                    "Hide Mask"
                }
            })
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.mask.duplicate",
            "Duplicate Mask",
            "Copies a mask, its shape and edits, after the last as one undo step.",
        )
        .param(mask_index_param()),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let index = mask_index(editor, params)?;
            let mut masks = editor.edits.borrow().masks().to_vec();
            if masks.len() >= image_domain::MAX_MASKS {
                return Err(format!(
                    "a photo holds at most {} masks",
                    image_domain::MAX_MASKS
                ));
            }
            let mut copy = masks[index].clone();
            copy.name = format!("{} copy", copy.name);
            masks.push(copy.sanitized());
            let added = masks.len() - 1;
            commit_masks(editor, &masks, "Duplicate Mask", Some(added));
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.mask.reset_edits",
            "Reset Mask Edits",
            "Sets a mask's amount and edits back to their defaults, keeping its \
             shape, as one undo step.",
        )
        .param(mask_index_param()),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let index = mask_index(editor, params)?;
            let mut masks = editor.edits.borrow().masks().to_vec();
            let mask = &mut masks[index];
            mask.amount = develop_settings::Mask::FULL_AMOUNT;
            mask.edits = develop_settings::MaskEdits::default();
            commit_masks(editor, &masks, "Reset Mask Edits", Some(index));
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.mask.reset",
            "Reset Masks",
            "Deletes every mask of the open photo as one undo step; the other \
             settings are kept.",
        )
        .menu("Photo"),
        when(app, |app| {
            editing(app) && app.global::<MaskState>().get_has_masks()
        }),
        on_editor(editor, |editor, _| {
            editor.finish_crop();
            let change = editor.edits.borrow_mut().reset_masks();
            editor.apply(Ok(change));
            editor.masks_replaced(None);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.mask.overlay",
            "Mask Overlay",
            "Tints the Masks tool's selected mask over the photo (display only, never \
             exported): enabled keeps it on, as O does, for this session; held shows \
             it while Option (Alt) is held or a mask slider is Option-dragged. \
             Without parameters, toggles enabled.",
        )
        .param(ParamSpec::optional(
            "enabled",
            ParamKind::Bool,
            "Kept on (O).",
        ))
        .param(ParamSpec::optional(
            "held",
            ParamKind::Bool,
            "Shown while held.",
        )),
        when(app, masking),
        on_editor(editor, |editor, params| {
            if let Some(held) = params.bool("held") {
                editor.set_mask_held(held);
                if params.bool("enabled").is_none() {
                    return Ok(());
                }
            }
            editor.set_mask_overlay_kept(params.bool("enabled"));
            Ok(())
        }),
    );
}

pub fn crop_preset_choices(saved: &[CustomAspect]) -> ParamKind {
    ParamKind::Choice(
        AspectPreset::ALL
            .iter()
            .map(|preset| preset.label())
            .chain(saved.iter().map(|aspect| aspect.label()))
            .collect(),
    )
}

fn register_view(registry: &Registry, app: &AppWindow, editor: &Rc<Editor>) {
    registry.register(
        CommandSpec::new(
            "view.zoom",
            "Zoom",
            "Fits the photo (the active side while comparing), or shows it at 1:2 or \
             100 %.",
        )
        .menu("View")
        .param(ParamSpec::required(
            "preset",
            ParamKind::choice(&["fit", "half", "full"]),
            "Zoom preset.",
        )),
        when(app, in_stage),
        on_app(app, |app, params| {
            let preset = params.text("preset").unwrap_or("fit");
            app.global::<DevelopInput>().invoke_preset(preset.into());
        }),
    );
    registry.register(
        CommandSpec::new(
            "view.toggle_zoom",
            "Toggle Fit / 100%",
            "Zooms to the last zoom used (100 % at first) at the pointer (or \
             the centre), or back to Fit.",
        )
        .menu("View"),
        when(app, in_stage),
        on_app(app, |app, _| {
            app.global::<DevelopInput>().invoke_toggle_zoom();
        }),
    );
    registry.register(
        CommandSpec::new(
            "view.detail_preview",
            "Sharpening Preview",
            "Shows the open photo's sharpening edge mask or detail in greys \
             instead of the photo (as Alt/Option-dragging a Sharpening slider \
             does), or its vignetting correction's falloff or post-crop \
             vignette's mask (as Alt/Option-dragging one of their sliders \
             does), or what Noise Reduction ▸ Luminance smooths, or the photo \
             again.",
        )
        .menu("View")
        .param(ParamSpec::required(
            "mode",
            ParamKind::choice(&crate::develop::ViewPreview::NAMES),
            "off, mask (where Masking lets sharpening through), detail \
             (the sharpening added, around mid grey), falloff (Lens ▸ \
             Vignetting Correction's gain, white where it gains most; process \
             10), vignette (Effects ▸ Post-Crop Vignette's mask, white where \
             it is full) or noise (Detail ▸ Noise Reduction ▸ Luminance, white \
             where it smooths; process 17).",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let name = params.text("mode").unwrap_or("off");
            let preview = crate::develop::parse_detail_preview(name)
                .ok_or_else(|| format!("unknown mode {name}"))?;
            editor.set_detail_preview(preview);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "view.clipping",
            "Show Clipping",
            "Shows blown highlights in red and crushed shadows in blue over the \
             open photo (J), striped in the clipping channels' colour where only \
             some clip; or one side, as a click on a histogram triangle does. A \
             view mode: never part of the edits or an export (#144).",
        )
        .menu("View")
        .param(ParamSpec::optional(
            "shown",
            ParamKind::Bool,
            "Shown; toggles without it (off if any of the sides shows).",
        ))
        .param(ParamSpec::optional(
            "side",
            ParamKind::choice(&["both", "highlights", "shadows"]),
            "Which side: both (the default), highlights or shadows.",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            use crate::develop::histogram;
            let name = params.text("side").unwrap_or("both");
            let side = histogram::parse_side(name).ok_or_else(|| format!("unknown side {name}"))?;
            let current = editor.develop.clipping();
            let next = match params.bool("shown") {
                Some(shown) => histogram::switched(current, side, shown),
                None => histogram::toggled(current, side),
            };
            editor.develop.set_clipping(next);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "view.before",
            "Before / After",
            "Toggles the open photo's as-shot \"before\" look (Y).",
        )
        .menu("View"),
        when(app, editing),
        on_editor(editor, |editor, _| {
            editor.toggle_before();
            Ok(())
        }),
    );
}
