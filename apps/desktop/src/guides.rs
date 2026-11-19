//! Guided perspective in the crop tool (#129).
//!
//! In guided mode (G, or the toolbar's Guided button) a drag over the photo
//! draws a guide: up to two along things that should be plumb and two
//! along things that should be level. Each guide is classed by the axis it
//! is closer to on screen when it is drawn, like the ruler's line (#120).
//! After every change Vertical, Horizontal and the straighten angle are
//! solved so the guides lie along their axes ([`image_domain::solve_guides`],
//! which documents what each set of guides solves) and previewed live:
//! dragging a guide's end re-solves as it moves. Dragging an end off the
//! photo, or Backspace, deletes a guide (the one last drawn or grabbed).
//!
//! Like every crop tool change the result is a preview: Done commits it with
//! the crop as one "Crop" undo step, Cancel drops it. Esc leaves guided mode
//! and keeps the correction.
//!
//! The guides are kept with the photo's edit (#136,
//! [`develop_settings::PerspectiveGuides`]): Done commits them with the
//! correction (adding, moving or deleting a guide is part of the same
//! "Crop" step, and undo takes it back), and opening the crop tool again,
//! in this session or a later one, shows them as they were, without
//! solving; the next change to them solves again. They stay when Vertical,
//! Horizontal, Distortion, the lens profile or the angle is set by slider or
//! checkbox afterwards, in the crop tool too (#170; they no longer lie along
//! their axes then, which shows). The crop tool's Reset Crop, Reset
//! Geometry (#169) and Reset All drop them, and so does pasting other
//! framing values; copy, paste and sync never carry them.
//!
//! Guides are kept in the *as-shot* frame (the photo with its EXIF
//! orientation, before the user's turns and flip and any correction,
//! normalised), so they stay on the photo's content while the correction
//! under them changes and when it is turned or flipped. They are mapped
//! into the oriented frame ([`CropTool::as_shot_to_oriented`]) to solve,
//! and drawn by mapping their ends on to tool pixels through the current
//! warp ([`CropTool::oriented_to_tool`]); a guide's axis turns with the
//! photo. The pointer is mapped back with [`CropTool::tool_to_oriented`]
//! and [`CropTool::oriented_to_as_shot`].

use std::rc::Rc;

use develop_pyramid::{CropTool, ViewState};
use develop_settings::{GuideBase, PerspectiveGuide, PerspectiveGuides};
use image_domain::{
    Guide, GuideAxis, GuideError, GuidedSolution, MAX_GUIDES_PER_AXIS, solve_guides,
};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::ruler::{Axis, Line, LineDrawing};
use crate::{AppWindow, Editor, GuideLine, GuidesState};

/// A drag shorter than this on screen, in logical pixels, is a click and
/// draws no guide.
const MIN_LENGTH: f64 = 6.0;
/// How near an end, in logical pixels, grabs it.
const END_REACH: f64 = 10.0;

/// One end of a guide.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum End {
    Start,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Gesture {
    /// A new guide, in tool pixels.
    Drawing(LineDrawing),
    /// An end of guide `index` follows the pointer (tool pixels); `off`
    /// while it is off the photo, where releasing deletes the guide.
    Moving {
        index: usize,
        end: End,
        before: PerspectiveGuide,
        pointer: (f64, f64),
        off: bool,
    },
}

/// What the last solve said.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Outcome {
    #[default]
    None,
    Solved(GuidedSolution),
    Failed(GuideError),
    /// A guide of an axis that already has two was not added.
    Full(GuideAxis),
    /// The guides are shown as they were kept (#136): restored with the
    /// edit, or carried through a quarter turn or flip. Nothing was solved
    /// from them yet; moving, adding or deleting one solves again.
    Kept,
}

/// A guide as the overlay draws it, in tool pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShownGuide {
    pub start: (f64, f64),
    pub end: (f64, f64),
    pub axis: GuideAxis,
    pub selected: bool,
    /// Being dragged off the photo: releasing deletes it.
    pub deleting: bool,
}

/// The guides of one crop tool session, as shot (#136): restored from the
/// edit when the tool opens and committed with it when it closes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GuideSession {
    active: bool,
    guides: Vec<PerspectiveGuide>,
    selected: Option<usize>,
    gesture: Option<Gesture>,
    /// The values before the first guide, as shot: what is kept of them
    /// where the guides solve nothing, and what deleting every guide
    /// returns to.
    base: Option<GuideBase>,
    outcome: Outcome,
}

impl GuideSession {
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// The guides as shot.
    pub fn guides(&self) -> &[PerspectiveGuide] {
        &self.guides
    }

    pub const fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub const fn outcome(&self) -> Outcome {
        self.outcome
    }

    /// Turns guided mode on.
    pub fn enter(&mut self) {
        self.active = true;
    }

    /// Leaves guided mode, ending a gesture as Esc does; the guides stay
    /// for when it is entered again. Returns whether `tool` changed.
    pub fn leave(&mut self, tool: &mut CropTool) -> bool {
        let changed = self.cancel_gesture(tool);
        self.active = false;
        changed
    }

    /// Forgets every guide (the crop was reset under them), keeping the
    /// correction and whether guided mode is on.
    pub fn forget(&mut self) {
        let active = self.active;
        *self = Self::default();
        self.active = active;
    }

    /// Shows `kept` (the photo's guides, from its edit) without solving:
    /// the values stay as they are until a guide moves.
    pub fn restore(&mut self, kept: &PerspectiveGuides) {
        *self = Self::default();
        if kept.is_empty() {
            return;
        }
        self.guides = kept.guides().to_vec();
        self.base = Some(kept.base());
        self.outcome = Outcome::Kept;
    }

