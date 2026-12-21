//! The Masks tool in Develop (#198, step 2).
//!
//! M (or Photo ▸ Masks) opens it on the open photo: the side panel becomes
//! the masks' list and the selected mask's sliders, and the photo shows
//! every mask's pin and the selected mask's lines and handles. L or E arm a
//! linear or radial gradient, drawn by the next drag; a pin, line or handle
//! drags. Every operation is one undo step ("Add Linear Mask", "Move
//! Mask", …); a drag or slider previews live and commits on release. Done
//! (Enter, M) closes the tool; Cancel (Esc) undoes back to where it opened.
//! Option held, or O, tints the selected mask's weight over the photo.
//! K arms the brush (step 5): each drag paints a stroke on the selected
//! brush mask, or on a new one, until K or Esc; X toggles erasing, `-`
//! and `+` resize it, and the panel's Brush rows set its size, feather and
//! flow. The brush's outline follows the pointer.
//! A mask combines components (step 6): shapes, the brush and luminance
//! and colour ranges, each added, subtracted or intersected. The panel's
//! Components list selects one; the photo shows the handles of the
//! selected shape component (or the mask's first shape), its sliders show
//! the selected component's, and Pick reads a colour range's colour off
//! the photo.
//!
//! `develop_pyramid::MaskTool` is the Slint-free part (hit-testing, drags,
//! the screen mapping); the `impl Editor` block connects it to the edit
//! controller and the `MaskState` global.

use std::rc::Rc;

use develop_pyramid::{BrushSettings, MaskFrame, MaskKind, MaskMarks, MaskTool, dashes};
use develop_settings::{
    ControlId, MASK_AMOUNT, MASK_EDITS, Mask, MaskMode, MaskShape, mask_control,
};
use image_domain::{
    BrushStroke, LocalShape, MAX_BRUSH_RADIUS, MAX_MASKS, MIN_BRUSH_RADIUS, MaskOverlay,
    ProcessVersion,
};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::edits::Change;
use crate::{
    AppWindow, ControlRow, Editor, MaskComponentItem, MaskItem, MaskPin, MaskState, Palette,
};

/// The dashed lines' dash and gap, logical pixels.
const DASH: f64 = 6.0;
const GAP: f64 = 4.0;

/// The Masks tool while open: its selection, drawing mode and drag, and
/// what it previews.
#[derive(Debug)]
pub struct MaskSession {
    opened_at: Option<u64>,
    tool: MaskTool,
    /// Option (Alt) held, or a mask slider Option-dragged: the tint shows.
    held: bool,
    /// A slider drag's undo label, committed on release.
    adjusting: Option<String>,
    /// Where the pointer is over the photo, physical pixels: the brush's
    /// outline follows it.
    hover: Option<(f64, f64)>,
    /// The selected component, `(mask, component)`: it holds while that
    /// mask stays selected; another mask starts at its first.
    component: Option<(usize, usize)>,
    /// Pick armed: the next press on the photo reads the selected colour
    /// range's colour.
    picking: bool,
}

impl MaskSession {
    pub fn new(opened_at: Option<u64>) -> Self {
        Self {
            opened_at,
            tool: MaskTool::new(),
            held: false,
            adjusting: None,
            hover: None,
            component: None,
            picking: false,
        }
    }

    /// The selected mask's selected component, of `masks`.
    fn component(&self, masks: &[Mask]) -> Option<(usize, usize)> {
        let index = self.tool.selected(masks.len())?;
        let component = match self.component {
            Some((mask, component)) if mask == index => component,
            _ => 0,
        };
        Some((index, component.min(masks[index].component_count() - 1)))
    }

    /// The kind the next drag draws.
    pub fn armed(&self) -> Option<MaskKind> {
        self.tool.armed()
    }

    /// The brush's settings for the next stroke.
    pub fn brush(&self) -> BrushSettings {
        self.tool.brush()
    }
}

/// A new mask's name: its kind and the next number among that kind
/// ("Linear 1", "Radial 2").
pub(crate) fn default_mask_name(masks: &[Mask], shape: &MaskShape) -> String {
    let same = masks
        .iter()
        .filter(|mask| mask.shape.kind() == shape.kind())
        .count();
    format!("{} {}", shape.label(), same + 1)
}

/// A mask slider's row for the panel (`ControlLine`): Amount, an edit, or a
/// radial mask's Feather or Roundness.
fn mask_row(
    id: &str,
    label: &str,
    section: &str,
    (minimum, maximum, step, default): (f32, f32, f32, f32),
    value: f32,
    display: String,
    preview: &str,
) -> ControlRow {
    ControlRow {
        id: id.into(),
        label: label.into(),
        short_label: label.into(),
        track: crate::edits::slider_track(id).into(),
        section: section.into(),
        heading: -1,
        heading_id: section.to_lowercase().into(),
        minimum,
        maximum,
        step,
        default_value: default,
        value,
        display: display.into(),
        is_default: value == default,
        enabled: true,
        needs_process: 0,
        preview: preview.into(),
        disclosure: -1,
        hosts_disclosure: -1,
        group_opens: -1,
        ..ControlRow::default()
    }
}

/// The selected mask's rows: Amount, then Light (Exposure, Contrast,
/// Highlights, Shadows), Colour (Temp, Tint, Saturation) and Presence
/// (Texture, Clarity). Presence needs the spatial stage, as the global
/// Texture and Clarity do: under an older `process` its rows are off and
/// say which process they need.
fn edit_rows(mask: &Mask, process: ProcessVersion) -> Vec<ControlRow> {
    let presence = develop_settings::control(ControlId::TEXTURE.as_str())
        .filter(|spec| !spec.applies_to(process))
        .map(|spec| spec.minimum_process().number());
    std::iter::once(&MASK_AMOUNT)
        .chain(MASK_EDITS)
        .map(|control| {
            let (section, needs_process) = match control.id.as_str() {
                "mask.amount" => ("", None),
                "mask.temperature" | "mask.tint" | "mask.saturation" => ("COLOUR", None),
                "mask.texture" | "mask.clarity" => ("PRESENCE", presence),
                _ => ("LIGHT", None),
            };
            let value = control.get(mask);
            let row = mask_row(
                control.id.as_str(),
                control.label,
                section,
                (
                    control.minimum,
                    control.maximum,
                    control.step,
                    control.default,
                ),
                value,
                control.format(value),
                "local",
            );
            match needs_process {
                Some(process) => ControlRow {
                    enabled: false,
                    needs_process: i32::try_from(process).unwrap_or_default(),
                    ..row
                },
                None => row,
            }
        })
        .collect()
}

