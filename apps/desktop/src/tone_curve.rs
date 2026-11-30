//! The Tone Curve's editor (#248): publishes the shown channel's curve to
//! `ToneCurveState` and turns presses and drags on the plot, its split
//! strip and the photo (the target adjustment tool) into edits. A drag is
//! a live preview, committed as one step when it ends.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use develop_settings::{ControlId, CurveChannel, ToneCurveAdjustments};
use image_domain::{MAX_CURVE_POINTS, ParametricCurve};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::edits::EditController;
use crate::{AppWindow, CurvePoint, Editor, ToneCurveState};

/// Curve units the target tool moves the curve per logical point of a
/// vertical drag on the photo (#253: per point, not per physical pixel, so
/// a Retina screen moves it as fast as any other).
const TARGET_UNITS_PER_POINT: f32 = 1.0;
/// How near (curve units) the target tool's tone must be to an existing
/// point to move it rather than add one.
const TARGET_GRAB: f32 = 4.0;
/// How far past the plot (curve units) a dragged point is taken off.
const REMOVE_BEYOND: f32 = 24.0;
/// The parametric regions' names, as the plot labels them, in the order
/// of [`REGIONS`].
const REGION_NAMES: [&str; 4] = ["Shadows", "Darks", "Lights", "Highlights"];
/// The parametric regions, left to right.
const REGIONS: [ControlId; 4] = [
    ControlId::CURVE_SHADOWS,
    ControlId::CURVE_DARKS,
    ControlId::CURVE_LIGHTS,
    ControlId::CURVE_HIGHLIGHTS,
];
/// Samples drawn along the shown curve.
const PATH_SAMPLES: usize = 65;

/// The editor's interaction, kept on the [`Editor`].
#[derive(Default)]
pub struct CurveTool {
    drag: RefCell<Option<Drag>>,
    /// The target tool's drag on the photo: where it began (logical
    /// points down) and the curve height it began at.
    target: Cell<Option<(f64, f32)>>,
}

enum Drag {
    /// A point curve's point: `points` are the channel's points as the
    /// drag began (with the point added by the press), `index` the one
    /// that moves with the pointer, offset by `offset`.
    Point {
        channel: CurveChannel,
        points: Vec<[f32; 2]>,
        index: usize,
        offset: [f32; 2],
        move_x: bool,
        changed: bool,
    },
    /// A press away from any point: a drag adds a point on the curve at
    /// that input and moves it.
    Pending {
        channel: CurveChannel,
        x: f32,
        y: f32,
    },
    /// A parametric region's amount, solved so the curve at the grabbed
    /// input `x` (curve units) passes through the pointer (#253).
    Region {
        id: ControlId,
        x: f32,
        changed: bool,
    },
    /// A press on the plot under the parametric curve, at `press`, that
    /// grabbed input `x`: the region's drag begins once the pointer moves
    /// more than `dead` from the press (curve units, across and up), so a
    /// click's jitter changes nothing.
    RegionPending {
        id: ControlId,
        x: f32,
        press: [f32; 2],
        dead: [f32; 2],
    },
}

/// The channel the editor shows.
pub fn channel(app: &AppWindow) -> CurveChannel {
    usize::try_from(app.global::<ToneCurveState>().get_channel())
        .ok()
        .and_then(|index| CurveChannel::ALL.get(index).copied())
        .unwrap_or(CurveChannel::Parametric)
}

fn channel_index(channel: CurveChannel) -> i32 {
    CurveChannel::ALL
        .iter()
        .position(|candidate| *candidate == channel)
        .and_then(|index| i32::try_from(index).ok())
        .unwrap_or_default()
}

/// The parametric region whose amount a press at `x` (curve units) moves.
pub fn region_at(curve: &ToneCurveAdjustments, x: f32) -> ControlId {
    let percent = x / 255.0 * 100.0;
    let [shadows, midtones, highlights] = curve.splits();
    if percent < shadows {
        ControlId::CURVE_SHADOWS
    } else if percent < midtones {
        ControlId::CURVE_DARKS
    } else if percent < highlights {
        ControlId::CURVE_LIGHTS
    } else {
        ControlId::CURVE_HIGHLIGHTS
    }
}

fn region_index(id: ControlId) -> usize {
    REGIONS
        .iter()
        .position(|region| *region == id)
        .unwrap_or(REGIONS.len() - 1)
}

fn amount_mut(curve: &mut ParametricCurve, id: ControlId) -> &mut f32 {
    match id {
        ControlId::CURVE_SHADOWS => &mut curve.shadows,
        ControlId::CURVE_DARKS => &mut curve.darks,
        ControlId::CURVE_LIGHTS => &mut curve.lights,
        _ => &mut curve.highlights,
    }
}

/// The input (curve units) a drag of region `id` grabbed at `x` solves
/// at. The curve is pinned at black and white, where no amount moves it,
/// and barely moves just inside them, so a grab there is moved in from
/// the end by an eighth of the end region's width (at least half a unit):
/// 8 units with the default splits, where Shadows or Highlights still
/// move the curve by 15 units.
pub fn grab_input(curve: &ToneCurveAdjustments, id: ControlId, x: f32) -> f32 {
    let [shadows, _, highlights] = curve.splits().map(|split| split / 100.0 * 255.0);
    let low = match id {
        ControlId::CURVE_SHADOWS => (shadows / 8.0).max(0.5),
        _ => 0.5,
    };
    let high = match id {
        ControlId::CURVE_HIGHLIGHTS => 255.0 - ((255.0 - highlights) / 8.0).max(0.5),
        _ => 254.5,
    };
    x.clamp(low, high)
}

