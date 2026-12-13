//! Semantic widgets for the control channel (#30): every element with an
//! accessibility role or an `accessible-id`, under a stable id, with its
//! rectangle, and pointer gestures aimed at a widget by id. The gestures are
//! Slint window events dispatched in-process, never OS-level input.

use std::collections::{HashMap, VecDeque};
use std::ops::ControlFlow;
use std::time::Duration;

use i_slint_core::accessibility::AccessibleStringProperty;
use i_slint_core::item_tree::{ItemRc, ParentItemTraversalMode};
use i_slint_core::items::{AccessibleRole, ContextMenu, Flickable, TouchArea};
use i_slint_core::window::{PopupWindowLocation, WindowInner};
use serde_json::{Value, json};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition};

use crate::AppWindow;

/// One widget as the control channel reports it.
pub struct Widget {
    /// The `accessible-id` when set; otherwise `role:label`, with `#2`,
    /// `#3`, ... for repeats in tree order.
    pub id: String,
    pub role: Option<String>,
    pub label: Option<String>,
    item: ItemRc,
    /// Where its tree's root is in the window: a popup's position (#177),
    /// which [`ItemRc::map_to_window`] stops at.
    offset: (f32, f32),
}

impl Widget {
    /// The rectangle in window coordinates (logical pixels).
    pub fn rect(&self) -> (f32, f32, f32, f32) {
        let geometry = self.item.geometry();
        let origin = self.item.map_to_window(geometry.origin);
        (
            origin.x + self.offset.0,
            origin.y + self.offset.1,
            geometry.size.width,
            geometry.size.height,
        )
    }

    /// The element behind it, for checks that focus it or run its
    /// accessible actions.
    #[cfg(any(test, feature = "test-support"))]
    pub fn item(&self) -> &ItemRc {
        &self.item
    }

    /// The point at fractions `fx`, `fy` of the widget's rectangle.
    pub fn point(&self, fx: f32, fy: f32) -> LogicalPosition {
        let (x, y, width, height) = self.rect();
        LogicalPosition::new(x + width * fx, y + height * fy)
    }

    pub fn to_json(&self) -> Value {
        let (x, y, width, height) = self.rect();
        let mut widget = json!({
            "id": self.id,
            "role": self.role,
            "label": self.label,
            "rect": { "x": x, "y": y, "width": width, "height": height },
        });
        let fields = [
            ("value", AccessibleStringProperty::Value),
            ("description", AccessibleStringProperty::Description),
            ("enabled", AccessibleStringProperty::Enabled),
            ("checked", AccessibleStringProperty::Checked),
            ("expanded", AccessibleStringProperty::Expanded),
            ("minimum", AccessibleStringProperty::ValueMinimum),
            ("maximum", AccessibleStringProperty::ValueMaximum),
        ];
        for (name, property) in fields {
            if let Some(value) = text(&self.item, property) {
                widget[name] = match value.as_str() {
                    "true" => json!(true),
                    "false" => json!(false),
                    _ => value
                        .parse::<f64>()
                        .map_or_else(|_| json!(value), |n| json!(n)),
                };
            }
        }
        widget
    }
}

fn text(item: &ItemRc, property: AccessibleStringProperty) -> Option<String> {
    item.accessible_string_property(property)
        .map(|value| value.to_string())
        .filter(|value| !value.is_empty())
}

/// The window's item tree, then each open popup drawn inside the window
/// (a dropdown's list, #177), with where its root sits in the window.
fn roots(app: &impl ComponentHandle) -> Vec<(ItemRc, (f32, f32))> {
    let window = WindowInner::from_pub(app.window());
    let mut roots = vec![(ItemRc::new_root(window.component()), (0.0, 0.0))];
    for popup in window.active_popups().iter() {
        if let PopupWindowLocation::ChildWindow(point) = &popup.location {
            roots.push((
                ItemRc::new_root(popup.component.clone()),
                (point.x, point.y),
            ));
        }
    }
    roots
}

