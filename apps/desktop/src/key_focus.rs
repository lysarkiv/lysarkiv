//! Keeps the view's keys working when the control with the keyboard focus
//! goes away (#500).
//!
//! A pressed control keeps the keyboard focus, so a slider's arrows nudge
//! it, and the keys it doesn't use bubble up to the view's shortcuts (G,
//! E, D, …). If that control is then removed or hidden, for example when
//! its panel hides, Slint has nothing to send keys to and drops every key
//! until something is clicked. Inside an open dialog the same happens when
//! one of its fields goes (Export's profile name, once saved); there the
//! keys go back to the dialog, never to the view under it.

use i_slint_core::input::FocusReason;
use i_slint_core::item_tree::{ItemRc, ParentItemTraversalMode};
use i_slint_core::items::{Clip, FocusScope};
use i_slint_core::window::WindowInner;
use slint::ComponentHandle;

use crate::AppWindow;

/// Gives the keyboard focus back when no shown item has it: to the dialog
/// or sheet on top while one is open, or else to the view that shows (the
/// grid, the stage or Settings). Runs before each key press reaches Slint.
/// An open popup keeps its keys.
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
    if !app.get_modal_open() {
        app.invoke_focus_current();
    } else if let Some(keys) = dialog_keys(window) {
        window.set_focus_item(&keys, true, FocusReason::Programmatic);
    }
}

/// The key scope of the dialog or sheet on top. Each is an `if` layer of
/// the window drawn after the view, so the last such layer in the item
/// tree is on top, and its first `FocusScope` takes its keys (Return,
/// Escape, Tab).
fn dialog_keys(window: &WindowInner) -> Option<ItemRc> {
    let mut last = None;
    last_layer_keys(&ItemRc::new_root(window.try_component()?), &mut last);
    last
}

fn last_layer_keys(item: &ItemRc, last: &mut Option<ItemRc>) {
    let mut child = item.first_child();
    while let Some(current) = child {
        if !current.is_root() {
            last_layer_keys(&current, last);
        } else if let Some(keys) = first_focus_scope(&current) {
            *last = Some(keys);
        }
        child = current.next_sibling();
    }
}

fn first_focus_scope(item: &ItemRc) -> Option<ItemRc> {
    let mut child = item.first_child();
    while let Some(current) = child {
        if current.downcast::<FocusScope>().is_some() {
            return Some(current);
        }
        if let Some(found) = first_focus_scope(&current) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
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
