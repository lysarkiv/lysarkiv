//! The command registry (#32): every user action as a command with a
//! stable id, typed JSON parameters, a label, its menu, its shortcuts and
//! an enabled state.
//!
//! The native menus (`Commands.run` in `ui/app-window.slint`), the
//! keyboard shortcuts (`Commands.key`, resolved through [`KEYMAP`]) and
//! the loopback control channel all dispatch through one [`Registry`].
//! Widgets (sliders, buttons, tiles) keep their own callbacks; where a
//! widget and a command do the same thing they call the same Rust
//! function. Undo stays in the catalog operation layer: the commands only
//! call into the edit and Library controllers.
//!
//! To add an action: register a command in the group it belongs to
//! ([`develop`], [`library`] or [`output`]), add its keys to [`KEYMAP`],
//! and give a menu item `activated => { Commands.run("id", "{...}"); }`
//! with `enabled: Commands.is-enabled("id")`. Do not wire menus or keys
//! to other callbacks.

pub mod collections;
pub mod develop;
pub(crate) mod film;
pub mod folders;
mod import;
pub mod keywords;
pub mod library;
pub mod lightroom;
pub mod output;
mod photo;
pub mod previews;
mod registry;
pub mod relink;
mod remove;
mod sidecars;
mod stacks;
mod tone_curve;
pub(crate) mod versions;

use std::rc::Rc;

use slint::ComponentHandle;

pub use registry::{
    CommandError, CommandSpec, KeyBinding, ParamKind, ParamSpec, Params, Registry, Shift,
};

use crate::{AppWindow, Commands, CropState, MaskState, SpotState};

/// Catalog mutations pause during the import's single write transaction.
/// Navigation, view controls and cancellation stay available.
fn writes_catalog(id: &str) -> bool {
    if id.ends_with(".cancel") || id.ends_with("_cancel") {
        return false;
    }
    id.starts_with("develop.")
        || id.starts_with("crop.")
        || id.starts_with("cull.") && id != "cull.auto_advance"
        || id.starts_with("library.keyword.") && id != "library.keyword.filter"
        || id.starts_with("library.collection.")
            && !matches!(id, "library.collection.target" | "library.collection.pick")
        || id.starts_with("library.versions.")
            && !matches!(id, "library.versions.open" | "library.versions.compare")
        || matches!(
            id,
            "edit.undo"
                | "edit.redo"
                | "library.undo"
                | "library.redo"
                | "info.edit"
                | "info.set"
                | "compare.pick"
                | "settings.paste"
                | "settings.sync"
                | "library.stack.delete"
                | "library.photos.remove"
                | "library.folder.add"
                | "library.folder.sync"
                | "library.folder.remove"
                | "library.volume.rename"
                | "library.volume.identify"
                | "library.relink.confirm"
                | "library.import.start"
                | "library.sidecars.merge_conflicts"
        )
}

const fn key(
    scope: &'static str,
    key: &'static str,
    command: &'static str,
    params: &'static str,
) -> KeyBinding {
    KeyBinding {
        scope,
        key,
        shift: Shift::Ignored,
        command,
        params,
    }
}

/// A key whose Shift state is passed as the boolean parameter `shift`.
const fn shifted(
    scope: &'static str,
    key: &'static str,
    shift: &'static str,
    command: &'static str,
    params: &'static str,
) -> KeyBinding {
    KeyBinding {
        scope,
        key,
        shift: Shift::Param(shift),
        command,
        params,
    }
}

/// A key that only fires with Shift held. List it before the same key
/// without Shift, which would take it too.
const fn with_shift(
    scope: &'static str,
    key: &'static str,
    command: &'static str,
    params: &'static str,
) -> KeyBinding {
    KeyBinding {
        scope,
        key,
        shift: Shift::Held,
        command,
        params,
    }
}