/// How much of a press's grab distance the pointer moves before a
/// region's drag begins.
const REGION_DEAD_ZONE: f32 = 0.5;
/// Less than this (curve units) between the curve at -100 and at +100,
/// a region cannot move the curve at that input: its amount is kept.
const REGION_REACH_MIN: f32 = 0.01;

/// The whole amount of region `id` that brings the parametric curve at
/// input `x` nearest to output `y` (curve units), the other regions kept:
/// the curve at a fixed input rises with the region's amount, so a
/// bisection over `-100..=100` finds it. Beyond the region's reach it
/// stops at the limit; where the region cannot move the curve at all
/// (black and white are pinned) its amount is kept.
pub fn solve_region(curve: &ToneCurveAdjustments, id: ControlId, x: f32, y: f32) -> f32 {
    let mut parametric = curve.parametric();
    let current = *amount_mut(&mut parametric, id);
    let input = (x / 255.0).clamp(0.0, 1.0);
    let at = |amount: i32| {
        let mut moved = parametric;
        *amount_mut(&mut moved, id) = amount as f32;
        moved.evaluate(input) * 255.0
    };
    let (mut low, mut high) = (
        ParametricCurve::AMOUNT_MIN as i32,
        ParametricCurve::AMOUNT_MAX as i32,
    );
    if at(high) - at(low) < REGION_REACH_MIN {
        return current;
    }
    if at(high) <= y {
        return high as f32;
    }
    if at(low) >= y {
        return low as f32;
    }
    // at(low) < y < at(high) throughout.
    while high - low > 1 {
        let middle = (low + high) / 2;
        if at(middle) < y {
            low = middle;
        } else {
            high = middle;
        }
    }
    let nearest = if (at(high) - y).abs() < (y - at(low)).abs() {
        high
    } else {
        low
    };
    nearest as f32
}

/// "Lights +23": the region and its amount, as the plot labels it.
fn region_label(curve: &ToneCurveAdjustments, id: ControlId) -> String {
    let mut parametric = curve.parametric();
    let amount = *amount_mut(&mut parametric, id);
    let name = REGION_NAMES[region_index(id)];
    if amount.round() == 0.0 {
        format!("{name} 0")
    } else {
        format!("{name} {amount:+.0}")
    }
}

/// `channel`'s output (curve units) for an input `x` (curve units).
fn curve_at(curve: &ToneCurveAdjustments, channel: CurveChannel, x: f32) -> f32 {
    let curves = curve.curves();
    let input = (x / 255.0).clamp(0.0, 1.0);
    let output = match curves.point_curve(channel) {
        Some(point) => point.evaluate(input),
        None => curves.parametric.evaluate(input),
    };
    (output * 255.0).clamp(0.0, 255.0)
}