    /// The guides to keep with the edit; none when there are none.
    pub fn kept(&self) -> PerspectiveGuides {
        match self.base {
            Some(base) if !self.guides.is_empty() => {
                PerspectiveGuides::new(self.guides.iter().copied(), base)
            }
            _ => PerspectiveGuides::default(),
        }
    }

    /// The photo turned or flipped under the guides, or a correction set by
    /// a Develop control in the crop tool (#170): they stay on its content
    /// (they are kept as shot), shown as kept until one moves.
    pub fn turned(&mut self, tool: &mut CropTool) {
        self.cancel_gesture(tool);
        if !self.guides.is_empty() {
            self.outcome = Outcome::Kept;
        }
    }

    /// `guide` in the oriented frame `tool` solves in: its ends in oriented
    /// pixels, its axis as the turned photo shows it.
    fn oriented(tool: &CropTool, guide: &PerspectiveGuide) -> Guide {
        Guide {
            axis: Self::shown_axis(tool, guide.axis),
            start: tool.as_shot_to_oriented(guide.start),
            end: tool.as_shot_to_oriented(guide.end),
        }
    }

    /// The axis an as-shot `axis` lies along on `tool`'s turned photo; the
    /// same map takes it back.
    fn shown_axis(tool: &CropTool, axis: GuideAxis) -> GuideAxis {
        if tool.turns_axes() {
            axis.turned()
        } else {
            axis
        }
    }

    /// The guide end within `reach` tool pixels of `at`, nearest first.
    pub fn hit(&self, tool: &CropTool, at: (f64, f64), reach: f64) -> Option<(usize, End)> {
        let mut best: Option<(f64, usize, End)> = None;
        for (index, guide) in self.guides.iter().enumerate() {
            let guide = Self::oriented(tool, guide);
            for (end, point) in [(End::Start, guide.start), (End::End, guide.end)] {
                let Some(shown) = tool.oriented_to_tool(point) else {
                    continue;
                };
                let distance = (shown.0 - at.0).hypot(shown.1 - at.1);
                if distance <= reach && best.is_none_or(|(nearest, ..)| distance < nearest) {
                    best = Some((distance, index, end));
                }
            }
        }
        best.map(|(_, index, end)| (index, end))
    }

    /// A press at `at` (tool pixels) grabs a guide end within `reach`, or
    /// starts a new guide.
    pub fn press(&mut self, tool: &CropTool, at: (f64, f64), reach: f64) {
        self.gesture = Some(match self.hit(tool, at, reach) {
            Some((index, end)) => {
                self.selected = Some(index);
                Gesture::Moving {
                    index,
                    end,
                    before: self.guides[index],
                    pointer: at,
                    off: false,
                }
            }
            None => {
                let mut drawing = LineDrawing::default();
                drawing.begin(at);
                Gesture::Drawing(drawing)
            }
        });
    }

    /// The pointer moved to `at` (tool pixels) while pressed. Returns
    /// whether `tool` changed (a moved end re-solves).
    pub fn drag(&mut self, tool: &mut CropTool, at: (f64, f64)) -> bool {
        match &mut self.gesture {
            Some(Gesture::Drawing(drawing)) => {
                drawing.extend(at);
                false
            }
            Some(Gesture::Moving {
                index,
                end,
                pointer,
                off,
                ..
            }) => {
                *pointer = at;
                let source = tool
                    .tool_to_oriented(at)
                    .filter(|&point| inside(tool.oriented_size(), point));
                *off = source.is_none();
                if let Some(point) = source {
                    let point = tool.oriented_to_as_shot(point);
                    let guide = &mut self.guides[*index];
                    match end {
                        End::Start => guide.start = point,
                        End::End => guide.end = point,
                    }
                }
                self.solve(tool)
            }
            None => false,
        }
    }

    /// Ends the gesture at `at`: a drawn line at least `min_length` tool
    /// pixels long becomes a guide; an end released off the photo deletes
    /// its guide. Returns whether `tool` changed.
    pub fn release(&mut self, tool: &mut CropTool, at: (f64, f64), min_length: f64) -> bool {
        let changed = match self.gesture {
            Some(Gesture::Drawing(_)) => {
                let line = match &mut self.gesture {
                    Some(Gesture::Drawing(drawing)) => {
                        drawing.extend(at);
                        drawing.finish()
                    }
                    _ => None,
                };
                self.gesture = None;
                line.filter(|line| line.length() >= min_length)
                    .is_some_and(|line| self.add(tool, line))
            }
            Some(Gesture::Moving { .. }) => {
                let mut changed = self.drag(tool, at);
                if let Some(Gesture::Moving { index, off, .. }) = self.gesture.take()
                    && off
                {
                    self.remove(index);
                    changed |= self.solve(tool);
                }
                changed
            }
            None => false,
        };
        tool.end_straighten();
        changed
    }

    /// Drops a gesture: a line being drawn, or a moved end back where it
    /// was. Returns whether `tool` changed.
    pub fn cancel_gesture(&mut self, tool: &mut CropTool) -> bool {
        let changed = match self.gesture.take() {
            Some(Gesture::Moving { index, before, .. }) => {
                self.guides[index] = before;
                self.solve(tool)
            }
            _ => false,
        };
        tool.end_straighten();
        changed
    }

    /// Deletes the selected guide; returns whether there was one.
    pub fn delete_selected(&mut self, tool: &mut CropTool) -> bool {
        if self.gesture.is_some() {
            self.cancel_gesture(tool);
        }
        let Some(index) = self.selected else {
            return false;
        };
        self.remove(index);
        self.solve(tool);
        tool.end_straighten();
        true
    }

    fn remove(&mut self, index: usize) {
        self.guides.remove(index);
        self.selected = None;
    }

