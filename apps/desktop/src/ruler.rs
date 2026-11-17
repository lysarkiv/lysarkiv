//! The straighten ruler in the crop tool (#120).
//!
//! In ruler mode (L, or the toolbar's Ruler button) a drag over the photo
//! draws a line; on release the straighten angle changes so the line lies
//! level or plumb, whichever is closer, and the mode ends. Like every other
//! change in the crop tool it is a preview, so Done commits it with the
//! crop as one undo step (and undo straight after it takes it back), Cancel
//! drops it, and Esc while the ruler is on only leaves the ruler.
//!
//! The line is drawn in the crop tool's *tool* pixels: the oriented frame
//! (EXIF orientation, quarter turns and flip) turned by the straighten
//! angle, which is exactly what the screen shows. A turn of the line on
//! screen is therefore the same turn of the straighten angle (positive is
//! clockwise on screen), whatever the quarter turns and flip.
//!
//! [`LineDrawing`] and [`Line`] know nothing about straightening, so guided
//! perspective (two verticals or two horizontals) can draw its lines with
//! them and the same overlay.

use std::rc::Rc;

use develop_pyramid::{CropTool, ViewState};
use slint::ComponentHandle;

use crate::{AppWindow, Editor, RulerState};

/// A drag shorter than this on screen, in logical pixels, is a click and
/// draws no line.
const MIN_LENGTH: f64 = 6.0;

/// A line from `start` to `end`, in image pixels (y down).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub start: (f64, f64),
    pub end: (f64, f64),
}

/// The direction a line should have.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Axis {
    /// Level.
    Horizontal,
    /// Plumb.
    Vertical,
}

impl Axis {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Horizontal => "Level",
            Self::Vertical => "Plumb",
        }
    }
}

impl Line {
    pub fn length(&self) -> f64 {
        (self.end.0 - self.start.0).hypot(self.end.1 - self.start.1)
    }

    /// The direction from `start` to `end`, in degrees clockwise on screen
    /// from the x axis.
    pub fn degrees(&self) -> f64 {
        (self.end.1 - self.start.1)
            .atan2(self.end.0 - self.start.0)
            .to_degrees()
    }

    /// The axis the line is closer to, and the turn in degrees (clockwise,
    /// within ±45°) that lays the line along it; `None` for a point.
    pub fn levelling(&self) -> Option<(Axis, f64)> {
        let length = self.length();
        if !length.is_finite() || length <= f64::EPSILON {
            return None;
        }
        let degrees = self.degrees();
        let quarters = (degrees / 90.0).round();
        let axis = if quarters.rem_euclid(2.0) == 0.0 {
            Axis::Horizontal
        } else {
            Axis::Vertical
        };
        Some((axis, quarters * 90.0 - degrees))
    }
}

/// One line being drawn by a drag.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LineDrawing {
    line: Option<Line>,
}

impl LineDrawing {
    /// Starts a line at `at`.
    pub fn begin(&mut self, at: (f64, f64)) {
        self.line = Some(Line { start: at, end: at });
    }

    /// Moves the line's free end to `to`; returns whether a line is being
    /// drawn.
    pub fn extend(&mut self, to: (f64, f64)) -> bool {
        match &mut self.line {
            Some(line) => {
                line.end = to;
                true
            }
            None => false,
        }
    }

    /// The line so far, while drawing.
    pub const fn line(&self) -> Option<Line> {
        self.line
    }

    /// Ends the drag with the line drawn, if any.
    pub fn finish(&mut self) -> Option<Line> {
        self.line.take()
    }
}

/// Turns `tool` so `line` (tool pixels) lies level or plumb, whichever is
/// closer, as one angle interaction; the angle stops at ±45°. Returns the
/// axis, or `None` for a point.
pub fn straighten(tool: &mut CropTool, line: Line) -> Option<Axis> {
    let (axis, turn) = line.levelling()?;
    tool.set_straighten(tool.straighten_degrees() + turn as f32);
    tool.end_straighten();
    Some(axis)
}