/// The shown curve as SVG commands in a 255 x 255 box, y down.
fn path(curve: &ToneCurveAdjustments, channel: CurveChannel) -> String {
    let curves = curve.curves();
    let samples = match curves.point_curve(channel) {
        Some(point) => point.samples(PATH_SAMPLES),
        None => curves.parametric.samples(PATH_SAMPLES),
    };
    let last = (samples.len() - 1).max(1) as f32;
    samples
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let x = index as f32 / last * 255.0;
            let y = 255.0 - value.clamp(0.0, 1.0) * 255.0;
            format!("{} {x:.1} {y:.1}", if index == 0 { "M" } else { "L" })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The channels that change the photo, by label: the collapsed heading's
/// note.
pub fn summary(curve: &ToneCurveAdjustments) -> String {
    let mut parts: Vec<&str> = CurveChannel::ALL
        .into_iter()
        .filter(|channel| !curve.is_channel_identity(*channel))
        .map(CurveChannel::label)
        .collect();
    if parts.is_empty() && curve.splits() != ParametricCurve::DEFAULT_SPLITS {
        parts.push("Splits");
    }
    parts.join(" · ")
}

fn description(curve: &ToneCurveAdjustments, channel: CurveChannel) -> String {
    match channel {
        CurveChannel::Parametric => {
            let [shadows, midtones, highlights] = curve.splits();
            format!(
                "Parametric: Highlights {:+.0}, Lights {:+.0}, Darks {:+.0}, Shadows {:+.0}; \
                 splits {shadows:.0}, {midtones:.0}, {highlights:.0} %",
                curve.highlights, curve.lights, curve.darks, curve.shadows
            )
        }
        _ => format!(
            "{} point curve: {}",
            channel.label(),
            curve
                .shown_points(channel)
                .iter()
                .map(|[x, y]| format!("{x:.0} → {y:.0}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Publishes the shown channel's curve, points and splits.
pub fn sync(app: &AppWindow, edits: &EditController) {
    let state = app.global::<ToneCurveState>();
    let curve = edits.tone_curve();
    let channel = channel(app);
    let points: Vec<CurvePoint> = match channel {
        CurveChannel::Parametric => Vec::new(),
        _ => curve
            .shown_points(channel)
            .iter()
            .map(|[x, y]| CurvePoint { x: *x, y: *y })
            .collect(),
    };
    if state.get_points().iter().ne(points.iter().cloned()) {
        state.set_points(ModelRc::new(VecModel::from(points)));
    }
    let splits = curve.splits().to_vec();
    if state.get_splits().iter().ne(splits.iter().copied()) {
        state.set_splits(ModelRc::new(VecModel::from(splits)));
    }
    let labels: Vec<slint::SharedString> = REGIONS
        .iter()
        .map(|id| region_label(curve, *id).into())
        .collect();
    if state.get_region_labels().iter().ne(labels.iter().cloned()) {
        state.set_region_labels(ModelRc::new(VecModel::from(labels)));
    }
    let edited: Vec<bool> = CurveChannel::ALL
        .into_iter()
        .map(|channel| !curve.is_channel_identity(channel))
        .collect();
    if state.get_edited().iter().ne(edited.iter().copied()) {
        state.set_edited(ModelRc::new(VecModel::from(edited)));
    }
    state.set_path(path(curve, channel).into());
    state.set_summary(summary(curve).into());
    state.set_description(description(curve, channel).into());
}

impl Editor {
    /// Shows `channel` in the editor.
    pub(crate) fn select_curve_channel(&self, channel: CurveChannel) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        self.end_curve_drag();
        app.global::<ToneCurveState>()
            .set_channel(channel_index(channel));
        sync(&app, &self.edits.borrow());
    }

    /// Replaces the Tone Curve as one step.
    pub(crate) fn set_tone_curve(&self, curve: ToneCurveAdjustments, label: &str) {
        self.finish_crop();
        let change = self.edits.borrow_mut().set_tone_curve(curve, label);
        self.apply(change);
    }

    fn preview_tone_curve(&self, curve: ToneCurveAdjustments) {
        let change = self.edits.borrow_mut().preview_tone_curve(curve);
        self.apply(change);
    }

    fn set_curve_feedback(&self, active: Option<usize>, readout: &str) {
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<ToneCurveState>();
            state.set_active(
                active
                    .and_then(|index| i32::try_from(index).ok())
                    .unwrap_or(-1),
            );
            state.set_readout(readout.into());
        }
    }

    /// Shows the region a drag moves: shaded on the plot, with a handle
    /// on the curve at the grabbed input `x` (curve units); `None` hides
    /// them.
    fn set_region_feedback(&self, region: Option<(ControlId, f32)>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<ToneCurveState>();
        match region {
            Some((id, x)) => {
                let curve = self.edits.borrow().tone_curve().clone();
                let index = i32::try_from(region_index(id)).unwrap_or(-1);
                state.set_region(index);
                state.set_handle_x(x.clamp(0.0, 255.0));
                state.set_handle_y(curve_at(&curve, CurveChannel::Parametric, x));
            }
            None => {
                state.set_region(-1);
                state.set_handle_x(-1.0);
                state.set_handle_y(-1.0);
            }
        }
    }

    /// Starts a drag of the region beneath input `x` (curve units), at
    /// once (the target tool's, which moves the curve from where it is)
    /// or, for a press on the plot at `y` with grab distance `tolerance`,
    /// once the pointer has moved.
    fn begin_region_drag(&self, x: f32, press: Option<(f32, [f32; 2])>) {
        let (id, grabbed) = {
            let edits = self.edits.borrow();
            let curve = edits.tone_curve();
            let id = region_at(curve, x);
            (id, grab_input(curve, id, x))
        };
        *self.curve_tool.drag.borrow_mut() = Some(match press {
            Some((y, tolerance)) => Drag::RegionPending {
                id,
                x: grabbed,
                press: [x, y],
                dead: tolerance.map(|value| value * REGION_DEAD_ZONE),
            },
            None => Drag::Region {
                id,
                x: grabbed,
                changed: false,
            },
        });
        self.set_region_feedback(Some((id, grabbed)));
    }

    /// A press on the plot at `x`, `y` (curve units): a point within
    /// `tolerance` is taken; elsewhere a drag adds a point where the press
    /// was and moves it with the pointer. A press alone adds nothing, so
    /// the first press of a double-click leaves no step. Under the
    /// parametric curve it takes the region beneath the pointer, whose
    /// amount the drag then solves for so the curve at that input follows
    /// the pointer.
    pub(crate) fn curve_press(&self, x: f32, y: f32, tolerance: [f32; 2]) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        self.end_curve_drag();
        self.finish_crop();
        let channel = channel(&app);
        let curve = self.edits.borrow().tone_curve().clone();
        if channel == CurveChannel::Parametric {
            self.begin_region_drag(x.clamp(0.0, 255.0), Some((y, tolerance)));
            return;
        }
        let points = curve.shown_points(channel);
        if let Some(index) = nearest_point(&points, x, y, tolerance) {
            let [px, py] = points[index];
            self.set_curve_feedback(Some(index), &readout(points[index]));
            *self.curve_tool.drag.borrow_mut() = Some(Drag::Point {
                channel,
                points,
                index,
                offset: [px - x, py - y],
                move_x: true,
                changed: false,
            });
            return;
        }
        *self.curve_tool.drag.borrow_mut() = Some(Drag::Pending { channel, x, y });
    }

    /// Starts moving a point just added to `points`, previewing it.
    fn begin_point_drag(
        &self,
        channel: CurveChannel,
        points: Vec<[f32; 2]>,
        index: usize,
        offset: [f32; 2],
        move_x: bool,
    ) {
        let mut curve = self.edits.borrow().tone_curve().clone();
        if curve.set_points(channel, &points).is_ok() {
            self.preview_tone_curve(curve);
        }
        self.set_curve_feedback(Some(index), &readout(points[index]));
        *self.curve_tool.drag.borrow_mut() = Some(Drag::Point {
            channel,
            points,
            index,
            offset,
            move_x,
            changed: true,
        });
    }

    /// The pointer of a press on the plot (or the target tool's) moved to
    /// `x`, `y` (curve units).
    pub(crate) fn curve_drag(&self, x: f32, y: f32) {
        let drag = self.curve_tool.drag.borrow_mut().take();
        match drag {
            None => {}
            Some(Drag::Pending {
                channel,
                x: x0,
                y: y0,
            }) => {
                if (x - x0).abs() < 1.0 && (y - y0).abs() < 1.0 {
                    *self.curve_tool.drag.borrow_mut() = Some(Drag::Pending {
                        channel,
                        x: x0,
                        y: y0,
                    });
                    return;
                }
                // The new point is where the press was, so from here on it
                // is under the pointer (#253).
                let points = self.edits.borrow().tone_curve().shown_points(channel);
                if let Some((points, index)) = with_point(&points, [x0, y0]) {
                    self.begin_point_drag(channel, points, index, [0.0, 0.0], true);
                    self.curve_drag(x, y);
                }
            }
            Some(Drag::RegionPending {
                id,
                x: grabbed,
                press,
                dead,
            }) => {
                if (x - press[0]).abs() <= dead[0] && (y - press[1]).abs() <= dead[1] {
                    *self.curve_tool.drag.borrow_mut() = Some(Drag::RegionPending {
                        id,
                        x: grabbed,
                        press,
                        dead,
                    });
                    return;
                }
                *self.curve_tool.drag.borrow_mut() = Some(Drag::Region {
                    id,
                    x: grabbed,
                    changed: false,
                });
                self.curve_drag(x, y);
            }
            Some(Drag::Region { id, x: grabbed, .. }) => {
                let value = solve_region(self.edits.borrow().tone_curve(), id, grabbed, y);
                let change = self.edits.borrow_mut().preview(id.as_str(), value);
                *self.curve_tool.drag.borrow_mut() = Some(Drag::Region {
                    id,
                    x: grabbed,
                    changed: true,
                });
                self.apply(change);
                self.set_region_feedback(Some((id, grabbed)));
            }
            Some(Drag::Point {
                channel,
                points,
                index,
                offset,
                move_x,
                ..
            }) => {
                let target = [x + offset[0], y + offset[1]];
                let end = index == 0 || index + 1 == points.len();
                let outside = target
                    .iter()
                    .any(|value| *value < -REMOVE_BEYOND || *value > 255.0 + REMOVE_BEYOND);
                let mut moved = points.clone();
                if outside && !end {
                    moved.remove(index);
                    self.set_curve_feedback(None, "Remove");
                } else {
                    moved[index] = moved_point(&points, index, target, move_x);
                    self.set_curve_feedback(Some(index), &readout(moved[index]));
                }
                let mut curve = self.edits.borrow().tone_curve().clone();
                if curve.set_points(channel, &moved).is_ok() {
                    self.preview_tone_curve(curve);
                }
                *self.curve_tool.drag.borrow_mut() = Some(Drag::Point {
                    channel,
                    points,
                    index,
                    offset,
                    move_x,
                    changed: true,
                });
            }
        }
    }

    /// The press ended: a changed curve is committed as one step.
    pub(crate) fn curve_release(&self) {
        self.set_curve_feedback(None, "");
        self.set_region_feedback(None);
        let drag = self.curve_tool.drag.borrow_mut().take();
        let change = match drag {
            Some(Drag::Point {
                channel,
                changed: true,
                ..
            }) => Ok(self
                .edits
                .borrow_mut()
                .commit(&format!("Tone Curve {}", channel.label()))),
            Some(Drag::Region {
                id, changed: true, ..
            }) => self.edits.borrow_mut().release(id.as_str()),
            _ => return,
        };
        self.apply(change);
    }

    /// Ends a drag on the curve, keeping what it did.
    pub(crate) fn end_curve_drag(&self) {
        self.curve_tool.target.set(None);
        if self.curve_tool.drag.borrow().is_some() {
            self.curve_release();
        }
    }

    /// A double-click on the plot: on a point it takes the point off (an
    /// end point goes back to its corner); elsewhere it resets the shown
    /// channel.
    pub(crate) fn curve_double_clicked(&self, x: f32, y: f32, tolerance: [f32; 2]) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        self.end_curve_drag();
        let channel = channel(&app);
        let mut curve = self.edits.borrow().tone_curve().clone();
        if channel == CurveChannel::Parametric {
            reset_channel(&mut curve, channel);
            self.set_tone_curve(curve, "Reset Tone Curve Parametric");
            return;
        }
        let mut points = curve.shown_points(channel);
        let label = match nearest_point(&points, x, y, tolerance) {
            Some(0) => {
                points[0] = [0.0, 0.0];
                format!("Tone Curve {}", channel.label())
            }
            Some(index) if index + 1 == points.len() => {
                points[index] = [255.0, 255.0];
                format!("Tone Curve {}", channel.label())
            }
            Some(index) => {
                points.remove(index);
                format!("Tone Curve {}", channel.label())
            }
            None => {
                points.clear();
                format!("Reset Tone Curve {}", channel.label())
            }
        };
        if curve.set_points(channel, &points).is_ok() {
            self.set_tone_curve(curve, &label);
        }
    }

    /// A split handle dragged to `percent`.
    pub(crate) fn curve_split_moved(&self, index: usize, percent: f32) {
        self.finish_crop();
        let mut curve = self.edits.borrow().tone_curve().clone();
        curve.set_split(index, percent);
        self.preview_tone_curve(curve);
    }

    pub(crate) fn curve_split_released(&self) {
        let change = self.edits.borrow_mut().commit("Tone Curve Splits");
        self.apply(Ok(change));
    }

    /// A double-clicked split handle goes back to its default, as far as
    /// its neighbours allow.
    pub(crate) fn curve_split_reset(&self, index: usize) {
        let mut curve = self.edits.borrow().tone_curve().clone();
        if let Some(default) = ParametricCurve::DEFAULT_SPLITS.get(index) {
            curve.set_split(index, *default);
            self.set_tone_curve(curve, "Tone Curve Splits");
        }
    }

    /// Arms or disarms the target adjustment tool.
    pub(crate) fn set_curve_targeting(&self, armed: bool) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let armed = armed && app.get_controls_enabled() && !self.develop.is_crop_mode();
        self.end_curve_drag();
        let state = app.global::<ToneCurveState>();
        state.set_targeting(armed);
        state.set_marker(-1.0);
        if armed {
            self.develop.set_picking(false);
            if self.mixer_targeting() {
                self.set_mixer_target(false);
            }
            app.set_status_label(
                format!(
                    "Drag up or down on the photo to adjust the {} curve (Esc ends)",
                    channel(&app).label()
                )
                .into(),
            );
        }
    }

    /// The target tool's tone under `screen` (curve units): where it
    /// enters the shown channel's curve ([`curve_input`]).
    fn curve_tone(&self, app: &AppWindow, screen: (f64, f64)) -> Result<f32, String> {
        let rgb = self.develop.pick_tone(screen)?;
        let curve = self.edits.borrow().tone_curve().clone();
        Ok(curve_input(&curve, channel(app), rgb))
    }

    /// The target tool pressed on the photo at `screen` (physical pixels,
    /// its vertical drag measured in logical points):
    /// it takes the region, or the point, where that tone falls (adding a
    /// point on the curve there if none is near).
    pub(crate) fn curve_target_down(&self, screen: (f64, f64)) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        self.end_curve_drag();
        self.finish_crop();
        let tone = match self.curve_tone(&app, screen) {
            Ok(tone) => tone,
            Err(reason) => {
                app.set_status_label(reason.into());
                return;
            }
        };
        let state = app.global::<ToneCurveState>();
        state.set_marker(tone);
        let channel = channel(&app);
        let curve = self.edits.borrow().tone_curve().clone();
        let down = screen.1 / f64::from(app.window().scale_factor());
        if channel == CurveChannel::Parametric {
            self.begin_region_drag(tone, None);
            let base = match *self.curve_tool.drag.borrow() {
                Some(Drag::Region { x, .. }) => curve_at(&curve, channel, x),
                _ => curve_at(&curve, channel, tone),
            };
            self.curve_tool.target.set(Some((down, base)));
            return;
        }
        let points = curve.shown_points(channel);
        let near = points
            .iter()
            .enumerate()
            .filter(|(_, point)| (point[0] - tone).abs() <= TARGET_GRAB)
            .min_by(|a, b| (a.1[0] - tone).abs().total_cmp(&(b.1[0] - tone).abs()))
            .map(|(index, _)| index);
        match near {
            Some(index) => {
                let base = points[index][1];
                self.set_curve_feedback(Some(index), &readout(points[index]));
                *self.curve_tool.drag.borrow_mut() = Some(Drag::Point {
                    channel,
                    points,
                    index,
                    offset: [0.0, 0.0],
                    move_x: false,
                    changed: false,
                });
                self.curve_tool.target.set(Some((down, base)));
            }
            None => {
                let on_line = curve_at(&curve, channel, tone);
                match with_point(&points, [tone, on_line]) {
                    Some((points, index)) => {
                        self.begin_point_drag(channel, points, index, [0.0, 0.0], false);
                        self.curve_tool.target.set(Some((down, on_line)));
                    }
                    None => app.set_status_label(
                        format!("the curve has its {MAX_CURVE_POINTS} points").into(),
                    ),
                }
            }
        }
    }

    /// The target tool's pointer moved: while pressed the curve follows
    /// the vertical drag; otherwise the plot marks the tone beneath it.
    pub(crate) fn curve_target_move(&self, screen: (f64, f64), pressed: bool) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        if pressed {
            if let Some((y0, base)) = self.curve_tool.target.get() {
                let down = screen.1 / f64::from(app.window().scale_factor());
                let mut y = base - (down - y0) as f32 * TARGET_UNITS_PER_POINT;
                // Its point stays on the plot: dragging it off is the
                // plot's gesture for taking a point away.
                if matches!(*self.curve_tool.drag.borrow(), Some(Drag::Point { .. })) {
                    y = y.clamp(0.0, 255.0);
                }
                self.curve_drag(0.0, y);
            }
            return;
        }
        let marker = self.curve_tone(&app, screen).unwrap_or(-1.0);
        app.global::<ToneCurveState>().set_marker(marker);
    }

    pub(crate) fn curve_target_up(&self) {
        self.curve_tool.target.set(None);
        self.curve_release();
    }

    pub(crate) fn curve_target_exit(&self) {
        if let Some(app) = self.app.upgrade()
            && self.curve_tool.target.get().is_none()
        {
            app.global::<ToneCurveState>().set_marker(-1.0);
        }
    }
}