    /// Adds `line` (tool pixels) as a guide of the axis it is closer to,
    /// clipped to the photo; returns whether `tool` changed.
    fn add(&mut self, tool: &mut CropTool, line: Line) -> bool {
        let Some((axis, _)) = line.levelling() else {
            return false;
        };
        let axis = match axis {
            Axis::Vertical => GuideAxis::Vertical,
            Axis::Horizontal => GuideAxis::Horizontal,
        };
        let as_shot = Self::shown_axis(tool, axis);
        if self
            .guides
            .iter()
            .filter(|guide| guide.axis == as_shot)
            .count()
            >= MAX_GUIDES_PER_AXIS
        {
            self.outcome = Outcome::Full(axis);
            return false;
        }
        let ends = tool
            .tool_to_oriented(line.start)
            .zip(tool.tool_to_oriented(line.end))
            .and_then(|(start, end)| clip(tool.oriented_size(), start, end));
        let Some((start, end)) = ends else {
            self.outcome = Outcome::Failed(GuideError::OutsideLens);
            return false;
        };
        self.base
            .get_or_insert_with(|| GuideBase::of(tool.geometry()));
        self.guides.push(PerspectiveGuide {
            axis: as_shot,
            start: tool.oriented_to_as_shot(start),
            end: tool.oriented_to_as_shot(end),
        });
        self.selected = Some(self.guides.len() - 1);
        self.solve(tool)
    }

    /// Solves the guides in effect (not one being dragged off) and sets
    /// the tool to the result; without guides, back to the base. A failed
    /// solve leaves the tool as it was. Returns whether `tool` changed.
    fn solve(&mut self, tool: &mut CropTool) -> bool {
        let Some(base) = self.base else {
            return false;
        };
        let leaving = match self.gesture {
            Some(Gesture::Moving {
                index, off: true, ..
            }) => Some(index),
            _ => None,
        };
        let guides: Vec<Guide> = self
            .guides
            .iter()
            .enumerate()
            .filter(|&(index, _)| Some(index) != leaving)
            .map(|(_, guide)| Self::oriented(tool, guide))
            .collect();
        // The base, as the tool has it now (its crop, turns and flip).
        let current = base.applied_to(tool.geometry());
        let target = if guides.is_empty() {
            self.outcome = Outcome::None;
            current
        } else {
            let lens = tool.source_lens();
            match solve_guides(tool.oriented_size(), current, lens.as_ref(), &guides) {
                Ok(solution) => {
                    self.outcome = Outcome::Solved(solution);
                    solution.geometry
                }
                Err(error) => {
                    self.outcome = Outcome::Failed(error);
                    return false;
                }
            }
        };
        let before = tool.geometry();
        tool.set_perspective(
            target.perspective_vertical,
            target.perspective_horizontal,
            target.straighten_degrees,
        );
        tool.geometry() != before
    }

    /// The guides in the oriented frame of `tool`, in pixels.
    pub fn oriented_guides(&self, tool: &CropTool) -> Vec<Guide> {
        self.guides
            .iter()
            .map(|guide| Self::oriented(tool, guide))
            .collect()
    }

    /// The guides as drawn on `tool`.
    pub fn shown(&self, tool: &CropTool) -> Vec<ShownGuide> {
        self.oriented_guides(tool)
            .iter()
            .enumerate()
            .filter_map(|(index, guide)| {
                let mut start = tool.oriented_to_tool(guide.start)?;
                let mut end = tool.oriented_to_tool(guide.end)?;
                let mut deleting = false;
                if let Some(Gesture::Moving {
                    index: moving,
                    end: which,
                    pointer,
                    off,
                    ..
                }) = self.gesture
                    && moving == index
                    && off
                {
                    deleting = true;
                    match which {
                        End::Start => start = pointer,
                        End::End => end = pointer,
                    }
                }
                Some(ShownGuide {
                    start,
                    end,
                    axis: guide.axis,
                    selected: self.selected == Some(index),
                    deleting,
                })
            })
            .collect()
    }

    /// The line being drawn, in tool pixels.
    pub fn drawing(&self) -> Option<Line> {
        match self.gesture {
            Some(Gesture::Drawing(drawing)) => drawing.line(),
            _ => None,
        }
    }

    /// What the hint line says.
    pub fn status(&self) -> (String, bool) {
        if let Some(Gesture::Moving { off: true, .. }) = self.gesture {
            return ("Release to delete the guide".into(), true);
        }
        match self.outcome {
            Outcome::None if self.guides.is_empty() => (
                "Guided: drag along up to two verticals and two horizontals · Esc leaves".into(),
                false,
            ),
            Outcome::None => (String::new(), false),
            Outcome::Kept if self.guides.is_empty() => (String::new(), false),
            Outcome::Kept => (
                "Guides kept with the edit · drag one to solve again".into(),
                false,
            ),
            Outcome::Solved(solution) => (summary(&solution), !solution.is_consistent()),
            Outcome::Failed(error) => (sentence(&error.to_string()), true),
            Outcome::Full(axis) => (
                format!(
                    "Already two {} guides: drag one, or select it and press Backspace",
                    axis.label()
                ),
                true,
            ),
        }
    }
}

/// "Vertical −35.2 · Horizontal 0 · Straighten +1.3°", and what is off.
pub fn summary(solution: &GuidedSolution) -> String {
    let geometry = &solution.geometry;
    let value = |value: f32| {
        let value = (value * 10.0).round() / 10.0 + 0.0;
        if value == 0.0 {
            "0".to_owned()
        } else {
            format!("{value:+.1}")
        }
    };
    let mut text = format!(
        "Vertical {} · Horizontal {} · Straighten {}°",
        value(geometry.perspective_vertical),
        value(geometry.perspective_horizontal),
        value(geometry.straighten_degrees),
    );
    if solution.clamped {
        text.push_str(" · at a limit");
    }
    if !solution.is_consistent() && solution.residual_degrees.is_finite() {
        text.push_str(&format!(
            " · guides disagree by {:.1}°",
            solution.residual_degrees
        ));
    }
    text
}