/// Every visible widget with a size, in tree order, the open popups'
/// last. This reads the same accessibility properties as the platform
/// screen reader, so it needs no debug information in the compiled UI.
pub fn list(app: &impl ComponentHandle) -> Vec<Widget> {
    let mut items = Vec::new();
    for (root, offset) in roots(app) {
        root.visit_descendants(|item| {
            if !item.is_visible() {
                return ControlFlow::<()>::Continue(());
            }
            let role = item.accessible_role();
            let id = text(item, AccessibleStringProperty::Id);
            let size = item.geometry().size;
            if (role != AccessibleRole::None || id.is_some())
                && size.width > 0.0
                && size.height > 0.0
            {
                items.push((item.clone(), role, id, offset));
            }
            ControlFlow::Continue(())
        });
    }
    let mut seen: HashMap<String, usize> = HashMap::new();
    items
        .into_iter()
        .map(|(item, role, id, offset)| {
            let role = (role != AccessibleRole::None).then(|| format!("{role:?}").to_lowercase());
            let label = text(&item, AccessibleStringProperty::Label);
            let base = id.unwrap_or_else(|| {
                format!(
                    "{}:{}",
                    role.as_deref().unwrap_or("element"),
                    label.as_deref().unwrap_or("")
                )
            });
            let count = seen.entry(base.clone()).or_default();
            *count += 1;
            let id = if *count == 1 {
                base
            } else {
                format!("{base}#{count}")
            };
            Widget {
                id,
                role,
                label,
                item,
                offset,
            }
        })
        .collect()
}

/// Roles a person operates; an element with one needs a label.
const CONTROL_ROLES: [AccessibleRole; 10] = [
    AccessibleRole::Button,
    AccessibleRole::Checkbox,
    AccessibleRole::Combobox,
    AccessibleRole::ListItem,
    AccessibleRole::RadioButton,
    AccessibleRole::Slider,
    AccessibleRole::Spinbox,
    AccessibleRole::Switch,
    AccessibleRole::Tab,
    AccessibleRole::TextInput,
];

/// The interactive elements on screen that a screen reader or a control
/// script could not name (#104), one line each; empty when all are.
///
/// - Every visible element with a control role (button, checkbox,
///   combobox, list item, slider, ...) or an `accessible-id` has a label.
/// - Every visible, enabled `TouchArea` with a handler belongs to a
///   labelled control: its nearest element with a role or an
///   `accessible-id` has a control role or is an image (the Develop
///   viewport). A `TouchArea` without handlers only blocks the pointer
///   (a dialog's backdrop). Scroll bars (Slint's own, and a side panel's
///   gutter, #204) and Slint's fallback menu bar are left out: the
///   content scrolls by itself, and every menu item runs a registered
///   command.
pub fn unlabelled(app: &AppWindow) -> Vec<String> {
    let mut problems = Vec::new();
    for (root, offset) in roots(app) {
        unlabelled_in(&root, offset, &mut problems);
    }
    problems
}

fn unlabelled_in(root: &ItemRc, offset: (f32, f32), problems: &mut Vec<String>) {
    let describe_rect = |item: &ItemRc| describe_rect(item, offset);
    root.visit_descendants(|item| {
        let size = item.geometry().size;
        if !item.is_visible() || size.width <= 0.0 || size.height <= 0.0 {
            return ControlFlow::<()>::Continue(());
        }
        let role = item.accessible_role();
        let id = text(item, AccessibleStringProperty::Id);
        if (CONTROL_ROLES.contains(&role) || id.is_some())
            && text(item, AccessibleStringProperty::Label).is_none()
        {
            problems.push(format!(
                "{} at {} has no accessible-label",
                id.unwrap_or_else(|| format!("{role:?}").to_lowercase()),
                describe_rect(item),
            ));
        }
        if is_live_touch_area(item) && !is_slint_chrome(item) {
            match accessible_ancestor(item) {
                None => problems.push(format!(
                    "a TouchArea at {} (near {}) has no element with an accessible role around it",
                    describe_rect(item),
                    nearby_text(item),
                )),
                Some(owner) => {
                    let role = owner.accessible_role();
                    if !CONTROL_ROLES.contains(&role) && role != AccessibleRole::Image {
                        problems.push(format!(
                            "a TouchArea at {} (near {}) sits in a {} element, not a control",
                            describe_rect(item),
                            nearby_text(item),
                            format!("{role:?}").to_lowercase(),
                        ));
                    }
                }
            }
        }
        ControlFlow::Continue(())
    });
}