/// Where a display pixel `rgb` (`0..=1`, before the curves) enters
/// `channel`'s curve, in curve units: the curves run parametric, then
/// RGB, then each channel's own, so the RGB curve sees the parametric
/// curve's output and the red, green and blue curves the RGB curve's.
/// The parametric and RGB curves take the luma, the others their channel.
fn curve_input(curve: &ToneCurveAdjustments, channel: CurveChannel, rgb: [f32; 3]) -> f32 {
    let curves = curve.curves();
    let luma = |[red, green, blue]: [f32; 3]| 0.2126 * red + 0.7152 * green + 0.0722 * blue;
    let rgb = rgb.map(|value| value.clamp(0.0, 1.0));
    let value = match channel {
        CurveChannel::Parametric => luma(rgb),
        CurveChannel::Rgb => luma(rgb.map(|value| curves.parametric.evaluate(value))),
        CurveChannel::Red => curves.master(rgb[0]),
        CurveChannel::Green => curves.master(rgb[1]),
        CurveChannel::Blue => curves.master(rgb[2]),
    };
    value.clamp(0.0, 1.0) * 255.0
}

/// Resets `channel`: its points, or the parametric curve's amounts and
/// splits.
pub fn reset_channel(curve: &mut ToneCurveAdjustments, channel: CurveChannel) {
    let neutral = ToneCurveAdjustments::default();
    match channel {
        CurveChannel::Parametric => {
            curve.highlights = neutral.highlights;
            curve.lights = neutral.lights;
            curve.darks = neutral.darks;
            curve.shadows = neutral.shadows;
            curve.set_splits(neutral.splits());
        }
        _ => {
            // Clearing to none cannot fail.
            let _ = curve.set_points(channel, &[]);
        }
    }
}