/// Guides as shot for `ui.inspect`: axes and ends in fractions of the
/// as-shot frame.
pub(crate) fn inspect_kept(guides: &[PerspectiveGuide]) -> Vec<serde_json::Value> {
    let point = |(x, y): (f64, f64)| {
        let round = |value: f64| (value * 1e4).round() / 1e4;
        serde_json::json!([round(x), round(y)])
    };
    guides
        .iter()
        .map(|guide| {
            serde_json::json!({
                "axis": guide.axis.label(),
                "start": point(guide.start),
                "end": point(guide.end),
            })
        })
        .collect()
}

fn round(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

fn inside(frame: (u32, u32), point: (f64, f64)) -> bool {
    (0.0..=f64::from(frame.0)).contains(&point.0) && (0.0..=f64::from(frame.1)).contains(&point.1)
}

/// The part of the segment `start`–`end` inside `[0, W] × [0, H]`
/// (Liang–Barsky), or `None` when nothing of it is.
fn clip(frame: (u32, u32), start: (f64, f64), end: (f64, f64)) -> Option<((f64, f64), (f64, f64))> {
    let (w, h) = (f64::from(frame.0), f64::from(frame.1));
    let (dx, dy) = (end.0 - start.0, end.1 - start.1);
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    for (p, q) in [
        (-dx, start.0),
        (dx, w - start.0),
        (-dy, start.1),
        (dy, h - start.1),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }
        }
    }
    (t0 < t1).then_some((
        (start.0 + dx * t0, start.1 + dy * t0),
        (start.0 + dx * t1, start.1 + dy * t1),
    ))
}

impl Editor {
    /// Whether guided mode is on.
    pub(crate) fn guiding(&self) -> bool {
        self.guides.borrow().is_active()
    }

    /// Turns guided mode on or off, in the crop tool.
    pub(crate) fn toggle_guided(&self) {
        if self.guiding() {
            self.end_guided();
        } else if self.cropping() {
            self.end_ruler();
            self.guides.borrow_mut().enter();
            self.focus_crop_keys();
            self.publish_guides();
        }
    }

    /// Leaves guided mode, ending a gesture; the guides and the correction
    /// stay.
    pub(crate) fn end_guided(&self) {
        if !self.guiding() {
            return;
        }
        self.edit_crop(|session| self.guides.borrow_mut().leave(session.tool_mut()));
        self.publish_guides();
    }

    /// Deletes the selected guide; returns whether there was one.
    pub(crate) fn delete_guide(&self) -> bool {
        let mut deleted = false;
        self.edit_crop(|session| {
            deleted = self.guides.borrow_mut().delete_selected(session.tool_mut());
            deleted
        });
        self.publish_guides();
        deleted
    }

    /// Forgets the guides: the crop tool closed (they are kept with the
    /// edit, if it was committed), or its crop was reset.
    pub(crate) fn forget_guides(&self, leave: bool) {
        {
            let mut guides = self.guides.borrow_mut();
            if leave {
                *guides = GuideSession::default();
            } else {
                guides.forget();
            }
        }
        self.publish_guides();
    }

    fn focus_crop_keys(&self) {
        if let Some(app) = self.app.upgrade() {
            // Back from the ratio field, so Esc and Backspace reach the tool.
            app.invoke_focus_current();
        }
    }

    fn reach(&self, view: &ViewState, logical: f64) -> f64 {
        let scale = self
            .app
            .upgrade()
            .map_or(1.0, |app| f64::from(app.window().scale_factor()));
        logical * scale / view.zoom().max(1e-9)
    }

    fn guides_pointer_down(&self, screen: (f64, f64)) {
        let Some(view) = self.develop.view_state() else {
            return;
        };
        self.focus_crop_keys();
        self.develop.hover(screen);
        let reach = self.reach(&view, END_REACH);
        if let Some(session) = self.crop.borrow().as_ref() {
            self.guides
                .borrow_mut()
                .press(session.tool(), view.screen_to_image(screen), reach);
        }
        self.publish_guides();
    }

    fn guides_pointer_move(&self, screen: (f64, f64), pressed: bool) {
        let Some(view) = self.develop.view_state() else {
            return;
        };
        self.develop.hover(screen);
        let at = view.screen_to_image(screen);
        if pressed {
            self.edit_crop(|session| self.guides.borrow_mut().drag(session.tool_mut(), at));
            self.publish_guides();
            return;
        }
        let over = self.crop.borrow().as_ref().is_some_and(|session| {
            self.guides
                .borrow()
                .hit(session.tool(), at, self.reach(&view, END_REACH))
                .is_some()
        });
        if let Some(app) = self.app.upgrade() {
            app.global::<GuidesState>().set_over_end(over);
        }
    }

    fn guides_pointer_up(&self, screen: (f64, f64)) {
        let Some(view) = self.develop.view_state() else {
            return;
        };
        let at = view.screen_to_image(screen);
        let min_length = self.reach(&view, MIN_LENGTH);
        self.edit_crop(|session| {
            self.guides
                .borrow_mut()
                .release(session.tool_mut(), at, min_length)
        });
        self.publish_guides();
    }

    /// A drag the system took away does nothing.
    fn guides_pointer_cancel(&self) {
        self.edit_crop(|session| self.guides.borrow_mut().cancel_gesture(session.tool_mut()));
        self.publish_guides();
    }