fn describe_rect(item: &ItemRc, offset: (f32, f32)) -> String {
    let geometry = item.geometry();
    let origin = item.map_to_window(geometry.origin);
    format!(
        "({:.0}, {:.0}, {:.0}x{:.0})",
        origin.x + offset.0,
        origin.y + offset.1,
        geometry.size.width,
        geometry.size.height
    )
}

/// A `TouchArea` that is enabled and handles something.
fn is_live_touch_area(item: &ItemRc) -> bool {
    item.downcast::<TouchArea>().is_some_and(|area| {
        let area = area.as_pin_ref();
        area.enabled()
            && (area.clicked.has_handler()
                || area.double_clicked.has_handler()
                || area.moved.has_handler()
                || area.pointer_event.has_handler()
                || area.scroll_event.has_handler())
    })
}

/// The item itself or its nearest ancestor with a role or an
/// `accessible-id`.
fn accessible_ancestor(item: &ItemRc) -> Option<ItemRc> {
    let mut current = Some(item.clone());
    while let Some(candidate) = current {
        if candidate.accessible_role() != AccessibleRole::None
            || text(&candidate, AccessibleStringProperty::Id).is_some()
        {
            return Some(candidate);
        }
        current = candidate.parent_item(ParentItemTraversalMode::FindAllParents);
    }
    None
}

/// Whether `item` is part of Slint's own chrome rather than this app's
/// UI: a `ScrollView`'s scroll bar (beside the `Flickable` it scrolls,
/// within a few levels, rather than inside it), or the fallback menu bar
/// Slint draws when there is no native one, as in the headless checks
/// (beside its childless `ContextMenu`).
fn is_slint_chrome(item: &ItemRc) -> bool {
    let mut current = item.clone();
    let mut depth = 0;
    let mut in_flickable = false;
    while let Some(parent) = current.parent_item(ParentItemTraversalMode::FindAllParents) {
        depth += 1;
        in_flickable |= parent.downcast::<Flickable>().is_some();
        let mut sibling = parent.first_child();
        while let Some(child) = sibling {
            if child.downcast::<Flickable>().is_some() && !in_flickable && depth <= 6 {
                return true;
            }
            if child.downcast::<ContextMenu>().is_some() && child.first_child().is_none() {
                return true;
            }
            sibling = child.next_sibling();
        }
        current = parent;
    }
    false
}

/// The first text near `item`, to say which element a problem is about.
fn nearby_text(item: &ItemRc) -> String {
    let mut current = Some(item.clone());
    for _ in 0..3 {
        let Some(scope) = current else { break };
        let mut found = None;
        scope.visit_descendants(|child| {
            if child.accessible_role() == AccessibleRole::Text
                && let Some(label) = text(child, AccessibleStringProperty::Label)
            {
                found = Some(label);
                return ControlFlow::Break(());
            }
            ControlFlow::Continue(())
        });
        if let Some(label) = found {
            return format!("`{label}`");
        }
        current = scope.parent_item(ParentItemTraversalMode::FindAllParents);
    }
    "no text".to_string()
}

/// The widget called `id`.
pub fn find(app: &impl ComponentHandle, id: &str) -> Result<Widget, String> {
    list(app)
        .into_iter()
        .find(|widget| widget.id == id)
        .ok_or_else(|| format!("no widget `{id}`; ui.widgets lists them"))
}

/// Whether `widget` matches the optional `role` and `contains` filters.
pub fn matches(widget: &Widget, role: Option<&str>, contains: Option<&str>) -> bool {
    let role_matches = role.is_none_or(|role| widget.role.as_deref() == Some(role));
    let text_matches = contains.is_none_or(|text| {
        let text = text.to_lowercase();
        widget.id.to_lowercase().contains(&text)
            || widget
                .label
                .as_deref()
                .is_some_and(|label| label.to_lowercase().contains(&text))
    });
    role_matches && text_matches
}

