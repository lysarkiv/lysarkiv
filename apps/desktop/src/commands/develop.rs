//! Develop commands: settings, white balance, black & white, photo history, the crop tool,
//! zoom and Before/After. Registered with the edit callbacks, so the
//! develop-only headless checks have them too.

use std::rc::{Rc, Weak};

use develop_pyramid::{AspectPreset, CustomAspect};
use develop_settings::{BlackWhiteFilter, CONTROLS, WhiteBalanceMode};
use image_domain::Geometry;
use serde_json::Value;
use slint::ComponentHandle;

use super::{CommandSpec, ParamKind, ParamSpec, Params, Registry};
use crate::edits::Change;
use crate::{
    AppWindow, CompareState, CropState, CullState, DevelopInput, Editor, GuidesState, LibraryState,
    RulerState, WhiteBalanceState,
};

/// A predicate over the window, false once it is gone.
fn when(
    app: &AppWindow,
    predicate: impl Fn(&AppWindow) -> bool + 'static,
) -> impl Fn() -> bool + 'static {
    let ui = app.as_weak();
    move || ui.upgrade().is_some_and(|app| predicate(&app))
}

/// The stage shows photos: Develop, or two compared in the Library.
fn in_stage(app: &AppWindow) -> bool {
    !app.global::<LibraryState>().get_active()
}

/// Develop is showing (not the grid, nor a comparison, #106).
fn in_develop(app: &AppWindow) -> bool {
    in_stage(app) && !app.global::<CompareState>().get_active()
}

/// Develop is showing a photo whose controls are live.
fn editing(app: &AppWindow) -> bool {
    in_develop(app) && app.get_controls_enabled()
}

fn cropping(app: &AppWindow) -> bool {
    app.global::<CropState>().get_active()
}

/// Runs `action` on the editor while it exists.
fn on_editor(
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
fn on_app(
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
        .menu("Settings")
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
    register_view(registry, app, editor);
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
fn set_controls(editor: &Editor, params: &Params) -> Result<(), String> {
    let values: Vec<(&str, f64)> = params.numbers().collect();
    if values.is_empty() {
        return Err("no control given".to_owned());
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

/// `crop.preset`'s values: the built-in presets, then the saved ratios
/// (#100), as their buttons are labelled.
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
            "Zooms to 100 % at the pointer (or the centre), or back to Fit.",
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
             does), or the photo again.",
        )
        .menu("View")
        .param(ParamSpec::required(
            "mode",
            ParamKind::choice(&["off", "mask", "detail"]),
            "off, mask (where Masking lets sharpening through) or detail \
             (the sharpening added, around mid grey).",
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
        .menu("Settings"),
        when(app, editing),
        on_editor(editor, |editor, _| {
            editor.toggle_before();
            Ok(())
        }),
    );
}