/// What the overlay shows of a line, in physical viewport pixels.
fn on_screen(view: &ViewState, line: Line) -> ((f64, f64), (f64, f64)) {
    (
        view.image_to_screen(line.start),
        view.image_to_screen(line.end),
    )
}

/// The reading next to the line: the axis it will lie along and the turn.
pub fn reading(line: Line) -> String {
    line.levelling()
        .map(|(axis, turn)| {
            let turn = (turn * 10.0).round() / 10.0 + 0.0;
            format!("{} {turn:+.1}°", axis.label())
        })
        .unwrap_or_default()
}

impl Editor {
    /// Whether the ruler is on.
    pub(crate) fn ruling(&self) -> bool {
        self.ruler.borrow().is_some()
    }

    /// Turns the ruler on or off, in the crop tool.
    pub(crate) fn toggle_ruler(&self) {
        if self.ruling() {
            self.end_ruler();
        } else if self.cropping() {
            self.end_guided();
            *self.ruler.borrow_mut() = Some(LineDrawing::default());
            self.publish_ruler();
        }
    }

    /// Leaves the ruler, dropping a line being drawn.
    pub(crate) fn end_ruler(&self) {
        self.ruler.borrow_mut().take();
        self.publish_ruler();
    }

    fn ruler_pointer_down(&self, screen: (f64, f64)) {
        let Some(view) = self.develop.view_state() else {
            return;
        };
        if let Some(app) = self.app.upgrade() {
            // Back from the ratio field, so Esc reaches the ruler.
            app.invoke_focus_current();
        }
        self.develop.hover(screen);
        if let Some(drawing) = self.ruler.borrow_mut().as_mut() {
            drawing.begin(view.screen_to_image(screen));
        }
        self.publish_ruler();
    }

    fn ruler_pointer_move(&self, screen: (f64, f64)) {
        let Some(view) = self.develop.view_state() else {
            return;
        };
        self.develop.hover(screen);
        let moved = self
            .ruler
            .borrow_mut()
            .as_mut()
            .is_some_and(|drawing| drawing.extend(view.screen_to_image(screen)));
        if moved {
            self.publish_ruler();
        }
    }

    /// Ends the drag: a line straightens the photo and leaves the ruler; a
    /// click stays in it.
    fn ruler_pointer_up(&self, screen: (f64, f64)) {
        let Some(view) = self.develop.view_state() else {
            return;
        };
        let line = self.ruler.borrow_mut().as_mut().and_then(|drawing| {
            drawing.extend(view.screen_to_image(screen));
            drawing.finish()
        });
        let scale = self
            .app
            .upgrade()
            .map_or(1.0, |app| f64::from(app.window().scale_factor()));
        let Some(line) = line.filter(|line| line.length() * view.zoom() >= MIN_LENGTH * scale)
        else {
            self.publish_ruler();
            return;
        };
        self.end_ruler();
        self.edit_crop(|session| straighten(session.tool_mut(), line).is_some());
    }

    /// A drag the system took away draws nothing.
    fn ruler_pointer_cancel(&self) {
        if let Some(drawing) = self.ruler.borrow_mut().as_mut() {
            drawing.finish();
        }
        self.publish_ruler();
    }

    fn publish_ruler(&self) {
        let view = self.develop.view_state();
        self.publish_ruler_for(view.as_ref());
    }

    /// Publishes the ruler for `view`: the line stays on the photo as the
    /// view zooms and pans (#142).
    pub(crate) fn publish_ruler_for(&self, view: Option<&ViewState>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<RulerState>();
        let drawing = *self.ruler.borrow();
        state.set_active(drawing.is_some());
        let line = drawing.and_then(|drawing| drawing.line());
        match line.zip(view) {
            Some((line, view)) => {
                let (start, end) = on_screen(view, line);
                state.set_x0(start.0 as f32);
                state.set_y0(start.1 as f32);
                state.set_x1(end.0 as f32);
                state.set_y1(end.1 as f32);
                state.set_reading(reading(line).into());
                state.set_drawing(true);
            }
            None => {
                state.set_drawing(false);
                state.set_reading("".into());
            }
        }
    }
}