/// A component's number sliders, in the panel's order: the id, the shape
/// parameter ([`MaskShape::number`]), the label, the step and the undo
/// label. A luminance range shows Low, High and Feather, a colour range
/// Hue, Saturation, Range and Feather, a radial mask Feather and
/// Roundness (what cannot be dragged on the photo).
const SHAPE_SLIDERS: [(&str, &str, &str, f32, &str); 7] = [
    ("mask.low", "low", "Low", 1.0, "Luminance Range"),
    ("mask.high", "high", "High", 1.0, "Luminance Range"),
    ("mask.hue", "hue", "Hue", 1.0, "Colour Range"),
    (
        "mask.colour_saturation",
        "saturation",
        "Saturation",
        1.0,
        "Colour Range",
    ),
    ("mask.range", "range", "Range", 1.0, "Colour Range"),
    ("mask.feather", "feather", "Feather", 5.0, "Mask Feather"),
    (
        "mask.roundness",
        "roundness",
        "Roundness",
        5.0,
        "Mask Roundness",
    ),
];

/// The heading over a component's sliders.
fn shape_section(shape: &MaskShape) -> &'static str {
    match shape {
        MaskShape::Luminance { .. } => "LUMINANCE RANGE",
        MaskShape::Colour { .. } => "COLOUR RANGE",
        _ => "SHAPE",
    }
}

/// A component's slider rows.
fn shape_rows(shape: &MaskShape) -> Vec<ControlRow> {
    let defaults = MaskShape::of_kind(shape.kind()).unwrap_or(*shape);
    SHAPE_SLIDERS
        .iter()
        .filter_map(|&(id, name, label, step, _)| {
            let value = shape.number(name)?;
            let (_, minimum, maximum) = MaskShape::NUMBERS
                .into_iter()
                .find(|(number, _, _)| *number == name)?;
            let unit = if name == "hue" { "°" } else { "" };
            Some(mask_row(
                id,
                label,
                shape_section(shape),
                (
                    minimum,
                    maximum,
                    step,
                    defaults.number(name).unwrap_or(value),
                ),
                value,
                format!("{value:.0}{unit}"),
                "local",
            ))
        })
        .collect()
}

/// A shape slider's parameter and undo label.
fn shape_control(id: &str) -> Option<(&'static str, &'static str)> {
    SHAPE_SLIDERS
        .iter()
        .find(|slider| slider.0 == id)
        .map(|&(_, name, _, _, label)| (name, label))
}

/// The component of `mask` whose handles the photo shows: `selected`
/// when it is a shape or the brush, else the first that is (ranges have
/// none); 0 for a mask of ranges only.
pub(crate) fn canvas_component(mask: &Mask, selected: usize) -> usize {
    let drawn = |index: usize| mask.component(index).is_some_and(|shape| !shape.is_range());
    if drawn(selected) {
        return selected;
    }
    (0..mask.component_count())
        .find(|&index| drawn(index))
        .unwrap_or(0)
}

/// The mode a new component of `shape` combines by: a range narrows
/// what the mask holds (intersect), a shape or the brush adds to it.
pub(crate) fn default_mode(shape: &MaskShape) -> MaskMode {
    if shape.is_range() {
        MaskMode::Intersect
    } else {
        MaskMode::Add
    }
}

/// The colour range component of `mask` a pick sets: `component` when
/// given, else the selected one when it is a colour range, else the
/// first colour range.
pub(crate) fn colour_component(
    mask: &Mask,
    component: Option<usize>,
    selected: Option<usize>,
) -> Result<usize, String> {
    let colour = |index: usize| {
        mask.component(index)
            .is_some_and(|shape| matches!(shape, MaskShape::Colour { .. }))
    };
    match component {
        Some(index) if colour(index) => Ok(index),
        Some(index) => Err(format!("component {index} is not a colour range")),
        None => selected
            .filter(|&index| colour(index))
            .or_else(|| (0..mask.component_count()).find(|&index| colour(index)))
            .ok_or_else(|| "the mask has no colour range".to_owned()),
    }
}

/// `mask`'s component `component` set to the colour of `rgb` (working
/// RGB; its gain does not matter): its hue and saturation.
pub fn picked(mask: &mut Mask, component: usize, rgb: [f32; 3]) -> bool {
    let (hue, saturation) = image_domain::hue_saturation(rgb);
    let Some(shape) = mask.component(component) else {
        return false;
    };
    let Some(shape) = shape
        .with_number("hue", hue)
        .and_then(|shape| shape.with_number("saturation", saturation * 100.0))
    else {
        return false;
    };
    mask.set_component(component, shape)
}

/// The brush's rows while it is armed: Size (the radius, % of the long
/// side), Feather and Flow.
fn brush_rows(brush: BrushSettings) -> Vec<ControlRow> {
    let size = brush.radius * 100.0;
    vec![
        mask_row(
            "brush.size",
            "Size",
            "BRUSH",
            (
                MIN_BRUSH_RADIUS * 100.0,
                MAX_BRUSH_RADIUS * 100.0,
                0.1,
                BrushStroke::DEFAULT_RADIUS * 100.0,
            ),
            size,
            format!("{size:.1} %"),
            "",
        ),
        mask_row(
            "brush.feather",
            "Feather",
            "BRUSH",
            (0.0, 100.0, 5.0, BrushStroke::DEFAULT_FEATHER),
            brush.feather,
            format!("{:.0}", brush.feather),
            "",
        ),
        mask_row(
            "brush.flow",
            "Flow",
            "BRUSH",
            (0.0, 100.0, 5.0, BrushStroke::DEFAULT_FLOW),
            brush.flow,
            format!("{:.0}", brush.flow),
            "",
        ),
    ]
}

/// `brush` with the row `id` at `value`, or `None` for another row.
fn brush_with(brush: BrushSettings, id: &str, value: f32) -> Option<BrushSettings> {
    let (mut radius, mut feather, mut flow) = (brush.radius, brush.feather, brush.flow);
    match id {
        "brush.size" => radius = value / 100.0,
        "brush.feather" => feather = value,
        "brush.flow" => flow = value,
        _ => return None,
    }
    Some(brush.with(radius, feather, flow, brush.erase))
}