    /// Guided perspective for `ui.inspect`: whether it is on, the guides
    /// (oriented pixels and axes, and as shot), what the hint line says
    /// and the values the crop tool has now.
    pub(crate) fn inspect_guides(&self) -> serde_json::Value {
        let guides = self.guides.borrow();
        let crop = self.crop.borrow();
        let geometry = crop.as_ref().map(|session| session.tool().geometry());
        let oriented = crop
            .as_ref()
            .map(|session| guides.oriented_guides(session.tool()))
            .unwrap_or_default();
        let point = |(x, y): (f64, f64)| serde_json::json!([round(x), round(y)]);
        let (status, warning) = guides.status();
        let solved = match guides.outcome() {
            Outcome::Solved(solution) => Some(serde_json::json!({
                "vertical": solution.solves_vertical,
                "horizontal": solution.solves_horizontal,
                "residual_degrees": round(solution.residual_degrees),
                "consistent": solution.is_consistent(),
                "clamped": solution.clamped,
            })),
            _ => None,
        };
        serde_json::json!({
            "active": guides.is_active(),
            "guides": oriented.iter().map(|guide| serde_json::json!({
                "axis": guide.axis.label(),
                "start": point(guide.start),
                "end": point(guide.end),
            })).collect::<Vec<_>>(),
            "as_shot": inspect_kept(guides.guides()),
            "kept": guides.outcome() == Outcome::Kept,
            "selected": guides.selected(),
            "solved": solved,
            "status": status,
            "warning": warning,
            "perspective_vertical": geometry.map(|geometry| geometry.perspective_vertical),
            "perspective_horizontal": geometry.map(|geometry| geometry.perspective_horizontal),
            "straighten": geometry.map(|geometry| geometry.straighten_degrees),
        })
    }

    pub(crate) fn publish_guides(&self) {
        if let Some(view) = self.develop.view_state() {
            self.publish_guides_for(&view);
        }
    }

    pub(crate) fn publish_guides_for(&self, view: &ViewState) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<GuidesState>();
        let guides = self.guides.borrow();
        let crop = self.crop.borrow();
        let active = guides.is_active() && crop.is_some();
        state.set_active(active);
        let shown = crop
            .as_ref()
            .map(|session| guides.shown(session.tool()))
            .unwrap_or_default();
        let screen = |point: (f64, f64)| {
            let (x, y) = view.image_to_screen(point);
            (x as f32, y as f32)
        };
        let lines: Vec<GuideLine> = shown
            .iter()
            .map(|guide| {
                let ((x0, y0), (x1, y1)) = (screen(guide.start), screen(guide.end));
                GuideLine {
                    x0,
                    y0,
                    x1,
                    y1,
                    vertical: guide.axis == GuideAxis::Vertical,
                    selected: guide.selected,
                    deleting: guide.deleting,
                }
            })
            .collect();
        state.set_guides(ModelRc::new(VecModel::from(lines)));
        let oriented = crop
            .as_ref()
            .map(|session| guides.oriented_guides(session.tool()))
            .unwrap_or_default();
        let count = |axis| oriented.iter().filter(|guide| guide.axis == axis).count() as i32;
        state.set_verticals(count(GuideAxis::Vertical));
        state.set_horizontals(count(GuideAxis::Horizontal));
        state.set_can_delete(active && guides.selected().is_some());
        match guides.drawing() {
            Some(line) => {
                let ((x0, y0), (x1, y1)) = (screen(line.start), screen(line.end));
                state.set_x0(x0);
                state.set_y0(y0);
                state.set_x1(x1);
                state.set_y1(y1);
                let reading = match line.levelling() {
                    Some((Axis::Vertical, _)) => "Vertical guide",
                    Some((Axis::Horizontal, _)) => "Horizontal guide",
                    None => "",
                };
                state.set_reading(reading.into());
                state.set_drawing(true);
            }
            None => {
                state.set_drawing(false);
                state.set_reading("".into());
            }
        }
        let (status, warning) = guides.status();
        state.set_status(status.into());
        state.set_warning(warning);
    }
}