/// Routes `RulerState` callbacks to `editor`.
pub fn install_callbacks(app: &AppWindow, editor: &Rc<Editor>) {
    let state = app.global::<RulerState>();
    let weak = Rc::downgrade(editor);
    state.on_toggle(move || {
        if let Some(editor) = weak.upgrade() {
            editor.toggle_ruler();
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_cancel(move || {
        if let Some(editor) = weak.upgrade() {
            editor.end_ruler();
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_pointer_down(move |x, y| {
        if let Some(editor) = weak.upgrade() {
            editor.ruler_pointer_down((f64::from(x), f64::from(y)));
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_pointer_move(move |x, y| {
        if let Some(editor) = weak.upgrade() {
            editor.ruler_pointer_move((f64::from(x), f64::from(y)));
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_pointer_up(move |x, y| {
        if let Some(editor) = weak.upgrade() {
            editor.ruler_pointer_up((f64::from(x), f64::from(y)));
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_pointer_cancel(move || {
        if let Some(editor) = weak.upgrade() {
            editor.ruler_pointer_cancel();
        }
    });
}

#[cfg(test)]
mod tests {
    use develop_pyramid::Orientation;
    use image_domain::Geometry;

    use super::*;

    fn line(start: (f64, f64), end: (f64, f64)) -> Line {
        Line { start, end }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn a_line_levels_or_plumbs_whichever_is_closer_either_way_round() {
        let cases = [
            // Down to the right by 3°: turn 3° anticlockwise to level.
            (
                (0.0, 0.0),
                (100.0, 100.0 * 3f64.to_radians().tan()),
                Axis::Horizontal,
                -3.0,
            ),
            // Drawn right to left, the same line.
            (
                (100.0, 100.0 * 3f64.to_radians().tan()),
                (0.0, 0.0),
                Axis::Horizontal,
                -3.0,
            ),
            // Up to the right by 10°.
            (
                (0.0, 0.0),
                (100.0, -100.0 * 10f64.to_radians().tan()),
                Axis::Horizontal,
                10.0,
            ),
            // Nearly vertical, leaning right at the top by 5°: turn 5°
            // anticlockwise to plumb.
            (
                (0.0, 100.0),
                (100.0 * 5f64.to_radians().tan(), 0.0),
                Axis::Vertical,
                -5.0,
            ),
            // Drawn top to bottom, the same line.
            (
                (100.0 * 5f64.to_radians().tan(), 0.0),
                (0.0, 100.0),
                Axis::Vertical,
                -5.0,
            ),
            // Steeper than 45° counts as plumb.
            (
                (0.0, 0.0),
                (40.0, 60.0),
                Axis::Vertical,
                90.0 - 60f64.atan2(40.0).to_degrees(),
            ),
            ((0.0, 0.0), (100.0, 0.0), Axis::Horizontal, 0.0),
            ((0.0, 0.0), (0.0, -100.0), Axis::Vertical, 0.0),
        ];
        for (start, end, axis, turn) in cases {
            let (found, by) = line(start, end).levelling().expect("a line");
            assert_eq!(found, axis, "{start:?} -> {end:?}");
            assert!(close(by, turn), "{start:?} -> {end:?}: {by} for {turn}");
            assert!(by.abs() <= 45.0);
        }
        assert_eq!(line((5.0, 5.0), (5.0, 5.0)).levelling(), None);
        assert_eq!(line((0.0, 0.0), (f64::NAN, 1.0)).levelling(), None);
    }

    #[test]
    fn the_reading_names_the_axis_and_the_turn() {
        let tilted = line((0.0, 0.0), (100.0, 100.0 * 2.5f64.to_radians().tan()));
        assert_eq!(reading(tilted), "Level -2.5°");
        assert_eq!(reading(line((0.0, 0.0), (0.0, 50.0))), "Plumb +0.0°");
        assert_eq!(reading(line((1.0, 1.0), (1.0, 1.0))), "");
    }

    #[test]
    fn drawing_a_line_begins_extends_and_finishes() {
        let mut drawing = LineDrawing::default();
        assert!(!drawing.extend((1.0, 1.0)), "no line before the press");
        drawing.begin((10.0, 20.0));
        assert!(drawing.extend((30.0, 40.0)));
        assert_eq!(drawing.line(), Some(line((10.0, 20.0), (30.0, 40.0))));
        assert_eq!(drawing.finish(), Some(line((10.0, 20.0), (30.0, 40.0))));
        assert_eq!(drawing.line(), None);
        assert_eq!(drawing.finish(), None);
    }

    /// Where the oriented point at fractions `(u, v)` of the frame is in
    /// `tool`'s pixels.
    fn tool_point(tool: &CropTool, (u, v): (f64, f64)) -> (f64, f64) {
        let [top_left, top_right, _, bottom_left] = tool.frame_corners();
        (
            top_left.0 + (top_right.0 - top_left.0) * u + (bottom_left.0 - top_left.0) * v,
            top_left.1 + (top_right.1 - top_left.1) * u + (bottom_left.1 - top_left.1) * v,
        )
    }

    /// The fractions of the oriented frame at tool point `p`.
    fn frame_point(tool: &CropTool, p: (f64, f64)) -> (f64, f64) {
        let [top_left, top_right, _, bottom_left] = tool.frame_corners();
        let a = (top_right.0 - top_left.0, top_right.1 - top_left.1);
        let b = (bottom_left.0 - top_left.0, bottom_left.1 - top_left.1);
        let d = (p.0 - top_left.0, p.1 - top_left.1);
        let det = a.0 * b.1 - a.1 * b.0;
        ((d.0 * b.1 - d.1 * b.0) / det, (a.0 * d.1 - a.1 * d.0) / det)
    }

    #[test]
    fn the_line_lies_level_or_plumb_after_any_turn_and_flip() {
        // A line on the photo, as fractions of the oriented frame, drawn
        // where the tool shows it and found again after the ruler turns
        // the tool: it lies along an axis on screen in every orientation.
        let lines = [
            ((0.2, 0.40), (0.8, 0.46)),
            ((0.3, 0.9), (0.36, 0.1)),
            ((0.7, 0.2), (0.1, 0.25)),
        ];
        for turns in 0..4 {
            for flip in [false, true] {
                for start_degrees in [0.0, 7.5, -12.0] {
                    for (from, to) in lines {
                        let mut geometry = Geometry::default();
                        for _ in 0..turns {
                            geometry.rotate_clockwise();
                        }
                        if flip {
                            geometry.flip();
                        }
                        geometry.straighten_degrees = start_degrees;
                        let mut tool =
                            CropTool::new((6000, 4000), Orientation::NORMAL, geometry, None);
                        let drawn = line(tool_point(&tool, from), tool_point(&tool, to));
                        let ends = (
                            frame_point(&tool, drawn.start),
                            frame_point(&tool, drawn.end),
                        );
                        let axis = straighten(&mut tool, drawn).expect("a line");

                        let after = line(tool_point(&tool, ends.0), tool_point(&tool, ends.1));
                        let (found, turn) = after.levelling().expect("a line");
                        let case = format!(
                            "{turns} turns, flip {flip}, from {start_degrees}°, {from:?} -> {to:?}"
                        );
                        assert_eq!(found, axis, "{case}");
                        assert!(turn.abs() < 1e-3, "{case}: still {turn}° off");
                    }
                }
            }
        }
    }

    #[test]
    fn the_angle_stops_at_the_limit() {
        let geometry = Geometry {
            straighten_degrees: 40.0,
            ..Geometry::default()
        };
        let mut tool = CropTool::new((6000, 4000), Orientation::NORMAL, geometry, None);
        // 20° up to the right on screen: a 20° clockwise turn to level.
        let drawn = line((0.0, 0.0), (100.0, -100.0 * 20f64.to_radians().tan()));
        assert_eq!(straighten(&mut tool, drawn), Some(Axis::Horizontal));
        assert_eq!(tool.straighten_degrees(), Geometry::MAX_STRAIGHTEN);
        assert_eq!(straighten(&mut tool, line((3.0, 3.0), (3.0, 3.0))), None);
    }
}