/// SVG path commands of polylines in physical pixels, in logical pixels.
fn path(polylines: impl IntoIterator<Item = Vec<(f64, f64)>>, scale: f64) -> String {
    let mut commands = String::new();
    for line in polylines {
        for (index, (x, y)) in line.iter().enumerate() {
            let verb = if index == 0 { "M" } else { "L" };
            if !commands.is_empty() {
                commands.push(' ');
            }
            commands.push_str(&format!("{verb} {:.1} {:.1}", x / scale, y / scale));
        }
    }
    commands
}

impl Editor {
    pub(crate) fn masking(&self) -> bool {
        self.masks.borrow().is_some()
    }

    pub(crate) fn mask_frame(&self) -> Option<MaskFrame> {
        let scale = self
            .app
            .upgrade()
            .map_or(1.0, |app| f64::from(app.window().scale_factor()));
        Some(MaskFrame::new(
            self.develop.framing()?,
            self.develop.view_state()?,
            scale,
        ))
    }

    /// What the photo shows of each mask (see [`canvas_component`]),
    /// with which component it is.
    fn canvas_components(&self, masks: &[Mask]) -> Vec<usize> {
        let selected = self
            .masks
            .borrow()
            .as_ref()
            .and_then(|session| session.component(masks));
        masks
            .iter()
            .enumerate()
            .map(|(index, mask)| {
                let chosen = selected
                    .filter(|(mask, _)| *mask == index)
                    .map_or(0, |(_, component)| component);
                canvas_component(mask, chosen)
            })
            .collect()
    }

    fn mask_shapes(&self) -> Vec<LocalShape> {
        let masks = self.edits.borrow().masks().to_vec();
        self.canvas_components(&masks)
            .into_iter()
            .zip(&masks)
            .map(|(component, mask)| mask.component(component).unwrap_or(mask.shape).local())
            .collect()
    }

    /// The selected mask and component, while the tool is open.
    pub(crate) fn selected_component(&self) -> Option<(usize, usize)> {
        let masks = self.edits.borrow().masks().to_vec();
        self.masks
            .borrow()
            .as_ref()
            .and_then(|session| session.component(&masks))
    }

    /// Selects `mask` and its `component` (the panel's Components list).
    pub(crate) fn select_mask_component(&self, mask: usize, component: usize) {
        if let Some(session) = self.masks.borrow_mut().as_mut() {
            session.tool.forget_drag();
            session.tool.select(Some(mask));
            session.component = Some((mask, component));
            session.picking = false;
        }
        self.publish_masks();
    }

    /// Arms or disarms Pick: the next press on the photo reads the
    /// selected colour range's colour.
    pub(crate) fn arm_mask_pick(&self, armed: bool) {
        if let Some(session) = self.masks.borrow_mut().as_mut() {
            session.picking = armed;
            if armed {
                session.tool.arm(None);
            }
        }
        self.publish_masks();
    }

    /// Whether Pick is armed.
    pub(crate) fn mask_picking(&self) -> bool {
        self.masks
            .borrow()
            .as_ref()
            .is_some_and(|session| session.picking)
    }

    /// Sets a colour range of mask `index` (see [`colour_component`]) to
    /// the colour around `as_shot` on the photo, as one step.
    pub(crate) fn pick_mask_colour(
        &self,
        index: usize,
        component: Option<usize>,
        as_shot: (f64, f64),
    ) -> Result<(), String> {
        let mut masks = self.edits.borrow().masks().to_vec();
        let mask = masks.get_mut(index).ok_or("no such mask")?;
        let selected = self
            .selected_component()
            .filter(|(mask, _)| *mask == index)
            .map(|(_, component)| component);
        let component = colour_component(mask, component, selected)?;
        let rgb = self.develop.pick_mask_colour(as_shot)?;
        picked(mask, component, rgb);
        self.preview_masks(&masks, Some("Pick Mask Colour"));
        if let Some(session) = self.masks.borrow_mut().as_mut() {
            session.picking = false;
            session.tool.select(Some(index));
            session.component = Some((index, component));
        }
        self.publish_masks();
        Ok(())
    }

    /// The tool's selected mask, while it is open.
    pub(crate) fn selected_mask(&self) -> Option<usize> {
        let count = self.edits.borrow().masks().len();
        self.masks
            .borrow()
            .as_ref()
            .and_then(|session| session.tool.selected(count))
    }

    /// Opens the Masks tool on the open photo, once it is developed (not
    /// while comparing), finishing the crop or spot tool.
    pub(crate) fn open_masks(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        if self.masking() || self.comparing() || !app.get_controls_enabled() {
            return;
        }
        if self.develop.crop_source().is_none() {
            return;
        }
        self.finish_crop_tool();
        self.finish_spots();
        let dropped = self.edits.borrow_mut().cancel_preview();
        if dropped.needs_render() {
            self.apply(Ok(dropped));
        }
        if self.before.get() {
            self.set_before(&app, false);
            self.render(&app);
        }
        let opened_at = self.edits.borrow().undo_seq();
        let mut session = MaskSession::new(opened_at);
        let count = self.edits.borrow().masks().len();
        session.tool.select(count.checked_sub(1));
        *self.masks.borrow_mut() = Some(session);
        app.global::<MaskState>().set_active(true);
        self.publish_masks();
    }

    /// Commits a drag or slider preview in flight as its step; the tool
    /// stays open.
    pub(crate) fn settle_masks(&self) {
        if !self.masking() {
            return;
        }
        self.mask_pointer_up();
        let label = self
            .masks
            .borrow_mut()
            .as_mut()
            .and_then(|session| session.adjusting.take());
        if let Some(label) = label {
            let change = self.edits.borrow_mut().commit(&label);
            self.apply(Ok(change));
        }
    }

    /// Closes the Masks tool, keeping its steps. Returns whether it was
    /// open.
    pub(crate) fn finish_masks(&self) -> bool {
        if !self.masking() {
            return false;
        }
        self.settle_masks();
        self.close_masks();
        true
    }