fn readout([x, y]: [f32; 2]) -> String {
    format!("{x:.0} → {y:.0}")
}

/// The point nearest `x`, `y` within `tolerance` (across, up).
fn nearest_point(points: &[[f32; 2]], x: f32, y: f32, tolerance: [f32; 2]) -> Option<usize> {
    points
        .iter()
        .enumerate()
        .filter(|(_, [px, py])| (px - x).abs() <= tolerance[0] && (py - y).abs() <= tolerance[1])
        .min_by(|(_, a), (_, b)| {
            let distance = |[px, py]: &&[f32; 2]| {
                ((px - x) / tolerance[0].max(f32::EPSILON)).powi(2)
                    + ((py - y) / tolerance[1].max(f32::EPSILON)).powi(2)
            };
            distance(a).total_cmp(&distance(b))
        })
        .map(|(index, _)| index)
}

/// `points` with `point` added in order (rounded, as stored), and its
/// index; `None` when the curve is full or a point has that input.
fn with_point(points: &[[f32; 2]], point: [f32; 2]) -> Option<(Vec<[f32; 2]>, usize)> {
    let point = point.map(|value| value.round().clamp(0.0, 255.0));
    if points.len() >= MAX_CURVE_POINTS || points.iter().any(|[x, _]| *x == point[0]) {
        return None;
    }
    let index = points.partition_point(|[x, _]| *x < point[0]);
    let mut points = points.to_vec();
    points.insert(index, point);
    Some((points, index))
}