/// Routes `GuidesState` callbacks to `editor`.
pub fn install_callbacks(app: &AppWindow, editor: &Rc<Editor>) {
    let state = app.global::<GuidesState>();
    let weak = Rc::downgrade(editor);
    state.on_toggle(move || {
        if let Some(editor) = weak.upgrade() {
            editor.toggle_guided();
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_cancel(move || {
        if let Some(editor) = weak.upgrade() {
            editor.end_guided();
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_delete(move || {
        if let Some(editor) = weak.upgrade() {
            editor.delete_guide();
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_pointer_down(move |x, y| {
        if let Some(editor) = weak.upgrade() {
            editor.guides_pointer_down((f64::from(x), f64::from(y)));
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_pointer_move(move |x, y, pressed| {
        if let Some(editor) = weak.upgrade() {
            editor.guides_pointer_move((f64::from(x), f64::from(y)), pressed);
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_pointer_up(move |x, y| {
        if let Some(editor) = weak.upgrade() {
            editor.guides_pointer_up((f64::from(x), f64::from(y)));
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_pointer_cancel(move || {
        if let Some(editor) = weak.upgrade() {
            editor.guides_pointer_cancel();
        }
    });
}

#[cfg(test)]
mod tests {
    use develop_pyramid::Orientation;
    use image_domain::Geometry;

    use super::*;

    const STORED: (u32, u32) = (6000, 4000);

    fn tool(geometry: Geometry) -> CropTool {
        CropTool::new(STORED, Orientation::NORMAL, geometry, None)
    }

    /// The tool point showing the oriented point at fractions `(u, v)`.
    fn at(tool: &CropTool, (u, v): (f64, f64)) -> (f64, f64) {
        tool.oriented_to_tool((u * 6000.0, v * 4000.0))
            .expect("shown")
    }

    fn draw(session: &mut GuideSession, tool: &mut CropTool, from: (f64, f64), to: (f64, f64)) {
        session.press(tool, from, 10.0);
        session.drag(tool, ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0));
        session.release(tool, to, 6.0);
    }

    /// The angle of a guide from its axis as drawn, in degrees.
    fn off_axis(guide: &ShownGuide) -> f64 {
        let line = Line {
            start: guide.start,
            end: guide.end,
        };
        line.levelling().expect("a line").1.abs()
    }

    /// Two converging "building edges": lines that lean in towards the top.
    fn keystone() -> [((f64, f64), (f64, f64)); 2] {
        [((0.25, 0.9), (0.31, 0.1)), ((0.75, 0.9), (0.69, 0.1))]
    }

    #[test]
    fn two_drawn_verticals_are_plumb_and_one_more_is_refused() {
        let mut tool = tool(Geometry::default());
        let mut session = GuideSession::default();
        session.enter();
        let [(a0, a1), (b0, b1)] = keystone();
        let (from, to) = (at(&tool, a0), at(&tool, a1));
        draw(&mut session, &mut tool, from, to);
        // One guide only straightens.
        assert_eq!(tool.geometry().perspective_vertical, 0.0);
        assert!(tool.straighten_degrees().abs() > 1.0);
        assert!(off_axis(&session.shown(&tool)[0]) < 1e-3);
        let (from, to) = (at(&tool, b0), at(&tool, b1));
        draw(&mut session, &mut tool, from, to);
        let geometry = tool.geometry();
        // Leaning in at the top: a camera tilted up, Vertical below zero.
        assert!(geometry.perspective_vertical < -10.0, "{geometry:?}");
        assert!(geometry.straighten_degrees.abs() < 1e-3);
        let shown = session.shown(&tool);
        assert_eq!(shown.len(), 2);
        assert!(shown.iter().all(|guide| guide.axis == GuideAxis::Vertical));
        assert!(shown.iter().all(|guide| off_axis(guide) < 1e-3));
        assert!(shown[1].selected && !shown[0].selected);
        assert!(matches!(session.outcome(), Outcome::Solved(_)));
        assert!(session.status().0.starts_with("Vertical -"));

        // A third vertical is refused.
        let (from, to) = (at(&tool, (0.5, 0.8)), at(&tool, (0.5, 0.2)));
        let before = tool.geometry();
        draw(&mut session, &mut tool, from, to);
        assert_eq!(session.guides().len(), 2);
        assert_eq!(session.outcome(), Outcome::Full(GuideAxis::Vertical));
        assert_eq!(tool.geometry(), before);
        // A click draws nothing.
        draw(&mut session, &mut tool, (100.0, 100.0), (102.0, 101.0));
        assert_eq!(session.guides().len(), 2);
    }

    #[test]
    fn dragging_an_end_re_solves_live_and_off_the_photo_deletes() {
        let mut tool = tool(Geometry::default());
        let mut session = GuideSession::default();
        session.enter();
        for (from, to) in keystone() {
            let (from, to) = (at(&tool, from), at(&tool, to));
            draw(&mut session, &mut tool, from, to);
        }
        let solved = tool.geometry().perspective_vertical;
        // Grab the first guide's top end and move it further in: a
        // stronger keystone, re-solved while dragging.
        let top = session.shown(&tool)[0].end;
        session.press(&tool, (top.0 + 3.0, top.1), 10.0);
        assert_eq!(session.selected(), Some(0));
        let further = tool
            .oriented_to_tool((0.34 * 6000.0, 0.1 * 4000.0))
            .unwrap();
        assert!(session.drag(&mut tool, further));
        let stronger = tool.geometry().perspective_vertical;
        assert!(stronger < solved - 1.0, "{stronger} vs {solved}");
        assert!(
            session
                .shown(&tool)
                .iter()
                .all(|guide| off_axis(guide) < 1e-3)
        );
        // Esc while dragging puts it back.
        session.cancel_gesture(&mut tool);
        assert!((tool.geometry().perspective_vertical - solved).abs() < 1e-3);

        // Dragged off the photo it shows as deleting, and the correction
        // is solved without it; released there, it is gone.
        let top = session.shown(&tool)[0].end;
        session.press(&tool, top, 10.0);
        session.drag(&mut tool, (top.0, -500.0));
        assert!(session.shown(&tool)[0].deleting);
        assert_eq!(tool.geometry().perspective_vertical, 0.0, "one guide left");
        assert_eq!(
            session.status(),
            ("Release to delete the guide".into(), true)
        );
        session.release(&mut tool, (top.0, -500.0), 6.0);
        assert_eq!(session.guides().len(), 1);
        // Backspace deletes the selected guide; with none left the photo
        // is back where it started.
        let start = session.shown(&tool)[0].start;
        session.press(&tool, start, 10.0);
        session.release(&mut tool, start, 6.0);
        assert!(session.delete_selected(&mut tool));
        assert!(session.guides().is_empty());
        assert_eq!(tool.geometry(), Geometry::default());
        assert!(!session.delete_selected(&mut tool));
    }

    #[test]
    fn a_new_guide_is_clipped_to_the_photo_and_leaving_keeps_the_correction() {
        let mut tool = tool(Geometry::default());
        let mut session = GuideSession::default();
        session.enter();
        // Drawn from above the photo down into it.
        let (from, to) = (at(&tool, (0.3, -0.2)), at(&tool, (0.32, 0.8)));
        draw(&mut session, &mut tool, from, to);
        let guide = session.guides()[0];
        assert!(guide.start.1.abs() < 1e-6, "{guide:?}");
        assert_eq!(guide.axis, GuideAxis::Vertical);
        let straightened = tool.straighten_degrees();
        assert!(straightened.abs() > 0.5);
        assert!(!session.leave(&mut tool));
        assert!(!session.is_active());
        assert_eq!(tool.straighten_degrees(), straightened);
        assert_eq!(session.guides().len(), 1, "kept for the session");
        session.forget();
        assert!(session.guides().is_empty());
    }

    /// Guides are kept as shot, so with the lens profile (#92) on or off
    /// they stay on the content they were drawn along: they show where the
    /// warp takes that content and solve plumb through it.
    #[test]
    fn guides_stay_on_their_content_with_the_lens_profile_on_and_off() {
        let lens = image_domain::LensDistortion::new(STORED, [-0.04, 0.0, 0.006]).expect("barrel");
        let off = Geometry {
            profile_corrections: false,
            ..Geometry::default()
        };
        let with =
            |geometry| CropTool::with_lens(STORED, Orientation::NORMAL, geometry, None, Some(lens));
        // The profile moves content near the edge about the centre (the
        // tool's origin follows the warped outline).
        let (on_tool, off_tool) = (with(Geometry::default()), with(off));
        let centre = (3000.0, 2000.0);
        let from_centre = |tool: &CropTool, point| {
            let (a, c) = (
                tool.oriented_to_tool(point).unwrap(),
                tool.oriented_to_tool(centre).unwrap(),
            );
            (a.0 - c.0, a.1 - c.1)
        };
        let edge = (0.25 * 6000.0, 0.9 * 4000.0);
        let (a, b) = (from_centre(&on_tool, edge), from_centre(&off_tool, edge));
        assert!((a.0 - b.0).hypot(a.1 - b.1) > 5.0, "{a:?} {b:?}");

        let mut solved = Vec::new();
        for geometry in [Geometry::default(), off] {
            let mut tool = with(geometry);
            let mut session = GuideSession::default();
            session.enter();
            for (from, to) in keystone() {
                let (from, to) = (at(&tool, from), at(&tool, to));
                draw(&mut session, &mut tool, from, to);
            }
            // Kept (as fractions of the as-shot frame) on the content
            // drawn along, whatever the warp.
            for (guide, (from, to)) in session.guides().iter().zip(keystone()) {
                for (end, (u, v)) in [(guide.start, from), (guide.end, to)] {
                    let error = (end.0 - u).hypot(end.1 - v) * 6000.0;
                    assert!(error < 0.05, "{guide:?} drawn from {from:?} to {to:?}");
                }
            }
            // Shown where the tool shows that content, and plumb.
            let shown = session.shown(&tool);
            for (guide, kept) in shown.iter().zip(session.guides()) {
                let start = tool
                    .oriented_to_tool(tool.as_shot_to_oriented(kept.start))
                    .unwrap();
                assert!((guide.start.0 - start.0).hypot(guide.start.1 - start.1) < 1e-6);
                assert!(off_axis(guide) < 1e-3, "{guide:?}");
            }
            solved.push(tool.geometry().perspective_vertical);

            // Kept and shown again with the profile the other way: the
            // same content, where that tool shows it.
            let other = with(if geometry.profile_corrections {
                off
            } else {
                Geometry::default()
            });
            let mut again = GuideSession::default();
            again.restore(&session.kept());
            assert_eq!(again.guides(), session.guides());
            for (guide, kept) in again.shown(&other).iter().zip(session.guides()) {
                let end = other
                    .oriented_to_tool(other.as_shot_to_oriented(kept.end))
                    .unwrap();
                assert!((guide.end.0 - end.0).hypot(guide.end.1 - end.1) < 1e-6);
            }
        }
        // The profile straightens the edges' barrel bow, so the same lines
        // need a different keystone correction.
        assert!((solved[0] - solved[1]).abs() > 0.05, "{solved:?}");
    }

    #[test]
    fn guides_on_a_turned_and_flipped_photo_come_out_plumb() {
        let mut geometry = Geometry::default();
        geometry.rotate_clockwise();
        geometry.flip();
        let mut tool = CropTool::new(STORED, Orientation::NORMAL, geometry, None);
        let mut session = GuideSession::default();
        session.enter();
        // On the turned (4000 × 6000) frame.
        let point = |(u, v): (f64, f64)| {
            tool.oriented_to_tool((u * 4000.0, v * 6000.0))
                .expect("shown")
        };
        let ends: Vec<_> = [
            ((0.2, 0.9), (0.27, 0.1)),
            ((0.8, 0.9), (0.73, 0.1)),
            ((0.1, 0.3), (0.9, 0.32)),
        ]
        .into_iter()
        .map(|(a, b)| (point(a), point(b)))
        .collect();
        for (from, to) in ends {
            // Each guide is drawn where the tool shows it now.
            let start = tool.tool_to_oriented(from).unwrap();
            let end = tool.tool_to_oriented(to).unwrap();
            let (from, to) = (
                tool.oriented_to_tool(start).unwrap(),
                tool.oriented_to_tool(end).unwrap(),
            );
            draw(&mut session, &mut tool, from, to);
        }
        assert_eq!(session.guides().len(), 3);
        let solution = match session.outcome() {
            Outcome::Solved(solution) => solution,
            other => panic!("{other:?}"),
        };
        assert!(solution.solves_vertical && solution.solves_horizontal);
        assert!(
            session
                .shown(&tool)
                .iter()
                .all(|guide| off_axis(guide) < 1e-2),
            "{:?}",
            session.shown(&tool)
        );
    }

    /// The guides kept with the edit come back as they were, without
    /// solving, and solve again from the kept base once one moves (#136).
    #[test]
    fn kept_guides_are_restored_without_solving_and_move_as_before() {
        let mut tool = tool(Geometry::default());
        let mut session = GuideSession::default();
        session.enter();
        for (from, to) in keystone() {
            let (from, to) = (at(&tool, from), at(&tool, to));
            draw(&mut session, &mut tool, from, to);
        }
        let kept = session.kept();
        assert_eq!(kept.guides().len(), 2);
        assert!(kept.base().is_zero());
        // As shot, in fractions of the frame.
        let first = kept.guides()[0];
        assert!((first.start.0 - 0.25).abs() < 1e-3 && (first.start.1 - 0.9).abs() < 1e-3);
        let solved = tool.geometry();

        // A later session on the committed values.
        let mut tool = self::tool(solved);
        let mut later = GuideSession::default();
        later.restore(&kept);
        assert_eq!(later.outcome(), Outcome::Kept);
        assert_eq!(
            later.status().0,
            "Guides kept with the edit · drag one to solve again"
        );
        assert_eq!(later.kept(), kept);
        assert_eq!(tool.geometry(), solved, "restoring solves nothing");
        assert!(
            later
                .shown(&tool)
                .iter()
                .all(|guide| off_axis(guide) < 1e-3)
        );
        // Deleting both goes back to the base, as in the first session.
        later.enter();
        let start = later.shown(&tool)[0].start;
        later.press(&tool, start, 10.0);
        later.release(&mut tool, start, 6.0);
        assert!(later.delete_selected(&mut tool));
        assert!(matches!(later.outcome(), Outcome::Solved(_)));
        assert_eq!(later.guides().len(), 1);
        let start = later.shown(&tool)[0].start;
        later.press(&tool, start, 10.0);
        later.release(&mut tool, start, 6.0);
        assert!(later.delete_selected(&mut tool));
        assert_eq!(tool.geometry(), Geometry::default());
        assert!(later.kept().is_empty());
        // Nothing kept restores nothing.
        later.restore(&PerspectiveGuides::default());
        assert_eq!(later.outcome(), Outcome::None);
        assert!(later.guides().is_empty());
    }

    /// Turning or flipping the photo in the tool keeps the guides on its
    /// content: a plumb guide turns level with it, still lying along its
    /// axis under the turned correction, and moving one solves again.
    #[test]
    fn guides_turn_and_flip_with_the_photo() {
        let mut tool = tool(Geometry::default());
        let mut session = GuideSession::default();
        session.enter();
        for (from, to) in keystone() {
            let (from, to) = (at(&tool, from), at(&tool, to));
            draw(&mut session, &mut tool, from, to);
        }
        let kept = session.kept();
        let vertical = tool.geometry().perspective_vertical;
        session.turned(&mut tool);
        tool.rotate(true);
        assert_eq!(session.outcome(), Outcome::Kept);
        assert_eq!(session.kept(), kept, "kept as shot, unchanged");
        let shown = session.shown(&tool);
        assert!(
            shown
                .iter()
                .all(|guide| guide.axis == GuideAxis::Horizontal)
        );
        assert!(
            shown.iter().all(|guide| off_axis(guide) < 1e-3),
            "{shown:?}"
        );
        session.turned(&mut tool);
        tool.flip();
        let shown = session.shown(&tool);
        assert!(
            shown
                .iter()
                .all(|guide| guide.axis == GuideAxis::Horizontal)
        );
        assert!(
            shown.iter().all(|guide| off_axis(guide) < 1e-3),
            "{shown:?}"
        );
        // Grabbing an end and letting go where it is solves the same
        // correction, turned and flipped.
        let end = session.shown(&tool)[0].end;
        session.press(&tool, end, 10.0);
        session.release(&mut tool, end, 6.0);
        assert!(matches!(session.outcome(), Outcome::Solved(_)));
        let geometry = tool.geometry();
        assert!(
            (geometry.perspective_horizontal.abs() - vertical.abs()).abs() < 0.05,
            "{geometry:?} vs {vertical}"
        );
        assert!(geometry.perspective_vertical.abs() < 0.05, "{geometry:?}");
        assert_eq!(session.kept().guides().len(), 2);
        // A third guide plumb on screen is as-shot level.
        let (from, to) = (
            tool.oriented_to_tool((2000.0, 1000.0)).unwrap(),
            tool.oriented_to_tool((2000.0, 5000.0)).unwrap(),
        );
        draw(&mut session, &mut tool, from, to);
        assert_eq!(session.guides()[2].axis, GuideAxis::Horizontal);
        assert_eq!(session.shown(&tool)[2].axis, GuideAxis::Vertical);
    }

    #[test]
    fn clipping_keeps_the_part_on_the_photo() {
        let frame = (100, 50);
        assert_eq!(
            clip(frame, (-50.0, 25.0), (150.0, 25.0)),
            Some(((0.0, 25.0), (100.0, 25.0)))
        );
        assert_eq!(clip(frame, (-50.0, -5.0), (150.0, -5.0)), None);
        assert_eq!(
            clip(frame, (10.0, 10.0), (20.0, 20.0)),
            Some(((10.0, 10.0), (20.0, 20.0)))
        );
    }

    #[test]
    fn the_summary_names_the_values_and_what_is_off() {
        let solution = GuidedSolution {
            geometry: Geometry {
                perspective_vertical: -35.24,
                straighten_degrees: 1.26,
                ..Geometry::default()
            },
            solves_vertical: true,
            solves_horizontal: false,
            residual_degrees: 1.234,
            clamped: true,
        };
        assert_eq!(
            summary(&solution),
            "Vertical -35.2 · Horizontal 0 · Straighten +1.3° · at a limit · guides disagree by 1.2°"
        );
    }
}