    /// Closes the Masks tool, undoing its steps.
    pub(crate) fn cancel_masks(&self) {
        if !self.masking() {
            return;
        }
        if self.refuse_paused_edit() {
            return;
        }
        self.settle_masks();
        let opened_at = self
            .masks
            .borrow()
            .as_ref()
            .and_then(|session| session.opened_at);
        let mut change = Change::None;
        {
            let mut edits = self.edits.borrow_mut();
            while edits.undo_seq() > opened_at {
                let before = edits.undo_seq();
                change = edits.undo();
                if edits.undo_seq() >= before {
                    drop(edits);
                    self.apply(Ok(change));
                    return;
                }
            }
        }
        self.close_masks();
        self.apply(Ok(change));
    }

    /// Leaves the tool without recording anything (its edits were
    /// replaced).
    pub(crate) fn close_masks(&self) {
        if self.masks.borrow_mut().take().is_none() {
            return;
        }
        self.develop.set_mask_overlay(None);
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<MaskState>();
            state.set_active(false);
            state.set_masks(ModelRc::default());
            state.set_pins(ModelRc::default());
            state.set_handles(ModelRc::default());
            state.set_controls(ModelRc::default());
            state.set_shape(ModelRc::default());
            state.set_components(ModelRc::default());
            state.set_picking(false);
            state.set_lines("".into());
            state.set_dashes("".into());
            state.set_hatch("".into());
            state.set_armed("".into());
            state.set_cursor("".into());
            app.invoke_focus_current();
        }
    }

    /// Runs `change` on the tool and the masks' shapes; previews the
    /// result, committing it as `commit` when given. Shapes it adds become
    /// new masks with their default names.
    pub(crate) fn change_mask_shapes(
        &self,
        commit: Option<&str>,
        change: impl FnOnce(&mut MaskTool, &mut Vec<LocalShape>) -> bool,
    ) -> bool {
        let mut masks = self.edits.borrow().masks().to_vec();
        let components = self.canvas_components(&masks);
        let before = self.mask_shapes();
        let mut shapes = before.clone();
        let changed = {
            let mut session = self.masks.borrow_mut();
            let Some(session) = session.as_mut() else {
                return false;
            };
            change(&mut session.tool, &mut shapes)
        };
        if changed {
            for (index, shape) in shapes.iter().enumerate().take(MAX_MASKS) {
                let shape_value = MaskShape::from_local(*shape);
                match before.get(index) {
                    Some(old) if old == shape => {}
                    Some(_) => {
                        masks[index].set_component(components[index], shape_value);
                    }
                    None => {
                        let name = default_mask_name(&masks, &shape_value);
                        masks.push(Mask::new(name, shape_value));
                    }
                }
            }
            self.preview_masks(&masks, commit);
        }
        self.publish_masks();
        changed
    }

    /// Previews `masks`, committing them as `commit` when given.
    fn preview_masks(&self, masks: &[Mask], commit: Option<&str>) {
        let change = {
            let mut edits = self.edits.borrow_mut();
            let preview = edits.preview_masks(masks);
            match commit {
                Some(label) => match edits.commit(label) {
                    Change::None => preview,
                    committed => committed,
                },
                None => preview,
            }
        };
        self.apply(Ok(change));
    }

    /// Mirrors the tool and the masks into `MaskState`, and the tint into
    /// the view.
    pub(crate) fn publish_masks(&self) {
        self.sync_mask_overlay();
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<MaskState>();
        let masks = self.edits.borrow().masks().to_vec();
        state.set_has_masks(!masks.is_empty());
        state.set_count(i32::try_from(masks.len()).unwrap_or_default());
        let session = self.masks.borrow();
        let Some(session) = session.as_ref() else {
            return;
        };
        let selected = session.tool.selected(masks.len());
        let items: Vec<MaskItem> = masks
            .iter()
            .enumerate()
            .map(|(index, mask)| MaskItem {
                name: mask.name.as_str().into(),
                kind: mask.shape.kind().into(),
                label: if mask.is_combined() {
                    "Combined"
                } else {
                    mask.shape.label()
                }
                .into(),
                visible: mask.visible,
                invert: mask.invert,
                renders: mask.renders(),
                selected: selected == Some(index),
            })
            .collect();
        state.set_max_count(i32::try_from(MAX_MASKS).unwrap_or_default());
        set_rows(state.get_masks(), items, |rows| state.set_masks(rows));
        state.set_selected(selected.map_or(-1, |index| i32::try_from(index).unwrap_or(-1)));
        state.set_armed(session.tool.armed().map_or("", MaskKind::id).into());
        state.set_overlay(self.mask_overlay_kept.get());
        let brush = session.tool.brush();
        state.set_erase(brush.erase);
        set_rows(
            state.get_brush(),
            if session.tool.armed() == Some(MaskKind::Brush) {
                brush_rows(brush)
            } else {
                Vec::new()
            },
            |rows| state.set_brush(rows),
        );
        let component = session.component(&masks);
        state.set_picking(session.picking);
        match component.map(|(index, component)| (&masks[index], component)) {
            Some((mask, component)) => {
                state.set_selected_name(mask.name.as_str().into());
                state.set_invert(mask.invert);
                state.set_selected_visible(mask.visible);
                let process = self.edits.borrow().process_version();
                set_rows(state.get_controls(), edit_rows(mask, process), |rows| {
                    state.set_controls(rows);
                });
                let shape = mask.component(component).unwrap_or(mask.shape);
                set_rows(state.get_shape(), shape_rows(&shape), |rows| {
                    state.set_shape(rows);
                });
                state.set_shape_heading(shape_section(&shape).into());
                state.set_component(i32::try_from(component).unwrap_or_default());
                state.set_pickable(matches!(shape, MaskShape::Colour { .. }));
                state.set_can_add_component(mask.components.len() < image_domain::MAX_PARTS);
                state.set_has_brush(mask.has_brush());
                let items: Vec<MaskComponentItem> = (0..mask.component_count())
                    .filter_map(|index| {
                        let shape = mask.component(index)?;
                        Some(MaskComponentItem {
                            kind: shape.kind().into(),
                            label: shape.label().into(),
                            mode: mask.component_mode(index).map_or("", MaskMode::name).into(),
                            selected: index == component,
                        })
                    })
                    .collect();
                set_rows(state.get_components(), items, |rows| {
                    state.set_components(rows);
                });
                crate::mask_presets::publish_rows(&app, self, Some(mask.edits));
            }
            None => {
                state.set_selected_name("".into());
                state.set_invert(false);
                state.set_selected_visible(true);
                set_rows(state.get_controls(), Vec::new(), |rows| {
                    state.set_controls(rows)
                });
                set_rows(state.get_shape(), Vec::new(), |rows| state.set_shape(rows));
                state.set_shape_heading("".into());
                set_rows(state.get_components(), Vec::new(), |rows| {
                    state.set_components(rows);
                });
                state.set_component(0);
                state.set_pickable(false);
                crate::mask_presets::publish_rows(&app, self, None);
            }
        }
        let shapes = self.mask_shapes();
        let frame = self.mask_frame();
        let (marks, scale) = frame.as_ref().map_or((Vec::new(), 1.0), |frame| {
            (session.tool.marks(&shapes, frame), frame.scale_factor())
        });
        publish_marks(&state, &marks, scale);
        let outline = frame
            .zip(session.hover)
            .map(|(frame, at)| path(session.tool.brush_outline(&frame, at), scale))
            .unwrap_or_default();
        state.set_brush_outline(outline.into());
    }

    /// Shows the selected mask's tint while the tool is open and Option is
    /// held or O keeps it on.
    fn sync_mask_overlay(&self) {
        let overlay = self.masks.borrow().as_ref().and_then(|session| {
            if !(session.held || self.mask_overlay_kept.get()) {
                return None;
            }
            let masks = self.edits.borrow();
            let mask = masks
                .masks()
                .get(session.tool.selected(masks.masks().len())?)?;
            let colour = self.app.upgrade().map_or([1.0, 0.0, 0.0, 0.5], |app| {
                let colour = app.global::<Palette>().get_mask_overlay();
                [
                    f32::from(colour.red()) / 255.0,
                    f32::from(colour.green()) / 255.0,
                    f32::from(colour.blue()) / 255.0,
                    f32::from(colour.alpha()) / 255.0,
                ]
            });
            Some(MaskOverlay {
                shape: mask.shape.local(),
                invert: mask.invert,
                colour,
                parts: mask.local_parts(),
            })
        });
        if overlay != self.develop.mask_overlay() {
            self.develop.set_mask_overlay(overlay);
        }
        if let Some(app) = self.app.upgrade() {
            app.global::<MaskState>().set_tinted(overlay.is_some());
        }
    }

    /// Option (Alt) held or let go, or a mask slider's Option-drag.
    pub(crate) fn set_mask_held(&self, held: bool) {
        let changed = self.masks.borrow_mut().as_mut().is_some_and(|session| {
            let changed = session.held != held;
            session.held = held;
            changed
        });
        if changed {
            self.sync_mask_overlay();
        }
    }

    /// O: keeps the tint on (for the app session, not per photo), or
    /// sets it.
    pub(crate) fn set_mask_overlay_kept(&self, kept: Option<bool>) {
        let kept = kept.unwrap_or(!self.mask_overlay_kept.get());
        self.mask_overlay_kept.set(kept);
        self.publish_masks();
    }

    /// L or E (or an add button): the next drag draws `kind`; again, or
    /// `None`, disarms.
    pub(crate) fn arm_mask(&self, kind: Option<MaskKind>) {
        if let Some(session) = self.masks.borrow_mut().as_mut() {
            session.tool.arm(kind);
        }
        self.publish_masks();
    }

    /// The brush's settings for the next stroke (a key, a Brush row or
    /// `develop.mask.brush`).
    pub(crate) fn set_mask_brush(&self, brush: BrushSettings) {
        if let Some(session) = self.masks.borrow_mut().as_mut() {
            session.tool.set_brush(brush);
        }
        self.publish_masks();
    }

    pub(crate) fn select_mask(&self, index: Option<usize>) {
        if let Some(session) = self.masks.borrow_mut().as_mut() {
            session.tool.select(index);
            session.tool.forget_drag();
        }
        self.publish_masks();
    }

    /// A mask added, removed or moved in the list by a command: the
    /// tool's selection follows it.
    pub(crate) fn masks_replaced(&self, selected: Option<usize>) {
        if let Some(session) = self.masks.borrow_mut().as_mut() {
            session.tool.forget_drag();
            session.tool.select(selected);
        }
        self.publish_masks();
    }

    /// A press on the photo; whether the tool takes it (else the view
    /// zooms or pans).
    fn mask_pointer_down(&self, screen: (f64, f64)) -> bool {
        self.develop.hover(screen);
        if let Some(app) = self.app.upgrade() {
            app.invoke_focus_current();
        }
        let Some(frame) = self.mask_frame() else {
            return false;
        };
        if self.mask_picking() {
            let size = frame.size();
            let at = frame
                .to_as_shot(screen)
                .map(|(x, y)| (x / size.0, y / size.1));
            if let (Some(at), Some((index, component))) = (at, self.selected_component()) {
                let selected = self.edits.borrow().masks()[index]
                    .component(component)
                    .is_some_and(|shape| matches!(shape, MaskShape::Colour { .. }));
                let result = self.pick_mask_colour(index, selected.then_some(component), at);
                if let (Err(error), Some(app)) = (result, self.app.upgrade()) {
                    app.set_status_label(error.into());
                }
            }
            return true;
        }
        let shapes = self.mask_shapes();
        let taken = self
            .masks
            .borrow_mut()
            .as_mut()
            .is_some_and(|session| session.tool.pointer_down(&shapes, &frame, screen));
        self.publish_masks();
        taken
    }

    fn mask_pointer_move(&self, screen: (f64, f64), shift: bool) {
        self.develop.hover(screen);
        if let Some(session) = self.masks.borrow_mut().as_mut() {
            session.hover = Some(screen);
        }
        let Some(frame) = self.mask_frame() else {
            return;
        };
        let dragging = self
            .masks
            .borrow()
            .as_ref()
            .is_some_and(|session| session.tool.is_dragging());
        if dragging {
            self.change_mask_shapes(None, |tool, shapes| {
                tool.pointer_move(shapes, &frame, screen, shift)
            });
        } else if self.masks.borrow().as_ref().and_then(MaskSession::armed) == Some(MaskKind::Brush)
        {
            // The outline follows the pointer.
            self.publish_masks();
        }
        self.mask_hover(&frame, screen);
    }

    /// The pointer shape over the photo: a part of a mask, the drawing
    /// crosshair, or "" (the view's).
    fn mask_hover(&self, frame: &MaskFrame, screen: (f64, f64)) {
        let shapes = self.mask_shapes();
        let cursor = self.masks.borrow().as_ref().map(|session| {
            if session.picking {
                return "pick";
            }
            if session.tool.armed() == Some(MaskKind::Brush) {
                return "brush";
            }
            if session.tool.armed().is_some() {
                return "draw";
            }
            session
                .tool
                .hit(&shapes, frame, screen)
                .map_or("", |hit| hit.cursor(&shapes, frame, screen))
        });
        if let (Some(app), Some(cursor)) = (self.app.upgrade(), cursor) {
            app.global::<MaskState>().set_cursor(cursor.into());
        }
    }

    fn mask_pointer_up(&self) {
        let dragging = self
            .masks
            .borrow()
            .as_ref()
            .is_some_and(|session| session.tool.is_dragging());
        if !dragging {
            return;
        }
        let Some(frame) = self.mask_frame() else {
            if let Some(session) = self.masks.borrow_mut().as_mut() {
                session.tool.forget_drag();
            }
            return;
        };
        let mut label = None;
        self.change_mask_shapes(None, |tool, shapes| {
            let before = shapes.clone();
            let release = tool.pointer_up(shapes, &frame);
            label = release.label();
            // A stroke's release commits its live strokes.
            *shapes != before
        });
        match label {
            Some(label) => {
                let change = self.edits.borrow_mut().commit(label);
                self.apply(Ok(change));
            }
            None => self.publish_masks(),
        }
    }

    /// A mask slider (Amount, an edit, Feather or Roundness) of the
    /// selected mask: a preview while `commit` is false (a drag), else one
    /// step.
    pub(crate) fn adjust_mask(&self, id: &str, value: f32, commit: bool) {
        let brush = self.masks.borrow().as_ref().map(MaskSession::brush);
        if let Some(brush) = brush.and_then(|brush| brush_with(brush, id, value)) {
            self.set_mask_brush(brush);
            return;
        }
        let Some((index, component)) = self.selected_component() else {
            return;
        };
        let mut masks = self.edits.borrow().masks().to_vec();
        let mask = &mut masks[index];
        let label = if let Some(control) = mask_control(id) {
            let Some(value) = control.normalize(value) else {
                return;
            };
            control.store(mask, value);
            format!("Mask {}", control.label)
        } else if let Some((name, label)) = shape_control(id) {
            let Some(shape) = mask
                .component(component)
                .and_then(|shape| shape.with_number(name, value.round()))
            else {
                return;
            };
            mask.set_component(component, shape);
            label.to_owned()
        } else {
            return;
        };
        if let Some(session) = self.masks.borrow_mut().as_mut() {
            session.adjusting = (!commit).then(|| label.clone());
        }
        self.preview_masks(&masks, commit.then_some(label.as_str()));
        self.publish_masks();
    }

    /// A mask slider released: commits its preview.
    pub(crate) fn mask_slider_released(&self) {
        let label = self
            .masks
            .borrow_mut()
            .as_mut()
            .and_then(|session| session.adjusting.take());
        if let Some(label) = label {
            let change = self.edits.borrow_mut().commit(&label);
            self.apply(Ok(change));
        }
        self.publish_masks();
    }

    /// A mask slider double-clicked: back to its default as one step.
    pub(crate) fn reset_mask_control(&self, id: &str) {
        let defaults = BrushSettings::default();
        let brush = match id {
            "brush.size" => Some(defaults.radius * 100.0),
            "brush.feather" => Some(defaults.feather),
            "brush.flow" => Some(defaults.flow),
            _ => None,
        };
        if let Some(value) = brush {
            self.adjust_mask(id, value, true);
            return;
        }
        let default = mask_control(id).map(|control| control.default).or_else(|| {
            let (name, _) = shape_control(id)?;
            let (index, component) = self.selected_component()?;
            let shape = self.edits.borrow().masks()[index].component(component)?;
            MaskShape::of_kind(shape.kind())?.number(name)
        });
        if let Some(default) = default {
            self.adjust_mask(id, default, true);
        }
    }

    /// The Masks tool for `ui.inspect`: the selection, the drawing mode,
    /// whether a drag is in flight and the tint shows, and each mask's
    /// marks on screen (physical viewport pixels).
    pub fn inspect_mask_tool(&self) -> Option<serde_json::Value> {
        let session = self.masks.borrow();
        let session = session.as_ref()?;
        let shapes = self.mask_shapes();
        let round = |value: f64| (value * 10.0).round() / 10.0;
        let point = |(x, y): (f64, f64)| serde_json::json!([round(x), round(y)]);
        let marks = self
            .mask_frame()
            .map(|frame| session.tool.marks(&shapes, &frame))
            .unwrap_or_default();
        let on_screen: Vec<serde_json::Value> = marks
            .iter()
            .map(|mark| {
                serde_json::json!({
                    "pin": mark.pin.map(point),
                    "handles": mark.handles.iter().copied().map(point).collect::<Vec<_>>(),
                    "lines": mark.solid.len() + mark.dashed.len(),
                })
            })
            .collect();
        let masks = self.edits.borrow().masks().to_vec();
        Some(serde_json::json!({
            "selected": session.tool.selected(shapes.len()),
            "component": session.component(&masks).map(|(_, component)| component),
            "picking": session.picking,
            "mode": session.tool.armed().map(MaskKind::id),
            "dragging": session.tool.is_dragging(),
            "painting": session.tool.is_painting(),
            "brush": inspect_brush(session.tool.brush()),
            "overlay": {
                "kept": self.mask_overlay_kept.get(),
                "held": session.held,
                "shown": self.develop.mask_overlay().is_some(),
            },
            "on_screen": on_screen,
        }))
    }
}

