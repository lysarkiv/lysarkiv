//! Keeps the view's keys working when the control with the keyboard focus
//! goes away (#500).
//!
//! A pressed control keeps the keyboard focus, so a slider's arrows nudge
//! it, and the keys it doesn't use bubble up to the view's shortcuts (G,
//! E, D, …). If that control is then removed or hidden, for example when
//! its panel hides, Slint has nothing to send keys to and drops every key
//! until something is clicked.

use i_slint_core::item_tree::{ItemRc, ParentItemTraversalMode};
use i_slint_core::items::Clip;
use i_slint_core::window::WindowInner;
use slint::ComponentHandle;

use crate::AppWindow;

/// Gives the keyboard focus back to the view that shows (the grid, the
/// stage or Settings) when no shown item has it. Runs before each key
/// press reaches Slint. An open popup keeps its keys.
pub fn reclaim(app: &AppWindow) {
    let window = WindowInner::from_pub(app.window());
    // As Slint does before a key: drops the rows a new model replaced.
    window.ensure_tree_instantiated();
    if !window.active_popups().is_empty() {
        return;
    }
    let focused = window.focus_item.borrow().upgrade();
    if focused.is_some_and(|item| !hidden(&item)) {
        return;
    }
    app.invoke_focus_current();
}

/// Whether `item` or an element around it has `visible: false`, which
/// Slint makes a clipping `Clip` of no size.
fn hidden(item: &ItemRc) -> bool {
    let mut current = Some(item.clone());
    while let Some(item) = current {
        if let Some(clip) = item.downcast::<Clip>() {
            let clip = clip.as_pin_ref();
            if clip.is_visibility_clip() && clip.clip() {
                return true;
            }
        }
        current = item.parent_item(ParentItemTraversalMode::StopAtPopups);
    }
    false
}