/// Where point `index` goes for a pointer at `target`: inside the plot,
/// and between its neighbours' inputs so the points keep their order.
fn moved_point(points: &[[f32; 2]], index: usize, target: [f32; 2], move_x: bool) -> [f32; 2] {
    let [x, _] = points[index];
    let low = index
        .checked_sub(1)
        .map_or(0.0, |before| points[before][0] + 1.0);
    let high = points.get(index + 1).map_or(255.0, |after| after[0] - 1.0);
    let x = if move_x && low <= high {
        target[0].round().clamp(low, high)
    } else {
        x
    };
    [x, target[1].round().clamp(0.0, 255.0)]
}

/// Wires the editor's callbacks.
pub fn install(app: &AppWindow, editor: &Rc<Editor>) {
    let state = app.global::<ToneCurveState>();
    let handler = Rc::clone(editor);
    state.on_select_channel(move |index| {
        if let Some(channel) = usize::try_from(index)
            .ok()
            .and_then(|index| CurveChannel::ALL.get(index))
        {
            handler.select_curve_channel(*channel);
        }
    });
    let handler = Rc::clone(editor);
    state.on_press(move |x, y, across, up| handler.curve_press(x, y, [across, up]));
    let handler = Rc::clone(editor);
    state.on_drag(move |x, y| handler.curve_drag(x, y));
    let handler = Rc::clone(editor);
    state.on_release(move || handler.curve_release());
    let handler = Rc::clone(editor);
    state.on_double_clicked(move |x, y, across, up| {
        handler.curve_double_clicked(x, y, [across, up]);
    });
    let handler = Rc::clone(editor);
    state.on_split_moved(move |index, percent| {
        if let Ok(index) = usize::try_from(index) {
            handler.curve_split_moved(index, percent);
        }
    });
    let handler = Rc::clone(editor);
    state.on_split_released(move || handler.curve_split_released());
    let handler = Rc::clone(editor);
    state.on_split_reset(move |index| {
        if let Ok(index) = usize::try_from(index) {
            handler.curve_split_reset(index);
        }
    });
    let (handler, ui) = (Rc::clone(editor), app.as_weak());
    state.on_toggle_target(move || {
        let armed = ui
            .upgrade()
            .is_some_and(|app| app.global::<ToneCurveState>().get_targeting());
        handler.set_curve_targeting(!armed);
    });
    let handler = Rc::clone(editor);
    state.on_target_down(move |x, y| handler.curve_target_down((f64::from(x), f64::from(y))));
    let handler = Rc::clone(editor);
    state.on_target_move(move |x, y, pressed| {
        handler.curve_target_move((f64::from(x), f64::from(y)), pressed);
    });
    let handler = Rc::clone(editor);
    state.on_target_up(move || handler.curve_target_up());
    let handler = Rc::clone(editor);
    state.on_target_exit(move || handler.curve_target_exit());
}