/// The culling keys, the same in the grid, Compare, Survey, the Loupe and Develop: P, X and U flag,
/// 0-5 rate, 6-9 toggle a colour label; Shift advances afterwards.
macro_rules! culling_keys {
    ($scope:literal) => {
        [
            shifted($scope, "P", "advance", "cull.flag", r#"{"flag":"pick"}"#),
            shifted($scope, "X", "advance", "cull.flag", r#"{"flag":"reject"}"#),
            shifted($scope, "U", "advance", "cull.flag", r#"{"flag":"none"}"#),
            shifted($scope, "0", "advance", "cull.rate", r#"{"stars":0}"#),
            shifted($scope, "1", "advance", "cull.rate", r#"{"stars":1}"#),
            shifted($scope, "2", "advance", "cull.rate", r#"{"stars":2}"#),
            shifted($scope, "3", "advance", "cull.rate", r#"{"stars":3}"#),
            shifted($scope, "4", "advance", "cull.rate", r#"{"stars":4}"#),
            shifted($scope, "5", "advance", "cull.rate", r#"{"stars":5}"#),
            shifted($scope, "6", "advance", "cull.label", r#"{"label":"red"}"#),
            shifted(
                $scope,
                "7",
                "advance",
                "cull.label",
                r#"{"label":"yellow"}"#,
            ),
            shifted($scope, "8", "advance", "cull.label", r#"{"label":"green"}"#),
            shifted($scope, "9", "advance", "cull.label", r#"{"label":"blue"}"#),
        ]
    };
}

const LIBRARY_CULLING: [KeyBinding; 13] = culling_keys!("library");
const COMPARE_CULLING: [KeyBinding; 13] = culling_keys!("compare");
const SURVEY_CULLING: [KeyBinding; 13] = culling_keys!("survey");
const LOUPE_CULLING: [KeyBinding; 13] = culling_keys!("loupe");
const DEVELOP_CULLING: [KeyBinding; 13] = culling_keys!("develop");

const fn concat<const N: usize>(parts: [&[KeyBinding]; 14]) -> [KeyBinding; N] {
    let mut out = [key("", "", "", ""); N];
    let (mut part, mut at) = (0, 0);
    while part < parts.len() {
        let mut index = 0;
        while index < parts[part].len() {
            out[at] = parts[part][index];
            at += 1;
            index += 1;
        }
        part += 1;
    }
    assert!(at == N, "KEYMAP length");
    out
}

/// Keys in the grid, without Cmd/Ctrl/Alt. G, C, N, E and D switch
/// between the grid, Compare, Survey, the Loupe and Develop. Space and
/// Return open the Loupe (#190), and Return closes it again; D opens Develop
/// (double-clicking a tile does too).
const LIBRARY_KEYS: &[KeyBinding] = &[
    key("library", "Escape", "library.collapse", ""),
    key("library", "C", "library.compare", ""),
    key("library", "N", "library.survey", ""),
    key("library", "D", "view.develop", ""),
    // Info (#191); a plain letter, so no Alt on a Danish layout.
    key("library", "I", "view.info", ""),
    key("library", "E", "view.loupe", ""),
    key("library", "Space", "view.loupe", ""),
    key("library", "Return", "view.loupe", ""),
    with_shift("library", "Tab", "view.toggle_panels", ""),
    key("library", "Backtab", "view.toggle_panels", ""),
    // The Archive sidebar (#227, #228).
    key("library", "Tab", "library.sidebar", ""),
    // B toggles the photos in the target collection (#228); Shift-B moves
    // on afterwards.
    shifted("library", "B", "advance", "library.collection.toggle", ""),
    // S opens or closes the current photo's stack of versions (#320).
    key("library", "S", "library.stack.toggle", ""),
    // With a collection as the source: removes the selection from it.
    key("library", "Delete", "library.collection.remove", ""),
    key("library", "Backspace", "library.collection.remove", ""),
    // An open stack's selected cells: deletes those versions (#320).
    key("library", "Delete", "library.stack.delete", ""),
    key("library", "Backspace", "library.stack.delete", ""),
    // Otherwise: Remove Photo… (#316), which asks first.
    key("library", "Delete", "library.photos.remove", ""),
    key("library", "Backspace", "library.photos.remove", ""),
    shifted(
        "library",
        "Left",
        "extend",
        "library.move",
        r#"{"to":"left"}"#,
    ),
    shifted(
        "library",
        "Right",
        "extend",
        "library.move",
        r#"{"to":"right"}"#,
    ),
    shifted("library", "Up", "extend", "library.move", r#"{"to":"up"}"#),
    shifted(
        "library",
        "Down",
        "extend",
        "library.move",
        r#"{"to":"down"}"#,
    ),
    shifted(
        "library",
        "Home",
        "extend",
        "library.move",
        r#"{"to":"home"}"#,
    ),
    shifted(
        "library",
        "End",
        "extend",
        "library.move",
        r#"{"to":"end"}"#,
    ),
    shifted(
        "library",
        "PageUp",
        "extend",
        "library.move",
        r#"{"to":"page_up"}"#,
    ),
    shifted(
        "library",
        "PageDown",
        "extend",
        "library.move",
        r#"{"to":"page_down"}"#,
    ),
];

/// Keys while the crop tool is open, which takes every key.
const CROP_KEYS: &[KeyBinding] = &[
    key("crop", "Return", "crop.done", ""),
    key("crop", "R", "crop.done", ""),
    key("crop", "Escape", "crop.ruler_cancel", ""),
    key("crop", "Escape", "crop.guided_cancel", ""),
    key("crop", "Escape", "crop.cancel", ""),
    key("crop", "X", "crop.swap", ""),
    key("crop", "O", "crop.overlay", ""),
    key("crop", "L", "crop.ruler", ""),
    key("crop", "G", "crop.guided", ""),
    key("crop", "Backspace", "crop.guide_delete", ""),
    key("crop", "Delete", "crop.guide_delete", ""),
    key("crop", ",", "crop.rotate", r#"{"clockwise":false}"#),
    key("crop", ".", "crop.rotate", r#"{"clockwise":true}"#),
    // Q swaps to the spot tool (#131), keeping the crop; M to the Masks
    // tool (#198).
    key("crop", "Q", "develop.spot.toggle", ""),
    key("crop", "M", "develop.mask.toggle", ""),
    key("crop", "Z", "view.toggle_zoom", ""),
    key("crop", "F", "view.zoom", r#"{"preset":"fit"}"#),
    // The tool lives in the side panel (#177), which Tab still hides.
    with_shift("crop", "Tab", "view.toggle_panels", ""),
    key("crop", "Tab", "view.side_panel", ""),
];

/// Keys while the spot tool is open (#131), which takes every key. `[`
/// and `]` need Alt on a Danish layout, so `-` and `+` (or `=`) resize.
const SPOT_KEYS: &[KeyBinding] = &[
    key("spot", "Return", "develop.spot.done", ""),
    key("spot", "Q", "develop.spot.done", ""),
    key("spot", "Escape", "develop.spot.cancel", ""),
    key("spot", "Backspace", "develop.spot.remove", ""),
    key("spot", "Delete", "develop.spot.remove", ""),
    key("spot", "-", "develop.spot.resize", r#"{"factor":0.8}"#),
    key("spot", "+", "develop.spot.resize", r#"{"factor":1.25}"#),
    key("spot", "=", "develop.spot.resize", r#"{"factor":1.25}"#),
    key("spot", "[", "develop.spot.resize", r#"{"factor":0.8}"#),
    key("spot", "]", "develop.spot.resize", r#"{"factor":1.25}"#),
    key("spot", "H", "develop.spot.set", r#"{"mode":"heal"}"#),
    key("spot", "C", "develop.spot.set", r#"{"mode":"clone"}"#),
    key("spot", "A", "develop.spot.visualise", ""),
    // R swaps to the crop tool, keeping the spots; M to the Masks tool.
    key("spot", "R", "crop.toggle", ""),
    key("spot", "M", "develop.mask.toggle", ""),
    key("spot", "Z", "view.toggle_zoom", ""),
    key("spot", "F", "view.zoom", r#"{"preset":"fit"}"#),
];

/// Keys while the Masks tool is open (#198), which takes every key. Esc
/// leaves the drawing mode before it cancels.
const MASK_KEYS: &[KeyBinding] = &[
    key("mask", "Return", "develop.mask.done", ""),
    key("mask", "M", "develop.mask.done", ""),
    key("mask", "Escape", "develop.mask.preset.close", ""),
    key("mask", "Escape", "develop.mask.disarm", ""),
    key("mask", "Escape", "develop.mask.cancel", ""),
    key("mask", "L", "develop.mask.draw", r#"{"kind":"linear"}"#),
    key("mask", "E", "develop.mask.draw", r#"{"kind":"radial"}"#),
    // The brush (step 5): K paints, X erases, and `-` and `+` (or `=`)
    // size it, as in the spot tool.
    key("mask", "K", "develop.mask.draw", r#"{"kind":"brush"}"#),
    key("mask", "X", "develop.mask.erase", ""),
    key("mask", "-", "develop.mask.brush", r#"{"factor":0.8}"#),
    key("mask", "+", "develop.mask.brush", r#"{"factor":1.25}"#),
    key("mask", "=", "develop.mask.brush", r#"{"factor":1.25}"#),
    key("mask", "I", "develop.mask.invert", ""),
    key("mask", "H", "develop.mask.visible", ""),
    key("mask", "O", "develop.mask.overlay", ""),
    key("mask", "Backspace", "develop.mask.remove", ""),
    key("mask", "Delete", "develop.mask.remove", ""),
    // R and Q swap to the crop and spot tools, keeping the masks.
    key("mask", "R", "crop.toggle", ""),
    key("mask", "Q", "develop.spot.toggle", ""),
    key("mask", "Z", "view.toggle_zoom", ""),
    key("mask", "F", "view.zoom", r#"{"preset":"fit"}"#),
    // The tool lives in the side panel, which Tab still hides.
    with_shift("mask", "Tab", "view.toggle_panels", ""),
    key("mask", "Tab", "view.side_panel", ""),
];

/// Keys while comparing two photos in the grid (#57, #106), in
/// priority order (the culling keys come last). Shift+Left/Right pick the
/// active side; Left/Right bring in another candidate.
const COMPARE_KEYS: &[KeyBinding] = &[
    with_shift("compare", "Left", "compare.switch", r#"{"side":"left"}"#),
    with_shift("compare", "Right", "compare.switch", r#"{"side":"right"}"#),
    key("compare", "Left", "compare.candidate", r#"{"delta":-1}"#),
    key("compare", "Right", "compare.candidate", r#"{"delta":1}"#),
    key("compare", "S", "compare.swap", ""),
    key("compare", "L", "compare.link", ""),
    key("compare", "Return", "compare.pick", ""),
    key("compare", "D", "compare.develop", ""),
    key("compare", "E", "view.loupe", ""),
    key("compare", "Escape", "compare.end", ""),
    key("compare", "G", "compare.end", ""),
    key("compare", "C", "compare.end", ""),
    key("compare", "Z", "view.toggle_zoom", ""),
    key("compare", "F", "view.zoom", r#"{"preset":"fit"}"#),
    with_shift("compare", "Tab", "view.toggle_panels", ""),
    key("compare", "Tab", "compare.switch", ""),
    key("compare", "Backtab", "view.toggle_panels", ""),
    // B toggles the photos in the target collection (#228); Shift-B moves
    // on afterwards.
    shifted("compare", "B", "advance", "library.collection.toggle", ""),
];

/// Keys while surveying the selection (#132), in priority order (the
/// culling keys come last). `/` removes the active photo from the survey,
/// as in Lightroom; it needs no Alt on a Danish layout (Shift+7), and
/// Backspace and Delete do the same.
const SURVEY_KEYS: &[KeyBinding] = &[
    key("survey", "Left", "survey.move", r#"{"to":"left"}"#),
    key("survey", "Right", "survey.move", r#"{"to":"right"}"#),
    key("survey", "Up", "survey.move", r#"{"to":"up"}"#),
    key("survey", "Down", "survey.move", r#"{"to":"down"}"#),
    key("survey", "Home", "survey.move", r#"{"to":"home"}"#),
    key("survey", "End", "survey.move", r#"{"to":"end"}"#),
    key("survey", "/", "survey.remove", ""),
    key("survey", "Backspace", "survey.remove", ""),
    key("survey", "Delete", "survey.remove", ""),
    key("survey", "D", "survey.develop", ""),
    key("survey", "E", "view.loupe", ""),
    key("survey", "Escape", "survey.end", ""),
    key("survey", "G", "survey.end", ""),
    key("survey", "N", "survey.end", ""),
    with_shift("survey", "Tab", "view.toggle_panels", ""),
    key("survey", "Backtab", "view.toggle_panels", ""),
    // B toggles the photos in the target collection (#228); Shift-B moves
    // on afterwards.
    shifted("survey", "B", "advance", "library.collection.toggle", ""),
];

/// Keys in the Loupe (#190), in priority order (the culling keys come
/// last): stepping, zoom and switching views, and nothing that edits
/// without asking.
/// Space toggles the zoom like Z (#196); Return, Escape and G return to
/// the grid.
const LOUPE_KEYS: &[KeyBinding] = &[
    key("loupe", "Left", "nav.step", r#"{"delta":-1}"#),
    key("loupe", "Right", "nav.step", r#"{"delta":1}"#),
    key("loupe", "Z", "view.toggle_zoom", ""),
    key("loupe", "Space", "view.toggle_zoom", ""),
    key("loupe", "F", "view.zoom", r#"{"preset":"fit"}"#),
    key("loupe", "D", "view.develop", ""),
    key("loupe", "C", "library.compare", ""),
    key("loupe", "N", "library.survey", ""),
    key("loupe", "Return", "view.grid", ""),
    key("loupe", "Escape", "view.grid", ""),
    key("loupe", "G", "view.grid", ""),
    with_shift("loupe", "Tab", "view.toggle_panels", ""),
    key("loupe", "Tab", "view.side_panel", ""),
    // The Loupe's side panel is its Info panel: Shift-I toggles it (I in
    // the grid); I cycles the info overlay, Off, Info 1 and Info 2 (#317).
    with_shift("loupe", "I", "view.info", ""),
    key("loupe", "I", "view.info_overlay", ""),
    key("loupe", "Backtab", "view.toggle_panels", ""),
    // B toggles the photos in the target collection (#228); Shift-B moves
    // on afterwards.
    shifted("loupe", "B", "advance", "library.collection.toggle", ""),
    // Remove Photo… (#316), which asks first.
    key("loupe", "Delete", "library.photos.remove", ""),
    key("loupe", "Backspace", "library.photos.remove", ""),
];

/// Keys in Develop, in priority order (the culling keys come last): the
/// first enabled command bound to a key takes it. Tab and Shift+Tab only
/// reach the keymap while the photo, not a control, has keyboard focus.
const DEVELOP_KEYS: &[KeyBinding] = &[
    key("develop", "R", "crop.toggle", ""),
    key("develop", "Q", "develop.spot.toggle", ""),
    key("develop", "M", "develop.mask.toggle", ""),
    // L (for looks; P is Pick) jumps to the Presets section (#188).
    // To change it, change it here and in the section's hint
    // (ui/presets.slint).
    key("develop", "L", "develop.preset.focus", ""),
    key("develop", "Escape", "develop.color_mixer.target_cancel", ""),
    key("develop", "Escape", "develop.cancel_white_balance_pick", ""),
    key("develop", "Escape", "develop.tone_curve.target_cancel", ""),
    key("develop", "Escape", "develop.film.preview_cancel", ""),
    key("develop", "W", "develop.pick_white_balance", ""),
    key("develop", "Left", "nav.step", r#"{"delta":-1}"#),
    key("develop", "Right", "nav.step", r#"{"delta":1}"#),
    key("develop", "Z", "view.toggle_zoom", ""),
    key("develop", "J", "view.clipping", ""),
    // O, not L: L is the Presets panel's (#188).
    key("develop", "O", "view.reference", ""),
    key("develop", "F", "view.zoom", r#"{"preset":"fit"}"#),
    key("develop", "Y", "view.before", ""),
    key("develop", "\\", "view.before", ""),
    key("develop", ",", "crop.rotate", r#"{"clockwise":false}"#),
    key("develop", ".", "crop.rotate", r#"{"clockwise":true}"#),
    key("develop", "C", "library.compare", ""),
    key("develop", "E", "view.loupe", ""),
    // I cycles the info overlay as in the Loupe (#317); Develop has no
    // Info panel for Shift-I.
    key("develop", "I", "view.info_overlay", ""),
    with_shift("develop", "Tab", "view.toggle_panels", ""),
    key("develop", "Tab", "view.side_panel", ""),
    key("develop", "Backtab", "view.toggle_panels", ""),
    key("develop", "Escape", "view.grid", ""),
    key("develop", "G", "view.grid", ""),
    // B toggles the photos in the target collection (#228); Shift-B moves
    // on afterwards.
    shifted("develop", "B", "advance", "library.collection.toggle", ""),
];

/// Menu key equivalents, exactly as each item's `@keys(...)` in
/// `ui/app-window.slint` (the native menu handles them). Listed for
/// introspection, and checked against the menu by a test.
const MENU_KEYS: &[KeyBinding] = &[
    key("menu", "Control + \",\"", "app.settings", ""),
    key("menu", "Control + \"q\"", "app.quit", ""),
    key("menu", "Control + Shift + I", "library.import.open", ""),
    key("menu", "Control + Alt + LeftArrow", "library.back", ""),
    key("menu", "Control + Alt + RightArrow", "library.forward", ""),
    key("menu", "Control + N", "library.collection.new", ""),
    key("menu", "Control + K", "library.keyword.assign", ""),
    key("menu", "Control + Shift + E", "export.open", ""),
    key("menu", "Control + Z", "edit.undo", ""),
    key("menu", "Control + Shift + Z", "edit.redo", ""),
    key("menu", "Control + A", "library.select_all", ""),
    key("menu", "Control + Alt + C", "photo.copy_path", ""),
    key("menu", "Control + Alt + Shift + C", "photo.copy_name", ""),
    key("menu", "Control + \"'\"", "library.versions.new", ""),
    key(
        "menu",
        "Control + Backspace",
        "library.photos.remove",
        r#"{"rejected":true}"#,
    ),
    key(
        "menu",
        "Control + \"[\"",
        "crop.rotate",
        r#"{"clockwise":false}"#,
    ),
    key(
        "menu",
        "Control + \"]\"",
        "crop.rotate",
        r#"{"clockwise":true}"#,
    ),
    key("menu", "Control + Alt + Z", "library.undo", ""),
    key("menu", "Control + Alt + Shift + Z", "library.redo", ""),
    key("menu", "Control + Shift + C", "settings.copy", ""),
    key("menu", "Control + Shift + V", "settings.paste", ""),
    key("menu", "Control + Shift + S", "settings.sync", ""),
    key("menu", "Control + Shift + N", "develop.preset.new", ""),
    key("menu", "Control + Shift + R", "develop.reset_all", ""),
    key(
        "menu",
        "Control + \"0\"",
        "view.zoom",
        r#"{"preset":"fit"}"#,
    ),
    key(
        "menu",
        "Control + \"1\"",
        "view.zoom",
        r#"{"preset":"full"}"#,
    ),
    key(
        "menu",
        "Control + \"2\"",
        "view.zoom",
        r#"{"preset":"half"}"#,
    ),
];

const KEYMAP_LEN: usize = LIBRARY_KEYS.len()
    + LIBRARY_CULLING.len()
    + CROP_KEYS.len()
    + SPOT_KEYS.len()
    + MASK_KEYS.len()
    + COMPARE_KEYS.len()
    + COMPARE_CULLING.len()
    + SURVEY_KEYS.len()
    + SURVEY_CULLING.len()
    + LOUPE_KEYS.len()
    + LOUPE_CULLING.len()
    + DEVELOP_KEYS.len()
    + DEVELOP_CULLING.len()
    + MENU_KEYS.len();

/// Every key binding, in priority order within each scope.
pub static KEYMAP: [KeyBinding; KEYMAP_LEN] = concat([
    LIBRARY_KEYS,
    &LIBRARY_CULLING,
    CROP_KEYS,
    SPOT_KEYS,
    MASK_KEYS,
    COMPARE_KEYS,
    &COMPARE_CULLING,
    SURVEY_KEYS,
    &SURVEY_CULLING,
    LOUPE_KEYS,
    &LOUPE_CULLING,
    DEVELOP_KEYS,
    &DEVELOP_CULLING,
    MENU_KEYS,
]);

/// A registry with the app's key bindings and no commands yet; the
/// groups register theirs as their controllers are installed.
pub fn registry() -> Rc<Registry> {
    Rc::new(Registry::new(&KEYMAP))
}

/// Routes the `Commands` global (menus and keys) to `registry`.
pub fn install(app: &AppWindow, registry: &Rc<Registry>) {
    let commands = app.global::<Commands>();
    let handler = Rc::clone(registry);
    commands.on_run(move |id, params| {
        let params = if params.trim().is_empty() {
            Ok(serde_json::Value::Null)
        } else {
            serde_json::from_str(&params)
        };
        let result = match params {
            Ok(params) => handler.execute(&id, &params),
            Err(error) => Err(CommandError::InvalidParams {
                command: id.to_string(),
                reason: error.to_string(),
            }),
        };
        if let Err(error) = result {
            eprintln!("lysarkiv warning: {error}");
        }
    });
    let (handler, ui) = (Rc::clone(registry), app.as_weak());
    commands.on_key(move |scope, text, shift| {
        // The crop, spot and Masks tools take every key while open.
        let tool = (scope == "develop")
            .then(|| ui.upgrade())
            .flatten()
            .and_then(|app| {
                if app.global::<CropState>().get_active() {
                    Some("crop")
                } else if app.global::<SpotState>().get_active() {
                    Some("spot")
                } else if app.global::<MaskState>().get_active() {
                    Some("mask")
                } else {
                    None
                }
            });
        let cropping = tool.is_some();
        let scope = tool.unwrap_or(scope.as_str());
        let handled = match handler.key(scope, &text, shift) {
            Some((_, Ok(()))) => true,
            Some((_, Err(error))) => {
                eprintln!("lysarkiv warning: {error}");
                true
            }
            None => false,
        };
        handled || cropping
    });
    let ui = app.as_weak();
    registry.on_register(move || {
        if let Some(app) = ui.upgrade() {
            let commands = app.global::<Commands>();
            commands.set_revision(commands.get_revision().wrapping_add(1));
        }
    });
    let (handler, ui) = (Rc::clone(registry), app.as_weak());
    commands.on_is_enabled(move |id| {
        // A dependency of every menu `enabled` binding.
        if let Some(app) = ui.upgrade() {
            app.global::<Commands>().get_revision();
            app.global::<crate::LightroomState>().get_edits_paused();
        }
        handler.is_enabled(&id)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_write_pauses_mutations_but_not_browsing_or_cancellation() {
        let registry = Registry::new(&[]);
        let edits = [
            "cull.rate",
            "info.set",
            "develop.set",
            "library.keyword.assign",
            "library.collection.add",
            "settings.paste",
            "library.undo",
            "crop.rotate",
        ];
        let navigation = [
            "view.develop",
            "library.move",
            "lightroom.show",
            "lightroom.stop",
            "crop.cancel",
            "app.quit",
        ];
        for id in edits.into_iter().chain(navigation) {
            registry.register(CommandSpec::new(id, id, ""), || true, |_, _| Ok(()));
            assert!(registry.is_enabled(id));
        }
        registry
            .catalog_writing()
            .store(true, std::sync::atomic::Ordering::Release);
        for id in edits {
            assert!(!registry.is_enabled(id), "{id}");
            assert!(matches!(
                registry.execute(id, &serde_json::Value::Null),
                Err(CommandError::Disabled(_))
            ));
        }
        for id in navigation {
            assert!(
                registry.execute(id, &serde_json::Value::Null).is_ok(),
                "{id}"
            );
        }
        registry
            .catalog_writing()
            .store(false, std::sync::atomic::Ordering::Release);
        for id in edits {
            assert!(registry.is_enabled(id));
        }
    }

    #[test]
    fn keymap_scopes_and_keys_are_known() {
        for binding in &KEYMAP {
            assert!(
                [
                    "library", "compare", "survey", "loupe", "develop", "crop", "spot", "mask",
                    "menu"
                ]
                .contains(&binding.scope),
                "{binding:?}"
            );
            if !binding.params.is_empty() {
                let params: serde_json::Value =
                    serde_json::from_str(binding.params).expect("params are JSON");
                assert!(params.is_object(), "{binding:?}");
            }
        }
    }

    /// Every default binding is reachable without Alt on non-US layouts
    /// (a Danish Mac keyboard has no `\\` key, and `[`, `]`, `{`, `}`, `|`
    /// and `@` need Alt): each command, with each set of parameters, keeps
    /// at least one key without them (docs/technical-direction.md).
    #[test]
    fn every_binding_has_a_key_on_non_us_layouts() {
        const NEEDS_ALT: &str = "\\[]{}|@~`";
        let mut groups: std::collections::BTreeMap<(&str, &str), Vec<&str>> =
            std::collections::BTreeMap::new();
        for binding in &KEYMAP {
            groups
                .entry((binding.command, binding.params))
                .or_default()
                .push(binding.key);
        }
        for ((command, params), keys) in groups {
            assert!(
                keys.iter()
                    .any(|key| !key.chars().any(|character| NEEDS_ALT.contains(character))),
                "{command} {params} is only bound to {keys:?}"
            );
        }
    }

    /// Every menu item in the window dispatches through the registry, and
    /// each `@keys(...)` shortcut is listed in [`MENU_KEYS`].
    #[test]
    fn menu_items_run_commands_and_their_shortcuts_are_in_the_keymap() {
        let slint = include_str!("../../../../crates/desktop-ui/ui/app-window.slint");
        let items = menu_items(slint);
        assert!(items.len() > 30, "found {} menu items", items.len());
        let mut shortcuts = 0;
        for item in &items {
            if item.contains("enabled: false;") && !item.contains("activated") {
                // A label, such as the Library menu's target collection.
                continue;
            }
            let command = quoted_after(item, "Commands.run(")
                .unwrap_or_else(|| panic!("menu item does not run a command:\n{item}"));
            assert!(
                item.contains(&format!("Commands.is-enabled(\"{command}\")"))
                    || !item.contains("enabled:"),
                "menu item's enabled state is not the command's:\n{item}"
            );
            let Some(start) = item.find("@keys(") else {
                continue;
            };
            let keys = &item[start + "@keys(".len()..];
            let keys = &keys[..keys.find(");").expect("closed @keys")];
            assert!(
                MENU_KEYS
                    .iter()
                    .any(|binding| binding.key == keys && binding.command == command),
                "`@keys({keys})` for `{command}` is not in MENU_KEYS"
            );
            shortcuts += 1;
        }
        assert_eq!(shortcuts, MENU_KEYS.len());
    }

    /// The text of every `MenuItem { ... }` block.
    fn menu_items(source: &str) -> Vec<String> {
        let mut items = Vec::new();
        let mut rest = source;
        while let Some(start) = rest.find("MenuItem {") {
            let body = &rest[start..];
            let (mut depth, mut in_string, mut escaped) = (0, false, false);
            let mut end = body.len();
            for (index, character) in body.char_indices() {
                if in_string {
                    match character {
                        _ if escaped => escaped = false,
                        '\\' => escaped = true,
                        '"' => in_string = false,
                        _ => {}
                    }
                    continue;
                }
                match character {
                    '"' => in_string = true,
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            end = index + 1;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            items.push(body[..end].to_owned());
            rest = &body[end..];
        }
        items
    }

    fn quoted_after<'a>(text: &'a str, marker: &str) -> Option<&'a str> {
        let rest = &text[text.find(marker)? + marker.len()..];
        let rest = rest.strip_prefix('"')?;
        Some(&rest[..rest.find('"')?])
    }
}