/// The brush's settings for `ui.inspect`: the radius a fraction of the
/// as-shot long side.
fn inspect_brush(brush: BrushSettings) -> serde_json::Value {
    serde_json::json!({
        "radius": brush.radius,
        "feather": brush.feather,
        "flow": brush.flow,
        "erase": brush.erase,
    })
}

/// The overlay's pins, handles and lines, for `MaskState`.
fn publish_marks(state: &MaskState, marks: &[MaskMarks], scale: f64) {
    let pin = |(x, y): (f64, f64), selected| MaskPin {
        x: x as f32,
        y: y as f32,
        selected,
    };
    let pins: Vec<MaskPin> = marks
        .iter()
        .filter_map(|mark| mark.pin.map(|at| pin(at, mark.selected)))
        .collect();
    let chosen = marks.iter().find(|mark| mark.selected);
    let handles: Vec<MaskPin> = chosen
        .map(|mark| mark.handles.iter().map(|at| pin(*at, true)).collect())
        .unwrap_or_default();
    let (lines, dashed, hatch) = chosen.map_or_else(Default::default, |mark| {
        let dashed = mark
            .dashed
            .iter()
            .flat_map(|line| dashes(line, DASH * scale, GAP * scale));
        let hatch = mark.hatch.iter().map(|(a, b)| vec![*a, *b]);
        (
            path(mark.solid.iter().cloned(), scale),
            path(dashed, scale),
            path(hatch, scale),
        )
    });
    let pivot = chosen.and_then(|mark| mark.pin).unwrap_or_default();
    state.set_pins(ModelRc::new(VecModel::from(pins)));
    state.set_handles(ModelRc::new(VecModel::from(handles)));
    state.set_lines(lines.into());
    state.set_dashes(dashed.into());
    state.set_hatch(hatch.into());
    state.set_pivot_x(pivot.0 as f32);
    state.set_pivot_y(pivot.1 as f32);
}

