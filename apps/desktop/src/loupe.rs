//! The Loupe (#190): one photo large with its edits applied and no develop
//! controls, for looking at and culling photos one at a time.
//!
//! It is a mode of the stage Develop uses (`LibraryState.active` off,
//! `LoupeState.active` on), so it shares Develop's renderer, stand-ins,
//! neighbour prefetch, zoom and pan, filmstrip and stepping
//! ([`browse::step_to`]); culling applies to the shown photo and Auto
//! Advance moves on as in the Library. Its keys are the "loupe" scope of
//! the keymap (src/commands/mod.rs): Space toggles the zoom like Z (Fit and
//! 100 % or the last zoom used, #196), and Return, Esc and G go back to
//! the grid; its side panel (ui/loupe.slint) is
//! #191's Info panel, over the Loupe's photo.

use std::cell::RefCell;

use slint::ComponentHandle;
use viewport_renderer::ClippingOverlay;

use crate::develop::ViewPreview;
use crate::library::LibraryController;
use crate::{AppWindow, CullState, Editor, LibraryState, LoupeState, browse};

/// Whether the Loupe shows (not the grid, Compare or Develop).
pub fn active(app: &AppWindow) -> bool {
    let loupe = app.global::<LoupeState>().get_active();
    loupe && !app.global::<LibraryState>().get_active()
}

/// E (and Space or Enter in the grid): shows the Loupe on the selected
/// grid photo, the photo open in Develop, the active side of a comparison
/// or the active photo of a survey. Why it cannot (no photo, or one that
/// cannot be developed) goes to the status line and is returned.
pub fn open(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
) -> Result<(), String> {
    if active(app) {
        return Ok(());
    }
    leave_tools(app, editor);
    app.global::<LoupeState>().set_active(true);
    let opened = if crate::survey::active(app) {
        crate::survey::develop(app, library, editor)
    } else if editor.comparing() {
        crate::compare::develop(app, library, editor);
        Ok(())
    } else if app.global::<LibraryState>().get_active() {
        if library.borrow().selected_photo().is_some() {
            browse::show_selected(app, library, editor);
        } else if let Some(path) = editor.photo() {
            browse::show_photo(app, library, editor, &path);
        }
        Ok(())
    } else {
        Ok(())
    };
    if app.global::<LibraryState>().get_active() {
        // Still in the grid: nothing could open.
        app.global::<LoupeState>().set_active(false);
        return opened.and(Err("no photo to show in the Loupe".to_owned()));
    }
    hide_toast(app);
    crate::layout::sync(app);
    // The Info panel follows the Loupe's photo.
    library.borrow_mut().refresh();
    app.invoke_focus_current();
    crate::window_chrome::check(app, "loupe");
    opened
}

/// Leaves the Loupe for the stage's other mode (Develop): the photo stays
/// open. The grid clears it itself ([`browse::show_grid`]).
pub fn leave(app: &AppWindow) {
    if !app.global::<LoupeState>().get_active() {
        return;
    }
    app.global::<LoupeState>().set_active(false);
    crate::layout::sync(app);
    app.invoke_focus_current();
}

/// Closes Develop's tools and view modes, which the Loupe has no controls
/// for: the crop and spot tools commit, the eyedropper disarms, and the
/// photo shows edited, without the before look, a detail preview (the
/// sharpening mask, the vignetting falloff or mask) or the clipping overlay.
fn leave_tools(app: &AppWindow, editor: &Editor) {
    editor.finish_crop();
    editor.finish_spots();
    editor.finish_masks();
    editor.develop.set_picking(false);
    if editor.before.get() {
        editor.set_before(app, false);
        editor.render(app);
    }
    if editor.develop.detail_preview() != ViewPreview::Off {
        editor.develop.set_detail_preview(ViewPreview::Off);
    }
    if !editor.develop.clipping().is_off() {
        editor.develop.set_clipping(ClippingOverlay::OFF);
    }
}

/// Develop's culling toast (#190): `label` ("Pick", "3 Stars") over the
/// photo for `LibraryMetrics.toast-duration`. A later toast restarts the time.
pub fn show_toast(app: &AppWindow, label: &str) {
    let state = app.global::<CullState>();
    state.set_toast(label.into());
    state.set_toast_visible(true);
    let millis = app.global::<crate::LibraryMetrics>().get_toast_duration();
    let duration = std::time::Duration::from_millis(u64::try_from(millis).unwrap_or_default());
    let weak = app.as_weak();
    TOAST_SERIAL.with(|serial| {
        let id = serial.get().wrapping_add(1);
        serial.set(id);
        slint::Timer::single_shot(duration, move || {
            let current = TOAST_SERIAL.with(std::cell::Cell::get);
            if let Some(app) = weak.upgrade()
                && current == id
            {
                app.global::<CullState>().set_toast_visible(false);
            }
        });
    });
}

thread_local! {
    /// Which toast is the latest, so an earlier one's timer leaves it up.
    static TOAST_SERIAL: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Takes the culling toast down at once (on leaving Develop).
pub fn hide_toast(app: &AppWindow) {
    app.global::<CullState>().set_toast_visible(false);
}