/// The editor's state for `ui.inspect`.
pub fn inspect(app: &AppWindow, edits: &EditController) -> serde_json::Value {
    let curve = edits.tone_curve();
    let state = app.global::<ToneCurveState>();
    let points = |channel| -> Vec<[f32; 2]> { curve.points(channel).to_vec() };
    serde_json::json!({
        "channel": channel(app).id(),
        "targeting": state.get_targeting(),
        "edited": CurveChannel::ALL
            .into_iter()
            .filter(|channel| !curve.is_channel_identity(*channel))
            .map(CurveChannel::id)
            .collect::<Vec<_>>(),
        "summary": state.get_summary().as_str(),
        "splits": curve.splits(),
        "points": {
            "rgb": points(CurveChannel::Rgb),
            "red": points(CurveChannel::Red),
            "green": points(CurveChannel::Green),
            "blue": points(CurveChannel::Blue),
        },
        "shown_points": state
            .get_points()
            .iter()
            .map(|point| [point.x, point.y])
            .collect::<Vec<_>>(),
        "active": state.get_active(),
        "marker": state.get_marker(),
        "region": usize::try_from(state.get_region())
            .ok()
            .and_then(|index| REGIONS.get(index))
            .map(|id| id.as_str()),
        "handle": (state.get_handle_x() >= 0.0)
            .then(|| [state.get_handle_x(), state.get_handle_y()]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_target_tool_reads_the_tone_entering_the_shown_curve() {
        let mut curve = ToneCurveAdjustments::default();
        let grey = [0.4, 0.4, 0.4];
        for channel in CurveChannel::ALL {
            let input = curve_input(&curve, channel, grey);
            assert!((input - 102.0).abs() < 0.01, "{channel:?}: {input}");
        }
        curve.darks = 60.0;
        curve
            .set_points(
                CurveChannel::Rgb,
                &[[0.0, 0.0], [90.0, 140.0], [255.0, 255.0]],
            )
            .unwrap();
        let curves = curve.curves();
        let parametric = curves.parametric.evaluate(0.4);
        assert!(parametric > 0.45, "the darks lift it: {parametric}");
        assert_eq!(
            curve_input(&curve, CurveChannel::Parametric, grey),
            0.4 * 255.0
        );
        let rgb = curve_input(&curve, CurveChannel::Rgb, grey);
        assert!((rgb - parametric * 255.0).abs() < 0.01, "{rgb}");
        let red = curve_input(&curve, CurveChannel::Red, [0.4, 0.1, 0.9]);
        let master = curves.point.evaluate(parametric);
        assert!(master > parametric + 0.05, "the RGB curve lifts it");
        assert!((red - master * 255.0).abs() < 0.01, "{red}");
        let blue = curve_input(&curve, CurveChannel::Blue, [0.4, 0.1, 0.9]);
        assert!((blue - curves.master(0.9) * 255.0).abs() < 0.01, "{blue}");
    }

    #[test]
    fn a_press_takes_the_region_beneath_it() {
        let mut curve = ToneCurveAdjustments::default();
        assert_eq!(region_at(&curve, 10.0), ControlId::CURVE_SHADOWS);
        assert_eq!(region_at(&curve, 100.0), ControlId::CURVE_DARKS);
        assert_eq!(region_at(&curve, 150.0), ControlId::CURVE_LIGHTS);
        assert_eq!(region_at(&curve, 250.0), ControlId::CURVE_HIGHLIGHTS);
        curve.set_splits([20.0, 42.0, 72.0]);
        assert_eq!(region_at(&curve, 0.3 * 255.0), ControlId::CURVE_DARKS);
        assert_eq!(region_at(&curve, 0.6 * 255.0), ControlId::CURVE_LIGHTS);
    }

    #[test]
    fn a_region_drag_solves_for_the_curve_through_the_pointer() {
        let mut shaped = ToneCurveAdjustments {
            lights: 12.0,
            darks: -10.0,
            shadows: -16.0,
            ..ToneCurveAdjustments::default()
        };
        shaped.set_splits([20.0, 42.0, 72.0]);
        let mut narrow = ToneCurveAdjustments {
            highlights: 100.0,
            shadows: -100.0,
            ..ToneCurveAdjustments::default()
        };
        narrow.set_splits([5.0, 50.0, 95.0]);
        for curve in [ToneCurveAdjustments::default(), shaped, narrow] {
            for step in 0..=51 {
                let x = step as f32 * 5.0;
                let id = region_at(&curve, x);
                let at = |amount: f32| {
                    let mut moved = curve.parametric();
                    *amount_mut(&mut moved, id) = amount;
                    moved.evaluate(x / 255.0) * 255.0
                };
                // The curve at a fixed input rises with the amount, which
                // the bisection relies on.
                for amount in -100..100 {
                    let (low, high) = (at(amount as f32), at(amount as f32 + 1.0));
                    assert!(high >= low - 1e-3, "{x} {id:?} {amount}: {low} > {high}");
                }
                let (bottom, top) = (at(-100.0), at(100.0));
                let mut parametric = curve.parametric();
                let current = *amount_mut(&mut parametric, id);
                for target in 0..=51 {
                    let y = target as f32 * 5.0;
                    let solved = solve_region(&curve, id, x, y);
                    assert_eq!(solved, solved.round());
                    let reached = at(solved);
                    if top - bottom < REGION_REACH_MIN {
                        // Black and white are pinned: nothing to solve.
                        assert!(x == 0.0 || x == 255.0, "{x}");
                        assert_eq!(solved, current, "{x}, {y}: kept");
                    } else if (bottom..=top).contains(&y) {
                        assert!(
                            (reached - y).abs() <= 1.0,
                            "{x}, {y}: {} {solved} reaches {reached}",
                            id.as_str()
                        );
                    } else if y > top {
                        assert_eq!(solved, 100.0);
                    } else {
                        assert_eq!(solved, -100.0);
                    }
                }
            }
        }
        let curve = ToneCurveAdjustments::default();
        assert_eq!(
            solve_region(&curve, ControlId::CURVE_LIGHTS, 160.0, 160.0),
            0.0
        );
        let mut lifted = curve.clone();
        lifted.lights = solve_region(&curve, ControlId::CURVE_LIGHTS, 160.0, 180.0);
        assert!(lifted.lights > 0.0);
        assert_eq!(
            region_label(&lifted, ControlId::CURVE_LIGHTS),
            format!("Lights +{}", lifted.lights)
        );
        assert_eq!(region_label(&curve, ControlId::CURVE_DARKS), "Darks 0");
        lifted.shadows = -7.0;
        assert_eq!(
            region_label(&lifted, ControlId::CURVE_SHADOWS),
            "Shadows -7"
        );
    }

    #[test]
    fn a_grab_at_black_or_white_is_moved_in_and_never_snaps_to_the_limit() {
        let curve = ToneCurveAdjustments::default();
        // At the pinned ends no amount moves the curve: kept, not ±100.
        for (x, id) in [
            (0.0, ControlId::CURVE_SHADOWS),
            (255.0, ControlId::CURVE_HIGHLIGHTS),
        ] {
            for y in [0.0, 40.0, 128.0, 215.0, 255.0] {
                assert_eq!(solve_region(&curve, id, x, y), 0.0, "{x} {y}");
            }
        }
        // A grab there (the plot's inset, or the target tool on a clipped
        // pixel) solves an eighth of the end region in.
        assert_eq!(
            grab_input(&curve, ControlId::CURVE_SHADOWS, 0.0),
            63.75 / 8.0
        );
        assert_eq!(
            grab_input(&curve, ControlId::CURVE_HIGHLIGHTS, 255.0),
            255.0 - 63.75 / 8.0
        );
        assert_eq!(grab_input(&curve, ControlId::CURVE_LIGHTS, 160.0), 160.0);
        assert_eq!(grab_input(&curve, ControlId::CURVE_SHADOWS, 30.0), 30.0);
        let mut narrow = curve.clone();
        narrow.set_splits([5.0, 50.0, 95.0]);
        let x = grab_input(&narrow, ControlId::CURVE_HIGHLIGHTS, 255.0);
        assert!((253.0..255.0).contains(&x), "{x}");

        // The target tool on clipped white: the curve tone is exactly 255,
        // and a drag of a few points from the curve moves Highlights a
        // little, the curve at the grabbed input with it.
        let tone = curve_input(&curve, CurveChannel::Parametric, [1.0, 1.0, 1.0]);
        assert_eq!(tone, 255.0);
        for (white, id) in [
            (tone, ControlId::CURVE_HIGHLIGHTS),
            (0.0, ControlId::CURVE_SHADOWS),
        ] {
            assert_eq!(region_at(&curve, white), id);
            let x = grab_input(&curve, id, white);
            let base = curve_at(&curve, CurveChannel::Parametric, x);
            for drag in [-3.0_f32, -1.0, 1.0, 3.0] {
                let mut moved = curve.clone();
                let amount = solve_region(&curve, id, x, base + drag);
                assert!(amount.abs() < 50.0, "{} {drag}: {amount}", id.as_str());
                match id {
                    ControlId::CURVE_HIGHLIGHTS => moved.highlights = amount,
                    _ => moved.shadows = amount,
                }
                let reached = curve_at(&moved, CurveChannel::Parametric, x);
                if (0.0..=255.0).contains(&(base + drag)) {
                    assert!(
                        (reached - (base + drag)).abs() <= 1.0,
                        "{} {drag}: {reached}",
                        id.as_str()
                    );
                }
            }
        }
    }

    #[test]
    fn points_are_added_in_order_and_move_between_their_neighbours() {
        let points = vec![[0.0, 0.0], [128.0, 140.0], [255.0, 255.0]];
        let (added, index) = with_point(&points, [63.6, 70.2]).unwrap();
        assert_eq!(index, 1);
        assert_eq!(added[1], [64.0, 70.0]);
        assert!(with_point(&points, [128.2, 10.0]).is_none(), "same input");
        let full: Vec<[f32; 2]> = (0..MAX_CURVE_POINTS)
            .map(|index| [index as f32 * 10.0, 0.0])
            .collect();
        assert!(with_point(&full, [255.0, 255.0]).is_none());

        assert_eq!(
            moved_point(&points, 1, [300.0, -5.0], true),
            [254.0, 0.0],
            "stops short of the next point and the plot"
        );
        assert_eq!(moved_point(&points, 1, [10.0, 90.4], false), [128.0, 90.0]);
        assert_eq!(moved_point(&points, 0, [40.0, 20.0], true), [40.0, 20.0]);
        assert_eq!(nearest_point(&points, 125.0, 138.0, [4.0, 4.0]), Some(1));
        assert_eq!(nearest_point(&points, 120.0, 138.0, [4.0, 4.0]), None);
    }

    #[test]
    fn the_path_follows_the_shown_curve_and_the_summary_names_edits() {
        let mut curve = ToneCurveAdjustments::default();
        let straight = path(&curve, CurveChannel::Rgb);
        assert!(straight.starts_with("M 0.0 255.0 L"), "{straight}");
        assert!(straight.ends_with("255.0 0.0"), "{straight}");
        assert_eq!(summary(&curve), "");
        curve
            .set_points(
                CurveChannel::Red,
                &[[0.0, 0.0], [128.0, 160.0], [255.0, 255.0]],
            )
            .unwrap();
        curve.shadows = -20.0;
        assert_eq!(summary(&curve), "Parametric · Red");
        assert!(curve_at(&curve, CurveChannel::Red, 128.0) > 155.0);
        assert_eq!(curve_at(&curve, CurveChannel::Green, 128.0).round(), 128.0);
        reset_channel(&mut curve, CurveChannel::Parametric);
        assert_eq!(summary(&curve), "Red");
        reset_channel(&mut curve, CurveChannel::Red);
        assert!(curve.is_default());
    }
}