/// Shows `rows` in the model `current`, changing only the rows that differ
/// (#226): replacing the model would recreate its sliders, so one being
/// dragged would lose the pointer after its first move. A model that is
/// not a `VecModel` (the empty default) is replaced through `set`.
pub(crate) fn set_rows<T: Clone + PartialEq + 'static>(
    current: ModelRc<T>,
    rows: Vec<T>,
    set: impl FnOnce(ModelRc<T>),
) {
    let Some(model) = current.as_any().downcast_ref::<VecModel<T>>() else {
        set(ModelRc::new(VecModel::from(rows)));
        return;
    };
    for (index, row) in rows.iter().enumerate() {
        if index >= model.row_count() {
            model.push(row.clone());
        } else if model.row_data(index).as_ref() != Some(row) {
            model.set_row_data(index, row.clone());
        }
    }
    while model.row_count() > rows.len() {
        model.remove(model.row_count() - 1);
    }
}

/// Routes `MaskState` callbacks to `editor`.
pub fn install_callbacks(app: &AppWindow, editor: &Rc<Editor>) {
    let state = app.global::<MaskState>();
    let weak = Rc::downgrade(editor);
    state.on_pointer_down(move |x, y| {
        weak.upgrade()
            .is_some_and(|editor| editor.mask_pointer_down((f64::from(x), f64::from(y))))
    });
    let weak = Rc::downgrade(editor);
    state.on_pointer_move(move |x, y, shift| {
        if let Some(editor) = weak.upgrade() {
            editor.mask_pointer_move((f64::from(x), f64::from(y)), shift);
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_pointer_up(move |_, _| {
        if let Some(editor) = weak.upgrade() {
            editor.mask_pointer_up();
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_option(move |held| {
        if let Some(editor) = weak.upgrade() {
            editor.set_mask_held(held);
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_control_changed(move |id, value| {
        if let Some(editor) = weak.upgrade() {
            editor.adjust_mask(&id, value, false);
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_control_released(move |_| {
        if let Some(editor) = weak.upgrade() {
            editor.mask_slider_released();
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_control_reset(move |id| {
        if let Some(editor) = weak.upgrade() {
            editor.reset_mask_control(&id);
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_rename(move |index, name| {
        let Some(editor) = weak.upgrade() else {
            return;
        };
        let Ok(index) = usize::try_from(index) else {
            return;
        };
        let mut masks = editor.edits.borrow().masks().to_vec();
        let name = name.trim();
        let Some(mask) = masks.get_mut(index) else {
            return;
        };
        if name.is_empty() || mask.name == name {
            return;
        }
        mask.name = name.to_owned();
        editor.preview_masks(&masks, Some("Rename Mask"));
        editor.publish_masks();
    });
}

/// A component's shape for `ui.inspect`, into `json`: points in the
/// as-shot frame (fractions of its width and height), radii fractions of
/// its long side, a brush's strokes, a range's values.
fn inspect_shape(shape: &MaskShape, json: &mut serde_json::Value) {
    json["kind"] = shape.kind().into();
    match *shape {
        MaskShape::Linear { start, end } => {
            json["start"] = serde_json::json!({ "x": start.x, "y": start.y });
            json["end"] = serde_json::json!({ "x": end.x, "y": end.y });
        }
        MaskShape::Radial { centre, radius, .. } => {
            json["centre"] = serde_json::json!({ "x": centre.x, "y": centre.y });
            json["radius"] = serde_json::json!({ "x": radius.x, "y": radius.y });
        }
        MaskShape::Brush { strokes } => {
            let strokes = strokes.strokes();
            json["strokes"] = strokes
                .iter()
                .map(|stroke| {
                    serde_json::json!({
                        "points": stroke.points.len(),
                        "radius": stroke.radius,
                        "feather": stroke.feather,
                        "flow": stroke.flow,
                        "erase": stroke.erase,
                    })
                })
                .collect::<Vec<_>>()
                .into();
        }
        MaskShape::Luminance { .. } | MaskShape::Colour { .. } => {}
    }
    for (name, _, _) in MaskShape::NUMBERS {
        if let Some(value) = shape.number(name) {
            json[name] = value.into();
        }
    }
}

/// Each mask, in application order: its name, kind and shape (see
/// [`inspect_shape`]; a combined mask's `components`, each but the first
/// with its `mode`), amount, inversion, visibility and edits, and whether
/// it renders.
pub fn inspect_masks(masks: &[Mask]) -> Vec<serde_json::Value> {
    masks
        .iter()
        .map(|mask| {
            let mut json = serde_json::json!({
                "name": mask.name,
                "kind": mask.kind(),
                "visible": mask.visible,
                "amount": mask.amount,
                "invert": mask.invert,
                "renders": mask.renders(),
            });
            if mask.is_combined() {
                json["components"] = (0..mask.component_count())
                    .filter_map(|index| {
                        let shape = mask.component(index)?;
                        let mut component = serde_json::json!({});
                        if let Some(mode) = mask.component_mode(index) {
                            component["mode"] = mode.name().into();
                        }
                        inspect_shape(&shape, &mut component);
                        Some(component)
                    })
                    .collect::<Vec<_>>()
                    .into();
            } else {
                inspect_shape(&mask.shape, &mut json);
            }
            json["edits"] = MASK_EDITS
                .iter()
                .map(|control| {
                    (
                        control.id.as_str().trim_start_matches("mask.").to_owned(),
                        serde_json::Value::from(control.get(mask)),
                    )
                })
                .collect::<serde_json::Map<_, _>>()
                .into();
            json
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use develop_settings::{MaskEdits, MaskPoint};

    use super::*;

    /// Texture and Clarity close the edits under their own heading, and
    /// need the spatial stage's process, as the global ones do.
    #[test]
    fn presence_rows_follow_colour_and_need_process_six() {
        let mask = Mask::new("Radial 1", MaskShape::RADIAL);
        let rows = edit_rows(&mask, ProcessVersion::LATEST);
        let ids: Vec<_> = rows.iter().map(|row| row.id.to_string()).collect();
        assert_eq!(
            &ids[ids.len() - 3..],
            ["mask.saturation", "mask.texture", "mask.clarity"]
        );
        for row in &rows[rows.len() - 2..] {
            assert_eq!(row.section, "PRESENCE");
            assert!(row.enabled && row.needs_process == 0, "{}", row.id);
        }
        for (process, needs) in [(ProcessVersion::V5, 6), (ProcessVersion::V6, 0)] {
            let rows = edit_rows(&mask, process);
            for row in &rows {
                let presence = row.section == "PRESENCE";
                let expected = if presence { needs } else { 0 };
                assert_eq!(row.needs_process, expected, "{process:?} {}", row.id);
                assert_eq!(row.enabled, expected == 0, "{process:?} {}", row.id);
            }
        }
    }

    #[test]
    fn masks_are_inspected_with_every_value() {
        let masks = [
            Mask {
                edits: MaskEdits {
                    exposure: -0.5,
                    ..MaskEdits::default()
                },
                ..Mask::new(
                    "Sky",
                    MaskShape::Linear {
                        start: MaskPoint::new(0.5, 0.0),
                        end: MaskPoint::new(0.5, 0.5),
                    },
                )
            },
            Mask::new("Radial 1", MaskShape::RADIAL),
        ];
        let json = serde_json::Value::from(inspect_masks(&masks));
        assert_eq!(
            json,
            serde_json::json!([
                {
                    "name": "Sky", "kind": "linear", "visible": true, "amount": 100.0,
                    "invert": false, "renders": true,
                    "start": { "x": 0.5, "y": 0.0 }, "end": { "x": 0.5, "y": 0.5 },
                    "edits": { "exposure": -0.5, "contrast": 0.0, "highlights": 0.0,
                               "shadows": 0.0, "temperature": 0.0, "tint": 0.0, "saturation": 0.0,
                               "texture": 0.0, "clarity": 0.0 },
                },
                {
                    "name": "Radial 1", "kind": "radial", "visible": true, "amount": 100.0,
                    "invert": false, "renders": false,
                    "centre": { "x": 0.5, "y": 0.5 }, "radius": { "x": 0.125, "y": 0.125 },
                    "angle": 0.0, "feather": 50.0, "roundness": 100.0,
                    "edits": { "exposure": 0.0, "contrast": 0.0, "highlights": 0.0,
                               "shadows": 0.0, "temperature": 0.0, "tint": 0.0, "saturation": 0.0,
                               "texture": 0.0, "clarity": 0.0 },
                },
            ])
        );
    }

    #[test]
    fn a_combined_mask_is_inspected_component_by_component() {
        let mut mask = Mask::new("Sky", MaskShape::LINEAR);
        assert!(mask.add_component(MaskMode::Intersect, MaskShape::LUMINANCE));
        assert!(mask.add_component(MaskMode::Subtract, MaskShape::COLOUR));
        let json = serde_json::Value::from(inspect_masks(&[mask.clone()]));
        assert_eq!(json[0]["kind"], "combined");
        assert_eq!(
            json[0]["components"],
            serde_json::json!([
                { "kind": "linear", "start": { "x": 0.5, "y": 0.0 }, "end": { "x": 0.5, "y": f64::from(0.35_f32) } },
                { "mode": "intersect", "kind": "luminance", "low": 50.0, "high": 100.0, "feather": 30.0 },
                { "mode": "subtract", "kind": "colour", "hue": 220.0, "saturation": 40.0,
                  "range": 30.0, "feather": 30.0 },
            ])
        );
        // The photo shows the linear's handles whichever range is selected.
        assert_eq!(canvas_component(&mask, 1), 0);
        assert_eq!(canvas_component(&mask, 2), 0);
        let ranges = Mask::new("Bright", MaskShape::LUMINANCE);
        assert_eq!(canvas_component(&ranges, 0), 0);
        assert_eq!(colour_component(&mask, None, Some(1)), Ok(2));
        assert_eq!(colour_component(&mask, None, Some(2)), Ok(2));
        assert!(colour_component(&mask, Some(1), None).is_err());
        assert!(colour_component(&ranges, None, None).is_err());
        // A pick sets the hue and saturation of the colour read.
        assert!(picked(&mut mask, 2, [0.2, 0.3, 0.6]));
        let (hue, saturation) = image_domain::hue_saturation([0.2, 0.3, 0.6]);
        let shape = mask.component(2).expect("colour");
        assert_eq!(shape.number("hue"), Some(hue));
        assert_eq!(shape.number("saturation"), Some(saturation * 100.0));
        let rows = shape_rows(&shape);
        let ids: Vec<_> = rows.iter().map(|row| row.id.to_string()).collect();
        assert_eq!(
            ids,
            [
                "mask.hue",
                "mask.colour_saturation",
                "mask.range",
                "mask.feather"
            ]
        );
        assert!(rows.iter().all(|row| row.section == "COLOUR RANGE"));
        let rows = shape_rows(&MaskShape::RADIAL);
        let ids: Vec<_> = rows.iter().map(|row| row.id.to_string()).collect();
        assert_eq!(ids, ["mask.feather", "mask.roundness"]);
        assert_eq!(rows[0].default_value, 50.0);
        assert_eq!(shape_rows(&MaskShape::LUMINANCE)[2].default_value, 30.0);
        assert!(shape_rows(&MaskShape::LINEAR).is_empty());
    }
}