/// A press is held this long before the release, like a real click.
const CLICK_HOLD: Duration = Duration::from_millis(50);
/// Drags move in steps this long (in logical pixels) and this far apart
/// in time, below Slint's drag threshold so every step is seen.
const DRAG_STEP: f32 = 5.0;
const DRAG_STEP_DELAY: Duration = Duration::from_millis(16);

/// Window events to dispatch, each after the given delay.
pub type Gesture = VecDeque<(Duration, WindowEvent)>;

pub fn button(name: Option<&str>) -> Result<PointerEventButton, String> {
    match name.unwrap_or("left") {
        "left" => Ok(PointerEventButton::Left),
        "right" => Ok(PointerEventButton::Right),
        "middle" => Ok(PointerEventButton::Middle),
        other => Err(format!("unknown button `{other}` (left, right, middle)")),
    }
}

pub fn hover(position: LogicalPosition) -> Gesture {
    VecDeque::from([(Duration::ZERO, WindowEvent::PointerMoved { position })])
}

pub fn click(position: LogicalPosition, button: PointerEventButton) -> Gesture {
    VecDeque::from([
        (Duration::ZERO, WindowEvent::PointerMoved { position }),
        (
            Duration::ZERO,
            WindowEvent::PointerPressed { position, button },
        ),
        (
            CLICK_HOLD,
            WindowEvent::PointerReleased { position, button },
        ),
    ])
}

pub fn drag(from: LogicalPosition, to: LogicalPosition, button: PointerEventButton) -> Gesture {
    let mut gesture = VecDeque::from([
        (Duration::ZERO, WindowEvent::PointerMoved { position: from }),
        (
            Duration::ZERO,
            WindowEvent::PointerPressed {
                position: from,
                button,
            },
        ),
    ]);
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    let steps = ((dx.hypot(dy) / DRAG_STEP).ceil() as usize).max(2);
    for step in 1..=steps {
        let t = step as f32 / steps as f32;
        let position = LogicalPosition::new(from.x + dx * t, from.y + dy * t);
        gesture.push_back((DRAG_STEP_DELAY, WindowEvent::PointerMoved { position }));
    }
    gesture.push_back((
        DRAG_STEP_DELAY,
        WindowEvent::PointerReleased {
            position: to,
            button,
        },
    ));
    gesture
}

/// Lets go of `button` at `position`: the end of a held drag.
pub fn release(position: LogicalPosition, button: PointerEventButton) -> Gesture {
    VecDeque::from([
        (Duration::ZERO, WindowEvent::PointerMoved { position }),
        (
            Duration::ZERO,
            WindowEvent::PointerReleased { position, button },
        ),
    ])
}

/// Scrolls by `dx`, `dy` at `position` in a few events, as a two-finger
/// trackpad drag arrives.
pub fn scroll(position: LogicalPosition, dx: f32, dy: f32) -> Gesture {
    let steps = ((dx.hypot(dy) / (4.0 * DRAG_STEP)).ceil() as usize).max(1);
    let mut gesture = VecDeque::from([(Duration::ZERO, WindowEvent::PointerMoved { position })]);
    for _ in 0..steps {
        gesture.push_back((
            DRAG_STEP_DELAY,
            WindowEvent::PointerScrolled {
                position,
                delta_x: dx / steps as f32,
                delta_y: dy / steps as f32,
            },
        ));
    }
    gesture
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_moves_in_small_steps_and_releases_at_the_target() {
        let gesture = drag(
            LogicalPosition::new(10.0, 10.0),
            LogicalPosition::new(30.0, 10.0),
            PointerEventButton::Left,
        );
        let moves = gesture
            .iter()
            .filter(|(_, event)| matches!(event, WindowEvent::PointerMoved { .. }))
            .count();
        // The move to the start, then 20 px in 5 px steps.
        assert_eq!(moves, 1 + 4);
        assert!(matches!(
            gesture.back(),
            Some((_, WindowEvent::PointerReleased { position, .. })) if position.x == 30.0
        ));
    }

    #[test]
    fn a_click_holds_the_press_before_releasing() {
        let gesture = click(LogicalPosition::new(1.0, 2.0), PointerEventButton::Left);
        assert_eq!(gesture.len(), 3);
        assert_eq!(gesture[2].0, CLICK_HOLD);
        assert!(button(Some("other")).is_err());
    }
}
