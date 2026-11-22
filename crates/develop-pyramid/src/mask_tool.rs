//! The Masks tool's geometry on screen (#198): Slint-free, like
//! [`crate::CropTool`].
//!
//! Masks are placed in the as-shot frame (the stored frame under its EXIF
//! orientation, `image_domain::LocalShape`), so they stay on the content
//! through crop, straighten, the quarter turns and the warps. [`MaskFrame`]
//! maps that frame to the screen and back through the view's framing;
//! [`MaskTool`] draws the masks as polylines in physical screen pixels
//! ([`MaskTool::marks`]), finds what is under the pointer
//! ([`MaskTool::hit`]) and turns drags into new shapes. Handles and lines
//! keep their screen size at every zoom; the shapes follow the photo.
//!
//! The work is done in as-shot *pixels*, where distances and angles are
//! the photo's; shapes are stored as fractions of the as-shot frame, radii
//! as fractions of its long side. Angle snapping (Shift) is measured on
//! screen, so 45° looks like 45° on a straightened photo too.
//!
//! With the brush armed (step 5), a drag paints a stroke on the selected
//! brush mask, or on a new one: [`image_domain::BrushPainter`] updates its
//! raster as the pointer moves, and the release commits the stroke. The
//! brush stays armed for the next stroke.

use image_domain::{
    BrushPainter, BrushStroke, BrushStrokes, LocalShape, MAX_BRUSH_RADIUS, MAX_MASKS,
    MIN_BRUSH_RADIUS,
};

use crate::{Framing, ViewState};

type Point = (f64, f64);

/// Half the side of the square around a pin or handle that grabs it,
/// logical pixels.
pub const HANDLE_REACH: f64 = 8.0;
/// How far from a line (logical pixels) still grabs it.
pub const LINE_REACH: f64 = 5.0;
/// The band just outside a radial mask's outer edge that turns it
/// (logical pixels), as the crop tool's rotate zone (#186).
pub const ROTATE_BAND: f64 = 20.0;
/// How far (logical pixels) a press moves before it is a drag.
pub const DRAG_THRESHOLD: f64 = 3.0;
/// Shift's steps: the direction a linear gradient is drawn in, and a turn.
const DRAW_SNAP_DEGREES: f64 = 45.0;
const ROTATE_SNAP_DEGREES: f64 = 15.0;
/// Points per ellipse and per line on screen.
const ELLIPSE_SAMPLES: usize = 96;
const LINE_SAMPLES: usize = 24;
/// The hatching on a selected linear mask's full-effect side: spacing and
/// length along and out from the start line, logical pixels.
const HATCH_SPACING: f64 = 14.0;
const HATCH_LENGTH: f64 = 7.0;
/// As `develop_settings`'s `MIN_MASK_RADIUS`, `MAX_MASK_RADIUS` and
/// `MASK_POINT_REACH` (fractions), which the settings clamp to again.
const MIN_RADIUS: f64 = 0.002;
const MAX_RADIUS: f64 = 2.0;
const POINT_REACH: f64 = 1.0;
/// The shortest transition a linear mask keeps, in as-shot pixels.
const MIN_WIDTH: f64 = 1.0;
/// A new radial mask's feather and roundness (fractions), as
/// `develop_settings::MaskShape::RADIAL`'s.
const NEW_FEATHER: f32 = 0.5;
const NEW_ROUNDNESS: f32 = 1.0;

/// Points per circle of the brush's outline.
const BRUSH_SAMPLES: usize = 64;

/// Which kind of mask a drag on empty photo draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskKind {
    Linear,
    Radial,
    Brush,
}

impl MaskKind {
    /// The kind of a shape; `None` for a range (step 6), which has no
    /// place on the photo to draw.
    pub const fn of(shape: &LocalShape) -> Option<Self> {
        match shape {
            LocalShape::Linear { .. } => Some(Self::Linear),
            LocalShape::Radial { .. } => Some(Self::Radial),
            LocalShape::Brush(_) => Some(Self::Brush),
            LocalShape::Luminance { .. } | LocalShape::Colour { .. } => None,
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::Radial => "radial",
            Self::Brush => "brush",
        }
    }
}

/// The brush's settings for the next stroke (the tool's, not a mask's):
/// the radius a fraction of the as-shot long side, feather and flow
/// `0..=100`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushSettings {
    pub radius: f32,
    pub feather: f32,
    pub flow: f32,
    pub erase: bool,
}

impl Default for BrushSettings {
    fn default() -> Self {
        Self {
            radius: BrushStroke::DEFAULT_RADIUS,
            feather: BrushStroke::DEFAULT_FEATHER,
            flow: BrushStroke::DEFAULT_FLOW,
            erase: false,
        }
    }
}

impl BrushSettings {
    /// Every value in range; non-finite ones keep `self`'s.
    #[must_use]
    pub fn with(self, radius: f32, feather: f32, flow: f32, erase: bool) -> Self {
        let pick = |value: f32, old: f32| if value.is_finite() { value } else { old };
        Self {
            radius: pick(radius, self.radius).clamp(MIN_BRUSH_RADIUS, MAX_BRUSH_RADIUS),
            feather: pick(feather, self.feather).clamp(0.0, 100.0),
            flow: pick(flow, self.flow).clamp(0.0, 100.0),
            erase,
        }
    }

    /// The radius times `factor`, in range.
    #[must_use]
    pub fn resized(self, factor: f32) -> Self {
        self.with(self.radius * factor, self.feather, self.flow, self.erase)
    }

    /// A stroke of these settings, without points.
    pub fn dab(&self) -> BrushStroke {
        BrushStroke {
            points: Vec::new(),
            radius: self.radius,
            feather: self.feather,
            flow: self.flow,
            erase: self.erase,
        }
    }
}

/// The open photo's as-shot frame on screen: its framing, the view and
/// the window's scale factor.
#[derive(Clone, Copy, Debug)]
pub struct MaskFrame {
    framing: Framing,
    view: ViewState,
    scale: f64,
}

impl MaskFrame {
    pub fn new(framing: Framing, view: ViewState, scale_factor: f64) -> Self {
        Self {
            framing,
            view,
            scale: if scale_factor.is_finite() && scale_factor > 0.0 {
                scale_factor
            } else {
                1.0
            },
        }
    }

    pub const fn scale_factor(&self) -> f64 {
        self.scale
    }

    /// The as-shot frame's size in pixels.
    pub fn size(&self) -> (f64, f64) {
        let (w, h) = self.framing.oriented_size();
        let (w, h) = (f64::from(w), f64::from(h));
        if self.framing.user_orientation().swaps_axes() {
            (h, w)
        } else {
            (w, h)
        }
    }

    pub fn long_side(&self) -> f64 {
        let (w, h) = self.size();
        w.max(h)
    }

    pub fn short_side(&self) -> f64 {
        let (w, h) = self.size();
        w.min(h)
    }

    /// The screen point (physical pixels) of as-shot pixel `point`, or
    /// `None` where no output point shows it (past a warp's fold).
    pub fn to_screen(&self, point: Point) -> Option<Point> {
        let size = self.size();
        let oriented = self
            .framing
            .as_shot_to_oriented((point.0 / size.0, point.1 / size.1));
        let stored = self.framing.oriented_to_stored().apply(oriented);
        let output = self.framing.stored_to_output(stored)?;
        Some(self.view.image_to_screen(output))
    }

    /// The as-shot pixel under screen point `screen`.
    pub fn to_as_shot(&self, screen: Point) -> Option<Point> {
        let output = self.view.screen_to_image(screen);
        let stored = self.framing.output_to_stored().apply(output)?;
        let oriented = self.framing.oriented_to_stored().inverse()?.apply(stored);
        let (u, v) = self.framing.oriented_to_as_shot(oriented);
        let size = self.size();
        Some((u * size.0, v * size.1))
    }

    /// The photo on screen (the output's rectangle), physical pixels.
    fn photo_rect(&self) -> [f64; 4] {
        let (w, h) = self.framing.output_size();
        let a = self.view.image_to_screen((0.0, 0.0));
        let b = self.view.image_to_screen((f64::from(w), f64::from(h)));
        [a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1)]
    }

    fn fraction(&self, point: Point) -> (f32, f32) {
        let size = self.size();
        let clamp = |value: f64| value.clamp(-POINT_REACH, 1.0 + POINT_REACH) as f32;
        (clamp(point.0 / size.0), clamp(point.1 / size.1))
    }

    fn pixels(&self, point: (f32, f32)) -> Point {
        let size = self.size();
        (f64::from(point.0) * size.0, f64::from(point.1) * size.1)
    }

    /// The as-shot direction that shows as `screen_degrees` on screen at
    /// as-shot `at`, at about `length` pixels of it.
    fn screen_direction(&self, at: Point, screen_degrees: f64) -> Option<Point> {
        let origin = self.to_screen(at)?;
        let radians = screen_degrees.to_radians();
        let reach = 64.0 * self.scale;
        let target = self.to_as_shot((
            origin.0 + reach * radians.cos(),
            origin.1 + reach * radians.sin(),
        ))?;
        unit((target.0 - at.0, target.1 - at.1))
    }

    /// The screen angle (degrees) of as-shot direction `direction` at `at`.
    fn screen_degrees(&self, at: Point, direction: Point) -> Option<f64> {
        let unit = unit(direction)?;
        let reach = self.long_side() * 1e-3;
        let a = self.to_screen(at)?;
        let b = self.to_screen((at.0 + unit.0 * reach, at.1 + unit.1 * reach))?;
        Some((b.1 - a.1).atan2(b.0 - a.0).to_degrees())
    }

    /// `direction` (as-shot) turned so that it shows at the nearest
    /// multiple of `step` degrees on screen at `at`.
    fn snapped(&self, at: Point, direction: Point, step: f64) -> Point {
        let length = direction.0.hypot(direction.1);
        let Some(degrees) = self.screen_degrees(at, direction) else {
            return direction;
        };
        let snapped = (degrees / step).round() * step;
        self.screen_direction(at, snapped)
            .map_or(direction, |unit| (unit.0 * length, unit.1 * length))
    }
}

fn unit(vector: Point) -> Option<Point> {
    let length = vector.0.hypot(vector.1);
    (length.is_finite() && length > 0.0).then(|| (vector.0 / length, vector.1 / length))
}

fn sub(a: Point, b: Point) -> Point {
    (a.0 - b.0, a.1 - b.1)
}

fn add(a: Point, b: Point) -> Point {
    (a.0 + b.0, a.1 + b.1)
}

fn scale(a: Point, factor: f64) -> Point {
    (a.0 * factor, a.1 * factor)
}

fn dot(a: Point, b: Point) -> f64 {
    a.0 * b.0 + a.1 * b.1
}

fn distance(a: Point, b: Point) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// A radial mask in as-shot pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Ellipse {
    centre: Point,
    radius: Point,
    /// Radians, clockwise on a y-down frame.
    angle: f64,
    feather: f64,
    exponent: f64,
}

impl Ellipse {
    fn of(frame: &MaskFrame, shape: &LocalShape) -> Option<Self> {
        let LocalShape::Radial {
            centre,
            radius,
            angle,
            feather,
            roundness,
        } = *shape
        else {
            return None;
        };
        let long = frame.long_side();
        Some(Self {
            centre: frame.pixels(centre),
            radius: (
                f64::from(radius.0).max(MIN_RADIUS) * long,
                f64::from(radius.1).max(MIN_RADIUS) * long,
            ),
            angle: f64::from(angle).to_radians(),
            feather: f64::from(feather).clamp(0.0, 1.0),
            exponent: 2.0 * 4.0_f64.powf(1.0 - f64::from(roundness).clamp(0.0, 1.0)),
        })
    }

    fn axes(&self) -> (Point, Point) {
        let (sin, cos) = self.angle.sin_cos();
        ((cos, sin), (-sin, cos))
    }

    /// The as-shot point at local coordinates `local` (pixels).
    fn world(&self, local: Point) -> Point {
        let (u, v) = self.axes();
        add(self.centre, add(scale(u, local.0), scale(v, local.1)))
    }

    fn local(&self, point: Point) -> Point {
        let (u, v) = self.axes();
        let delta = sub(point, self.centre);
        (dot(delta, u), dot(delta, v))
    }

    /// The shape's own distance at `point`: 1 on the outer edge, `1 -
    /// feather` on the inner one.
    fn level(&self, point: Point) -> f64 {
        let (x, y) = self.local(point);
        let (x, y) = ((x / self.radius.0).abs(), (y / self.radius.1).abs());
        let n = self.exponent;
        (x.powf(n) + y.powf(n)).powf(1.0 / n)
    }

    /// The edge at `level` (1 the outer one), as-shot pixels.
    fn outline(&self, level: f64) -> Vec<Point> {
        let power = 2.0 / self.exponent;
        (0..=ELLIPSE_SAMPLES)
            .map(|step| {
                let t = std::f64::consts::TAU * step as f64 / ELLIPSE_SAMPLES as f64;
                let (sin, cos) = t.sin_cos();
                let x = cos.signum() * cos.abs().powf(power) * self.radius.0 * level;
                let y = sin.signum() * sin.abs().powf(power) * self.radius.1 * level;
                self.world((x, y))
            })
            .collect()
    }

    /// The four axis handles: +x, +y, -x, -y.
    fn handles(&self) -> [Point; 4] {
        [
            self.world((self.radius.0, 0.0)),
            self.world((0.0, self.radius.1)),
            self.world((-self.radius.0, 0.0)),
            self.world((0.0, -self.radius.1)),
        ]
    }

    fn shape(&self, frame: &MaskFrame, roundness: f32) -> LocalShape {
        let long = frame.long_side();
        let radius = |value: f64| (value / long).clamp(MIN_RADIUS, MAX_RADIUS) as f32;
        let mut degrees = self.angle.to_degrees().rem_euclid(360.0);
        if degrees > 180.0 {
            degrees -= 360.0;
        }
        LocalShape::Radial {
            centre: frame.fraction(self.centre),
            radius: (radius(self.radius.0), radius(self.radius.1)),
            angle: degrees as f32,
            feather: self.feather as f32,
            roundness,
        }
    }
}

/// The line through `through` across direction `along` (unit), as long
/// as the as-shot frame's diagonal both ways: clipped on screen later.
fn across(frame: &MaskFrame, through: Point, along: Point) -> Vec<Point> {
    let (w, h) = frame.size();
    let reach = w.hypot(h);
    (0..=LINE_SAMPLES)
        .map(|step| {
            let t = (step as f64 / LINE_SAMPLES as f64 * 2.0 - 1.0) * reach;
            add(through, scale(along, t))
        })
        .collect()
}

/// `points` (as-shot) on screen, split where a point has no screen place
/// and clipped to `rect`.
fn on_screen(frame: &MaskFrame, points: &[Point], rect: [f64; 4]) -> Vec<Vec<Point>> {
    let mut lines = Vec::new();
    let mut current: Vec<Point> = Vec::new();
    let mut previous: Option<Point> = None;
    for point in points {
        let Some(screen) = frame.to_screen(*point) else {
            if current.len() > 1 {
                lines.push(std::mem::take(&mut current));
            }
            current.clear();
            previous = None;
            continue;
        };
        if let Some(from) = previous {
            match clip(from, screen, rect) {
                Some((a, b)) => {
                    if current.last() != Some(&a) {
                        if current.len() > 1 {
                            lines.push(std::mem::take(&mut current));
                        }
                        current.clear();
                        current.push(a);
                    }
                    current.push(b);
                    if b != screen {
                        lines.push(std::mem::take(&mut current));
                    }
                }
                None => {
                    if current.len() > 1 {
                        lines.push(std::mem::take(&mut current));
                    }
                    current.clear();
                }
            }
        }
        previous = Some(screen);
    }
    if current.len() > 1 {
        lines.push(current);
    }
    lines
}

/// The segment `a`–`b` inside `rect` (Liang–Barsky).
fn clip(a: Point, b: Point, rect: [f64; 4]) -> Option<(Point, Point)> {
    let delta = sub(b, a);
    let (mut low, mut high) = (0.0_f64, 1.0_f64);
    for (p, q) in [
        (-delta.0, a.0 - rect[0]),
        (delta.0, rect[2] - a.0),
        (-delta.1, a.1 - rect[1]),
        (delta.1, rect[3] - a.1),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                low = low.max(t);
            } else {
                high = high.min(t);
            }
        }
    }
    (low <= high).then(|| (add(a, scale(delta, low)), add(a, scale(delta, high))))
}

/// The distance from `point` to the polylines `lines`.
fn polyline_distance(lines: &[Vec<Point>], point: Point) -> f64 {
    let mut best = f64::INFINITY;
    for line in lines {
        for pair in line.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let delta = sub(b, a);
            let length = dot(delta, delta);
            let t = if length > 0.0 {
                (dot(sub(point, a), delta) / length).clamp(0.0, 1.0)
            } else {
                0.0
            };
            best = best.min(distance(point, add(a, scale(delta, t))));
        }
    }
    best
}

/// `polyline` cut into dashes of `dash` with gaps of `gap` (the same
/// units), for a dashed line drawn without dash support.
pub fn dashes(polyline: &[Point], dash: f64, gap: f64) -> Vec<Vec<Point>> {
    let mut out = Vec::new();
    if dash <= 0.0 || polyline.len() < 2 {
        return vec![polyline.to_vec()];
    }
    let period = dash + gap.max(0.0);
    let mut phase = 0.0_f64;
    let mut current: Vec<Point> = vec![polyline[0]];
    for pair in polyline.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let length = distance(a, b);
        let mut travelled = 0.0;
        while travelled < length {
            let drawing = phase < dash;
            let left = if drawing {
                dash - phase
            } else {
                period - phase
            };
            let step = left.min(length - travelled);
            travelled += step;
            phase += step;
            let at = add(a, scale(sub(b, a), travelled / length));
            if drawing {
                current.push(at);
            }
            if phase >= period {
                phase -= period;
                current = vec![at];
            } else if drawing && phase >= dash {
                if current.len() > 1 {
                    out.push(std::mem::take(&mut current));
                }
                current.clear();
            }
        }
    }
    if current.len() > 1 {
        out.push(current);
    }
    out
}

/// What the overlay draws for one mask, in physical screen pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MaskMarks {
    pub index: usize,
    pub selected: bool,
    pub kind: Option<MaskKind>,
    /// The pin (the linear centre or the radial centre).
    pub pin: Option<Point>,
    /// Solid lines: a linear mask's start and centre lines, a radial
    /// mask's outer edge. Only for the selected mask.
    pub solid: Vec<Vec<Point>>,
    /// Dashed lines: a linear mask's end line, a radial mask's inner
    /// (full-effect) edge.
    pub dashed: Vec<Vec<Point>>,
    /// Short strokes on a linear mask's full-effect side.
    pub hatch: Vec<(Point, Point)>,
    /// A radial mask's four axis handles.
    pub handles: Vec<Point>,
}

/// The part of a mask under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskPart {
    /// Moves the mask.
    Pin,
    /// A linear mask's start (full effect) or end (none) line: widens or
    /// narrows the transition.
    Start,
    End,
    /// A linear mask's centre line away from the pin, or the band just
    /// outside a radial mask: turns it about its pin.
    Rotate,
    /// A radial mask's axis handle: 0 +x, 1 +y, 2 -x, 3 -y.
    Axis(u8),
    /// A radial mask's inner edge: its feather.
    Feather,
}

/// A part of one mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaskHit {
    pub index: usize,
    pub part: MaskPart,
}

impl MaskHit {
    /// The pointer shape over it: "move", "rotate", or a resize
    /// direction ("ew", "ns", "nwse", "nesw") along the drag on screen.
    pub fn cursor(&self, shapes: &[LocalShape], frame: &MaskFrame, screen: Point) -> &'static str {
        let Some(shape) = shapes.get(self.index) else {
            return "move";
        };
        let degrees = match (self.part, shape) {
            (MaskPart::Pin, _) => return "move",
            (MaskPart::Rotate, _) => return "rotate",
            (MaskPart::Start | MaskPart::End, LocalShape::Linear { start, end }) => {
                let (a, b) = (frame.pixels(*start), frame.pixels(*end));
                frame.screen_degrees(a, sub(b, a))
            }
            (MaskPart::Axis(axis), _) => Ellipse::of(frame, shape).and_then(|ellipse| {
                let (u, v) = ellipse.axes();
                frame.screen_degrees(ellipse.centre, if axis % 2 == 0 { u } else { v })
            }),
            (MaskPart::Feather, _) => Ellipse::of(frame, shape).and_then(|ellipse| {
                let centre = frame.to_screen(ellipse.centre)?;
                Some(
                    (screen.1 - centre.1)
                        .atan2(screen.0 - centre.0)
                        .to_degrees(),
                )
            }),
            _ => None,
        };
        let Some(degrees) = degrees else {
            return "move";
        };
        match (degrees.rem_euclid(180.0) / 45.0).round() as u32 % 4 {
            0 => "ew",
            1 => "nwse",
            2 => "ns",
            _ => "nesw",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    /// Drawing a new mask from `from` (as-shot); `index` once it exists.
    Draw {
        kind: MaskKind,
        from: Point,
        index: Option<usize>,
    },
    /// Painting a stroke from `from` (as-shot) on brush mask `index`, a
    /// new one when `None`; `added` once the stroke made it.
    Paint {
        from: Point,
        index: Option<usize>,
        added: bool,
    },
    /// A part of a mask as it was when pressed, held at `from` (as-shot).
    Edit {
        hit: MaskHit,
        shape: LocalShape,
        from: Point,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Drag {
    grab: Grab,
    screen: Point,
    moved: bool,
}

/// What a release did, to record as one undo step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskRelease {
    None,
    Added(MaskKind),
    /// A stroke on an existing brush mask, painting or erasing.
    Painted,
    Erased,
    Moved,
    Resized,
    Rotated,
    Feathered,
}

impl MaskRelease {
    /// The undo step's name.
    pub const fn label(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Added(MaskKind::Linear) => Some("Add Linear Mask"),
            Self::Added(MaskKind::Radial) => Some("Add Radial Mask"),
            Self::Added(MaskKind::Brush) => Some("Add Brush Mask"),
            Self::Painted => Some("Brush Stroke"),
            Self::Erased => Some("Erase Stroke"),
            Self::Moved => Some("Move Mask"),
            Self::Resized => Some("Resize Mask"),
            Self::Rotated => Some("Rotate Mask"),
            Self::Feathered => Some("Mask Feather"),
        }
    }
}

/// The Masks tool's selection, drawing mode and drag.
#[derive(Debug, Default)]
pub struct MaskTool {
    selected: Option<usize>,
    armed: Option<MaskKind>,
    drag: Option<Drag>,
    brush: BrushSettings,
    /// The stroke being painted.
    painter: Option<BrushPainter>,
}

impl MaskTool {
    pub fn new() -> Self {
        Self::default()
    }

    /// The selected mask, if it is still one of `count`.
    pub fn selected(&self, count: usize) -> Option<usize> {
        self.selected.filter(|&index| index < count)
    }

    pub fn select(&mut self, index: Option<usize>) {
        self.selected = index;
    }

    /// The kind the next drag on the photo draws.
    pub const fn armed(&self) -> Option<MaskKind> {
        self.armed
    }

    pub fn arm(&mut self, kind: Option<MaskKind>) {
        self.armed = kind;
    }

    pub const fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Forgets a drag (the tool closes, or the masks were replaced).
    pub fn forget_drag(&mut self) {
        self.drag = None;
        self.painter = None;
    }

    /// The brush's settings for the next stroke.
    pub const fn brush(&self) -> BrushSettings {
        self.brush
    }

    pub fn set_brush(&mut self, brush: BrushSettings) {
        self.brush = brush.with(brush.radius, brush.feather, brush.flow, brush.erase);
    }

    /// Whether a stroke is being painted.
    pub const fn is_painting(&self) -> bool {
        self.painter.is_some()
    }

    /// The brush's outline around screen point `screen` while it is armed:
    /// its edge, and its full-effect edge when feathered, physical pixels.
    pub fn brush_outline(&self, frame: &MaskFrame, screen: Point) -> Vec<Vec<Point>> {
        if self.armed != Some(MaskKind::Brush) {
            return Vec::new();
        }
        let Some(centre) = frame.to_as_shot(screen) else {
            return Vec::new();
        };
        let radius = f64::from(self.brush.radius) * frame.long_side();
        let feather = f64::from(self.brush.feather) / 100.0;
        let mut levels = vec![1.0];
        if feather > 0.0 && feather < 1.0 {
            levels.push(1.0 - feather);
        }
        levels
            .into_iter()
            .flat_map(|level| {
                let points: Vec<Point> = (0..=BRUSH_SAMPLES)
                    .map(|step| {
                        let angle = std::f64::consts::TAU * step as f64 / BRUSH_SAMPLES as f64;
                        let (sin, cos) = angle.sin_cos();
                        add(centre, scale((cos, sin), radius * level))
                    })
                    .collect();
                on_screen(frame, &points, [-1e9, -1e9, 1e9, 1e9])
            })
            .collect()
    }

    /// The overlay: every mask's pin, and the selected mask's lines and
    /// handles.
    pub fn marks(&self, shapes: &[LocalShape], frame: &MaskFrame) -> Vec<MaskMarks> {
        let selected = self.selected(shapes.len());
        let rect = frame.photo_rect();
        shapes
            .iter()
            .enumerate()
            .map(|(index, shape)| {
                let chosen = selected == Some(index);
                let mut marks = MaskMarks {
                    index,
                    selected: chosen,
                    kind: MaskKind::of(shape),
                    ..MaskMarks::default()
                };
                match *shape {
                    LocalShape::Linear { start, end } => {
                        let (a, b) = (frame.pixels(start), frame.pixels(end));
                        let centre = scale(add(a, b), 0.5);
                        marks.pin = frame.to_screen(centre);
                        let Some(direction) = unit(sub(b, a)).filter(|_| chosen) else {
                            return marks;
                        };
                        let along = (-direction.1, direction.0);
                        marks.solid = on_screen(frame, &across(frame, a, along), rect);
                        marks
                            .solid
                            .extend(on_screen(frame, &across(frame, centre, along), rect));
                        marks.dashed = on_screen(frame, &across(frame, b, along), rect);
                        marks.hatch = hatching(frame, &marks.solid[..], a, direction, rect);
                    }
                    LocalShape::Brush(strokes) => {
                        marks.pin =
                            brush_pin(strokes).and_then(|pin| frame.to_screen(frame.pixels(pin)));
                    }
                    // A range has no place: it is chosen in the panel.
                    LocalShape::Luminance { .. } | LocalShape::Colour { .. } => {}
                    LocalShape::Radial { .. } => {
                        let Some(ellipse) = Ellipse::of(frame, shape) else {
                            return marks;
                        };
                        marks.pin = frame.to_screen(ellipse.centre);
                        if chosen {
                            marks.solid = on_screen(frame, &ellipse.outline(1.0), rect);
                            if ellipse.feather > 0.0 {
                                marks.dashed =
                                    on_screen(frame, &ellipse.outline(1.0 - ellipse.feather), rect);
                            }
                            marks.handles = ellipse
                                .handles()
                                .iter()
                                .filter_map(|point| frame.to_screen(*point))
                                .collect();
                        }
                    }
                }
                marks
            })
            .collect()
    }

    /// What is under `screen`: the pins first (nearest wins, the last
    /// placed on a tie), then the selected mask's handles and lines, then
    /// its rotate zone.
    pub fn hit(&self, shapes: &[LocalShape], frame: &MaskFrame, screen: Point) -> Option<MaskHit> {
        let reach = HANDLE_REACH * frame.scale;
        let line_reach = LINE_REACH * frame.scale;
        let marks = self.marks(shapes, frame);
        let mut best: Option<(usize, f64)> = None;
        for mark in marks.iter().rev() {
            let Some(pin) = mark.pin else {
                continue;
            };
            let away = distance(pin, screen);
            if away <= reach && best.is_none_or(|(_, nearest)| away < nearest) {
                best = Some((mark.index, away));
            }
        }
        if let Some((index, _)) = best {
            return Some(MaskHit {
                index,
                part: MaskPart::Pin,
            });
        }
        let index = self.selected(shapes.len())?;
        let mark = &marks[index];
        let hit = |part| Some(MaskHit { index, part });
        match shapes[index] {
            LocalShape::Linear { start, end } => {
                // The start and centre lines, each measured on its own.
                let (a, b) = (frame.pixels(start), frame.pixels(end));
                let direction = unit(sub(b, a))?;
                let along = (-direction.1, direction.0);
                let rect = frame.photo_rect();
                let start_line = on_screen(frame, &across(frame, a, along), rect);
                let centre_line =
                    on_screen(frame, &across(frame, scale(add(a, b), 0.5), along), rect);
                let candidates = [
                    (MaskPart::Start, polyline_distance(&start_line, screen)),
                    (MaskPart::End, polyline_distance(&mark.dashed, screen)),
                    (MaskPart::Rotate, polyline_distance(&centre_line, screen)),
                ];
                let (part, away) = candidates.into_iter().min_by(|a, b| a.1.total_cmp(&b.1))?;
                (away <= line_reach).then_some(())?;
                hit(part)
            }
            LocalShape::Radial { .. } => {
                for (axis, handle) in mark.handles.iter().enumerate() {
                    if (handle.0 - screen.0).abs() <= reach && (handle.1 - screen.1).abs() <= reach
                    {
                        return hit(MaskPart::Axis(axis as u8));
                    }
                }
                let outer = polyline_distance(&mark.solid, screen);
                let inner = polyline_distance(&mark.dashed, screen);
                if inner <= line_reach && inner < outer {
                    return hit(MaskPart::Feather);
                }
                let ellipse = Ellipse::of(frame, &shapes[index])?;
                let inside = frame
                    .to_as_shot(screen)
                    .is_some_and(|point| ellipse.level(point) <= 1.0);
                if !inside && outer <= ROTATE_BAND * frame.scale {
                    return hit(MaskPart::Rotate);
                }
                None
            }
            LocalShape::Brush(_) | LocalShape::Luminance { .. } | LocalShape::Colour { .. } => None,
        }
    }

    /// A press at `screen`: grabs a part of a mask, or starts drawing
    /// the armed kind, or deselects. Returns whether the tool takes the
    /// gesture: a press on empty photo with nothing armed and nothing
    /// selected is left to the view (a click zooms, a drag pans).
    pub fn pointer_down(
        &mut self,
        shapes: &[LocalShape],
        frame: &MaskFrame,
        screen: Point,
    ) -> bool {
        self.drag = None;
        self.painter = None;
        let Some(at) = frame.to_as_shot(screen) else {
            return self.armed.is_some();
        };
        if self.armed == Some(MaskKind::Brush) {
            // Painting goes on the selected brush mask, else a new one.
            let index = self
                .selected(shapes.len())
                .filter(|&index| matches!(shapes[index], LocalShape::Brush(_)));
            if index.is_none() && shapes.len() >= MAX_MASKS {
                self.armed = None;
                return true;
            }
            self.drag = Some(Drag {
                grab: Grab::Paint {
                    from: at,
                    index,
                    added: false,
                },
                screen,
                moved: false,
            });
            return true;
        }
        if let Some(kind) = self.armed {
            if shapes.len() >= MAX_MASKS {
                self.armed = None;
                return true;
            }
            self.drag = Some(Drag {
                grab: Grab::Draw {
                    kind,
                    from: at,
                    index: None,
                },
                screen,
                moved: false,
            });
            return true;
        }
        if let Some(hit) = self.hit(shapes, frame, screen) {
            self.selected = Some(hit.index);
            self.drag = Some(Drag {
                grab: Grab::Edit {
                    hit,
                    shape: shapes[hit.index],
                    from: at,
                },
                screen,
                moved: false,
            });
            return true;
        }
        self.selected(shapes.len())
            .map(|_| self.selected = None)
            .is_some()
    }

    /// Continues a drag; returns whether `shapes` changed. `shift`
    /// constrains it: 45° directions for a new linear mask, a circle for a
    /// new radial one, the proportions for an axis and 15° turns.
    pub fn pointer_move(
        &mut self,
        shapes: &mut Vec<LocalShape>,
        frame: &MaskFrame,
        screen: Point,
        shift: bool,
    ) -> bool {
        if self
            .drag
            .is_some_and(|drag| matches!(drag.grab, Grab::Paint { .. }))
        {
            let Some(at) = frame.to_as_shot(screen) else {
                return false;
            };
            if let Some(drag) = self.drag.as_mut() {
                drag.moved = true;
            }
            return self.paint(shapes, frame, at);
        }
        let Some(drag) = self.drag.as_mut() else {
            return false;
        };
        if !drag.moved {
            if distance(screen, drag.screen) <= DRAG_THRESHOLD * frame.scale {
                return false;
            }
            drag.moved = true;
        }
        let Some(at) = frame.to_as_shot(screen) else {
            return false;
        };
        match &mut drag.grab {
            Grab::Draw { kind, from, index } => {
                let Some(shape) = drawn(*kind, frame, *from, at, shift) else {
                    return false;
                };
                match *index {
                    Some(index) if index < shapes.len() => shapes[index] = shape,
                    _ => {
                        if shapes.len() >= MAX_MASKS {
                            return false;
                        }
                        shapes.push(shape);
                        *index = Some(shapes.len() - 1);
                        self.selected = *index;
                    }
                }
                true
            }
            Grab::Paint { .. } => false,
            Grab::Edit { hit, shape, from } => {
                let Some(target) = shapes.get_mut(hit.index) else {
                    return false;
                };
                let Some(edited) = edited(*shape, hit.part, frame, *from, at, shift) else {
                    return false;
                };
                let changed = *target != edited;
                *target = edited;
                changed
            }
        }
    }

    /// Ends a drag: what to record. A click with a radial mask armed
    /// places one at the default size (a quarter of the short side
    /// across); a click with a linear one armed draws nothing.
    pub fn pointer_up(&mut self, shapes: &mut Vec<LocalShape>, frame: &MaskFrame) -> MaskRelease {
        let Some(drag) = self.drag else {
            return MaskRelease::None;
        };
        if let Grab::Paint { from, .. } = drag.grab {
            // A click paints one dab.
            if self.painter.is_none() {
                self.paint(shapes, frame, from);
            }
            let Some(Grab::Paint { index, added, .. }) = self.drag.take().map(|drag| drag.grab)
            else {
                return MaskRelease::None;
            };
            let (Some(painter), Some(index)) = (self.painter.take(), index) else {
                return MaskRelease::None;
            };
            let erase = painter.stroke().erase;
            let Some(target) = shapes.get_mut(index) else {
                return MaskRelease::None;
            };
            let before = match *target {
                LocalShape::Brush(strokes) => strokes.committed(),
                _ => return MaskRelease::None,
            };
            let strokes = painter.finish();
            *target = LocalShape::Brush(strokes);
            self.selected = Some(index);
            return match (added, strokes == before) {
                (true, _) => MaskRelease::Added(MaskKind::Brush),
                (false, true) => MaskRelease::None,
                (false, false) if erase => MaskRelease::Erased,
                (false, false) => MaskRelease::Painted,
            };
        }
        self.drag = None;
        match drag.grab {
            Grab::Draw {
                kind,
                index: Some(index),
                ..
            } if index < shapes.len() => {
                self.armed = None;
                self.selected = Some(index);
                MaskRelease::Added(kind)
            }
            Grab::Draw {
                kind: MaskKind::Radial,
                from,
                index: None,
            } if shapes.len() < MAX_MASKS => {
                let radius = frame.short_side() / 8.0;
                let angle = frame
                    .screen_direction(from, 0.0)
                    .map_or(0.0, |axis| axis.1.atan2(axis.0));
                let ellipse = Ellipse {
                    centre: from,
                    radius: (radius, radius),
                    angle,
                    feather: f64::from(NEW_FEATHER),
                    exponent: 2.0,
                };
                shapes.push(ellipse.shape(frame, NEW_ROUNDNESS));
                self.armed = None;
                self.selected = Some(shapes.len() - 1);
                MaskRelease::Added(MaskKind::Radial)
            }
            Grab::Draw { .. } | Grab::Paint { .. } => MaskRelease::None,
            Grab::Edit { .. } if !drag.moved => MaskRelease::None,
            Grab::Edit {
                shape: LocalShape::Brush(_),
                ..
            } => MaskRelease::None,
            Grab::Edit { hit, .. } => match hit.part {
                MaskPart::Pin => MaskRelease::Moved,
                MaskPart::Rotate => MaskRelease::Rotated,
                MaskPart::Feather => MaskRelease::Feathered,
                MaskPart::Start | MaskPart::End | MaskPart::Axis(_) => MaskRelease::Resized,
            },
        }
    }
}

impl MaskTool {
    /// Paints to `at` (as-shot pixels): the first time, starts the stroke
    /// (adding a brush mask when the drag has none) at the press. Returns
    /// whether `shapes` changed.
    fn paint(&mut self, shapes: &mut Vec<LocalShape>, frame: &MaskFrame, at: Point) -> bool {
        let Some(Drag {
            grab: Grab::Paint { from, index, added },
            ..
        }) = self.drag.as_mut()
        else {
            return false;
        };
        let mut changed = false;
        if self.painter.is_none() {
            let target = match *index {
                Some(target) if target < shapes.len() => target,
                _ => {
                    if shapes.len() >= MAX_MASKS {
                        return false;
                    }
                    shapes.push(LocalShape::Brush(BrushStrokes::EMPTY));
                    *index = Some(shapes.len() - 1);
                    *added = true;
                    changed = true;
                    shapes.len() - 1
                }
            };
            let LocalShape::Brush(strokes) = shapes[target] else {
                return changed;
            };
            self.selected = Some(target);
            let mut painter = BrushPainter::new(strokes, frame.size(), self.brush.dab());
            let start = frame.fraction(*from);
            if let Some(live) = painter.paint(start) {
                shapes[target] = LocalShape::Brush(live);
                changed = true;
            }
            self.painter = Some(painter);
        }
        let (Some(painter), Some(target)) = (self.painter.as_mut(), *index) else {
            return changed;
        };
        if let Some(live) = painter.paint(frame.fraction(at))
            && let Some(shape) = shapes.get_mut(target)
        {
            *shape = LocalShape::Brush(live);
            changed = true;
        }
        changed
    }
}

/// Where a brush mask's pin sits: its first stroke's first point.
fn brush_pin(strokes: BrushStrokes) -> Option<(f32, f32)> {
    strokes
        .strokes()
        .first()
        .and_then(|stroke| stroke.points.first())
        .map(|&point| BrushStroke::fraction(point))
}

/// The hatching along a linear mask's start line, on its full-effect
/// side (away from the end): short strokes at 45° on screen.
fn hatching(
    frame: &MaskFrame,
    start_lines: &[Vec<Point>],
    start: Point,
    direction: Point,
    rect: [f64; 4],
) -> Vec<(Point, Point)> {
    let (Some(a), Some(b)) = (
        frame.to_screen(start),
        frame.to_screen(sub(start, scale(direction, frame.long_side() * 1e-3))),
    ) else {
        return Vec::new();
    };
    // Away from the end, on screen.
    let Some(out) = unit(sub(b, a)) else {
        return Vec::new();
    };
    let spacing = HATCH_SPACING * frame.scale;
    let length = HATCH_LENGTH * frame.scale;
    let slant = (out.0 - out.1, out.1 + out.0);
    let slant = scale(slant, std::f64::consts::FRAC_1_SQRT_2 * length);
    let mut strokes = Vec::new();
    // Only the start line itself, the first of `start_lines`' pieces up
    // to the centre line's: the lines are the start line's samples.
    for line in start_lines.iter().take(1) {
        let mut carried = 0.0;
        for pair in line.windows(2) {
            let (p, q) = (pair[0], pair[1]);
            let segment = distance(p, q);
            let mut t = spacing - carried;
            while t <= segment {
                let at = add(p, scale(sub(q, p), t / segment));
                let tip = add(at, slant);
                if let Some(stroke) = clip(at, tip, rect) {
                    strokes.push(stroke);
                }
                t += spacing;
            }
            carried = (carried + segment) % spacing;
        }
    }
    strokes
}

/// A new mask drawn from `from` to `to` (as-shot pixels).
fn drawn(
    kind: MaskKind,
    frame: &MaskFrame,
    from: Point,
    to: Point,
    shift: bool,
) -> Option<LocalShape> {
    match kind {
        MaskKind::Linear => {
            let mut delta = sub(to, from);
            if shift {
                delta = frame.snapped(from, delta, DRAW_SNAP_DEGREES);
            }
            if delta.0.hypot(delta.1) < MIN_WIDTH {
                return None;
            }
            Some(LocalShape::Linear {
                start: frame.fraction(from),
                end: frame.fraction(add(from, delta)),
            })
        }
        MaskKind::Radial => {
            // Axis-aligned on screen: the drag's box.
            let u = frame.screen_direction(from, 0.0)?;
            let v = frame.screen_direction(from, 90.0)?;
            let delta = sub(to, from);
            let (mut rx, mut ry) = (dot(delta, u).abs(), dot(delta, v).abs());
            if shift {
                let side = rx.max(ry);
                (rx, ry) = (side, side);
            }
            let least = MIN_RADIUS * frame.long_side();
            let ellipse = Ellipse {
                centre: from,
                radius: (rx.max(least), ry.max(least)),
                angle: u.1.atan2(u.0),
                feather: f64::from(NEW_FEATHER),
                exponent: 2.0,
            };
            // The y axis is u turned a quarter clockwise; a flipped view
            // shows it the other way, which a box does not mind.
            Some(ellipse.shape(frame, NEW_ROUNDNESS))
        }
        // Painted, not drawn.
        MaskKind::Brush => None,
    }
}

/// `shape` with `part` dragged from `from` to `to` (as-shot pixels).
fn edited(
    shape: LocalShape,
    part: MaskPart,
    frame: &MaskFrame,
    from: Point,
    to: Point,
    shift: bool,
) -> Option<LocalShape> {
    let delta = sub(to, from);
    match shape {
        LocalShape::Linear { start, end } => {
            let (a, b) = (frame.pixels(start), frame.pixels(end));
            let (a, b) = match part {
                MaskPart::Pin => (add(a, delta), add(b, delta)),
                MaskPart::Start | MaskPart::End => {
                    let direction = unit(sub(b, a))?;
                    let width = dot(sub(b, a), direction);
                    let moved = dot(delta, direction);
                    if part == MaskPart::Start {
                        let width = (width - moved).max(MIN_WIDTH);
                        (sub(b, scale(direction, width)), b)
                    } else {
                        let width = (width + moved).max(MIN_WIDTH);
                        (a, add(a, scale(direction, width)))
                    }
                }
                MaskPart::Rotate => {
                    let centre = scale(add(a, b), 0.5);
                    let turn = turn(centre, from, to)?;
                    let half = rotate(scale(sub(b, a), 0.5), turn);
                    let half = if shift {
                        frame.snapped(centre, half, ROTATE_SNAP_DEGREES)
                    } else {
                        half
                    };
                    (sub(centre, half), add(centre, half))
                }
                MaskPart::Axis(_) | MaskPart::Feather => return None,
            };
            Some(LocalShape::Linear {
                start: frame.fraction(a),
                end: frame.fraction(b),
            })
        }
        LocalShape::Radial { roundness, .. } => {
            let mut ellipse = Ellipse::of(frame, &shape)?;
            match part {
                MaskPart::Pin => ellipse.centre = add(ellipse.centre, delta),
                MaskPart::Axis(axis) => {
                    let (x, y) = ellipse.local(to);
                    let least = MIN_RADIUS * frame.long_side();
                    let before = ellipse.radius;
                    if axis % 2 == 0 {
                        ellipse.radius.0 = x.abs().max(least);
                        if shift {
                            ellipse.radius.1 = (before.1 * ellipse.radius.0 / before.0).max(least);
                        }
                    } else {
                        ellipse.radius.1 = y.abs().max(least);
                        if shift {
                            ellipse.radius.0 = (before.0 * ellipse.radius.1 / before.1).max(least);
                        }
                    }
                }
                MaskPart::Feather => {
                    ellipse.feather = (1.0 - ellipse.level(to)).clamp(0.0, 1.0);
                }
                MaskPart::Rotate => {
                    ellipse.angle += turn(ellipse.centre, from, to)?;
                    if shift {
                        let (u, _) = ellipse.axes();
                        let snapped = frame.snapped(ellipse.centre, u, ROTATE_SNAP_DEGREES);
                        ellipse.angle = snapped.1.atan2(snapped.0);
                    }
                }
                MaskPart::Start | MaskPart::End => return None,
            }
            Some(ellipse.shape(frame, roundness))
        }
        // A brush mask's pin selects it; its strokes stay where painted.
        LocalShape::Brush(_) | LocalShape::Luminance { .. } | LocalShape::Colour { .. } => None,
    }
}

/// The turn (radians) about `centre` from `from` to `to`.
fn turn(centre: Point, from: Point, to: Point) -> Option<f64> {
    let (a, b) = (sub(from, centre), sub(to, centre));
    if a.0.hypot(a.1) <= f64::EPSILON || b.0.hypot(b.1) <= f64::EPSILON {
        return None;
    }
    Some(b.1.atan2(b.0) - a.1.atan2(a.0))
}

fn rotate(vector: Point, radians: f64) -> Point {
    let (sin, cos) = radians.sin_cos();
    (
        cos * vector.0 - sin * vector.1,
        sin * vector.0 + cos * vector.1,
    )
}

#[cfg(test)]
mod tests {
    use image_domain::Geometry;

    use super::*;
    use crate::Orientation;

    const STORED: (u32, u32) = (600, 400);
    const VIEWPORT: (u32, u32) = (800, 600);

    fn frame_with(geometry: Geometry, exif: Orientation, scale_factor: f64) -> MaskFrame {
        let framing = Framing::new(STORED, exif, geometry, None);
        let mut view = ViewState::new(framing.output_size(), VIEWPORT);
        view.fit();
        MaskFrame::new(framing, view, scale_factor)
    }

    fn frame() -> MaskFrame {
        frame_with(Geometry::default(), Orientation::NORMAL, 1.0)
    }

    fn close(a: Point, b: Point) -> bool {
        distance(a, b) < 1e-6 * (1.0 + a.0.abs().max(a.1.abs()))
    }

    fn radial() -> LocalShape {
        LocalShape::Radial {
            centre: (0.5, 0.5),
            radius: (0.2, 0.1),
            angle: 0.0,
            feather: 0.5,
            roundness: 1.0,
        }
    }

    fn linear() -> LocalShape {
        LocalShape::Linear {
            start: (0.5, 0.2),
            end: (0.5, 0.6),
        }
    }

    #[test]
    fn the_frame_maps_both_ways_under_every_orientation_and_geometry() {
        let turned = Geometry {
            quarter_turns: 1,
            flip_horizontal: true,
            straighten_degrees: 7.0,
            ..Geometry::default()
        };
        for exif in [
            Orientation::NORMAL,
            Orientation::from_exif(6),
            Orientation::from_exif(3),
        ] {
            for geometry in [Geometry::default(), turned] {
                let frame = frame_with(geometry, exif, 2.0);
                let size = frame.size();
                for point in [(0.3, 0.4), (0.5, 0.5), (0.9, 0.1)] {
                    let point = (point.0 * size.0, point.1 * size.1);
                    let screen = frame.to_screen(point).expect("on screen");
                    let back = frame.to_as_shot(screen).expect("as shot");
                    assert!(
                        close(point, back),
                        "{exif:?} {geometry:?}: {point:?} {back:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_as_shot_frame_is_the_exif_oriented_stored_frame() {
        let frame = frame_with(
            Geometry {
                quarter_turns: 1,
                ..Geometry::default()
            },
            Orientation::from_exif(6),
            1.0,
        );
        // EXIF 6 shows 600 x 400 as 400 x 600; the user's turn is not in it.
        assert_eq!(frame.size(), (400.0, 600.0));
    }

    #[test]
    fn only_the_selected_mask_shows_its_lines_and_handles() {
        let frame = frame();
        let shapes = [linear(), radial()];
        let mut tool = MaskTool::new();
        let marks = tool.marks(&shapes, &frame);
        assert!(marks.iter().all(|mark| mark.pin.is_some()));
        assert!(
            marks
                .iter()
                .all(|mark| mark.solid.is_empty() && mark.handles.is_empty())
        );
        tool.select(Some(1));
        let marks = tool.marks(&shapes, &frame);
        assert!(marks[0].solid.is_empty());
        assert_eq!(marks[1].handles.len(), 4);
        assert!(!marks[1].solid.is_empty() && !marks[1].dashed.is_empty());
        tool.select(Some(0));
        let marks = tool.marks(&shapes, &frame);
        assert_eq!(marks[0].solid.len(), 2, "start and centre lines");
        assert_eq!(marks[0].dashed.len(), 1);
        assert!(!marks[0].hatch.is_empty());
    }

    #[test]
    fn pins_win_and_the_nearest_pin_is_taken() {
        let frame = frame();
        let shapes = [radial(), radial()];
        let tool = MaskTool::new();
        let pin = frame.to_screen(frame.pixels((0.5, 0.5))).unwrap();
        // Two pins on one spot: the last placed wins.
        assert_eq!(
            tool.hit(&shapes, &frame, pin),
            Some(MaskHit {
                index: 1,
                part: MaskPart::Pin
            })
        );
        // Away from the pins with nothing selected: nothing.
        assert_eq!(tool.hit(&shapes, &frame, (pin.0 + 60.0, pin.1)), None);
    }

    #[test]
    fn a_radial_mask_s_handles_feather_and_rotate_band_are_found() {
        let frame = frame();
        let shapes = [radial()];
        let mut tool = MaskTool::new();
        tool.select(Some(0));
        let marks = tool.marks(&shapes, &frame);
        let hit = |screen| tool.hit(&shapes, &frame, screen).map(|hit| hit.part);
        assert_eq!(hit(marks[0].handles[0]), Some(MaskPart::Axis(0)));
        assert_eq!(hit(marks[0].handles[3]), Some(MaskPart::Axis(3)));
        let ellipse = Ellipse::of(&frame, &shapes[0]).unwrap();
        let inner = frame
            .to_screen(ellipse.world((ellipse.radius.0 * 0.5, 0.0)))
            .unwrap();
        assert_eq!(hit(inner), Some(MaskPart::Feather));
        let outside = frame
            .to_screen(ellipse.world((ellipse.radius.0 * 0.7, ellipse.radius.1 * 0.9)))
            .unwrap();
        let level = ellipse.level(frame.to_as_shot(outside).unwrap());
        assert!(level > 1.0);
        assert_eq!(hit(outside), Some(MaskPart::Rotate));
        assert_eq!(hit(frame.to_screen((5.0, 5.0)).unwrap()), None);
    }

    #[test]
    fn a_linear_mask_s_lines_are_found() {
        let frame = frame();
        let shapes = [linear()];
        let mut tool = MaskTool::new();
        tool.select(Some(0));
        let at = |x: f64, y: f64| frame.to_screen(frame.pixels((x as f32, y as f32))).unwrap();
        let hit = |screen| tool.hit(&shapes, &frame, screen).map(|hit| hit.part);
        assert_eq!(hit(at(0.2, 0.2)), Some(MaskPart::Start));
        assert_eq!(hit(at(0.2, 0.6)), Some(MaskPart::End));
        assert_eq!(hit(at(0.2, 0.4)), Some(MaskPart::Rotate));
        assert_eq!(hit(at(0.5, 0.4)), Some(MaskPart::Pin));
        assert_eq!(hit(at(0.2, 0.3)), None);
    }

    #[test]
    fn drawing_a_linear_mask_follows_the_drag_and_shift_snaps_it() {
        let frame = frame();
        let mut shapes = Vec::new();
        let mut tool = MaskTool::new();
        tool.arm(Some(MaskKind::Linear));
        let from = frame.to_screen((300.0, 100.0)).unwrap();
        let to = frame.to_screen((340.0, 300.0)).unwrap();
        assert!(tool.pointer_down(&shapes, &frame, from));
        assert!(tool.pointer_move(&mut shapes, &frame, to, false));
        assert_eq!(
            tool.pointer_up(&mut shapes, &frame),
            MaskRelease::Added(MaskKind::Linear)
        );
        let LocalShape::Linear { start, end } = shapes[0] else {
            panic!("linear");
        };
        assert!(close(frame.pixels(start), (300.0, 100.0)));
        assert!(close(frame.pixels(end), (340.0, 300.0)));
        assert_eq!(tool.selected(1), Some(0));
        assert_eq!(tool.armed(), None, "one mask per arming");
        // Shift: straight down.
        tool.arm(Some(MaskKind::Linear));
        tool.pointer_down(&shapes, &frame, from);
        tool.pointer_move(&mut shapes, &frame, to, true);
        tool.pointer_up(&mut shapes, &frame);
        let LocalShape::Linear { start, end } = shapes[1] else {
            panic!("linear");
        };
        let (a, b) = (frame.pixels(start), frame.pixels(end));
        assert!((a.0 - b.0).abs() < 1e-3, "{a:?} {b:?}");
    }

    #[test]
    fn a_linear_click_draws_nothing_and_a_radial_click_places_the_default() {
        let frame = frame();
        let mut shapes = Vec::new();
        let mut tool = MaskTool::new();
        let at = frame.to_screen((200.0, 150.0)).unwrap();
        tool.arm(Some(MaskKind::Linear));
        assert!(tool.pointer_down(&shapes, &frame, at));
        assert_eq!(tool.pointer_up(&mut shapes, &frame), MaskRelease::None);
        assert!(shapes.is_empty());
        assert_eq!(tool.armed(), Some(MaskKind::Linear));
        tool.arm(Some(MaskKind::Radial));
        tool.pointer_down(&shapes, &frame, at);
        assert_eq!(
            tool.pointer_up(&mut shapes, &frame),
            MaskRelease::Added(MaskKind::Radial)
        );
        let ellipse = Ellipse::of(&frame, &shapes[0]).unwrap();
        assert!(close(ellipse.centre, (200.0, 150.0)));
        // A quarter of the short side (400) across.
        assert!((ellipse.radius.0 - 50.0).abs() < 1e-3 && (ellipse.radius.1 - 50.0).abs() < 1e-3);
    }

    #[test]
    fn drawing_a_radial_mask_takes_the_drag_s_box_and_shift_makes_a_circle() {
        let frame = frame();
        let mut shapes = Vec::new();
        let mut tool = MaskTool::new();
        let centre = frame.to_screen((300.0, 200.0)).unwrap();
        let corner = frame.to_screen((380.0, 240.0)).unwrap();
        for shift in [false, true] {
            tool.arm(Some(MaskKind::Radial));
            tool.pointer_down(&shapes, &frame, centre);
            tool.pointer_move(&mut shapes, &frame, corner, shift);
            tool.pointer_up(&mut shapes, &frame);
        }
        let box_ = Ellipse::of(&frame, &shapes[0]).unwrap();
        assert!((box_.radius.0 - 80.0).abs() < 1e-2 && (box_.radius.1 - 40.0).abs() < 1e-2);
        let circle = Ellipse::of(&frame, &shapes[1]).unwrap();
        assert!((circle.radius.0 - 80.0).abs() < 1e-2 && (circle.radius.1 - 80.0).abs() < 1e-2);
    }

    #[test]
    fn a_radial_mask_on_a_turned_photo_is_drawn_square_to_the_screen() {
        let frame = frame_with(
            Geometry {
                quarter_turns: 1,
                ..Geometry::default()
            },
            Orientation::NORMAL,
            1.0,
        );
        let mut shapes = Vec::new();
        let mut tool = MaskTool::new();
        let centre = frame.to_screen((300.0, 200.0)).unwrap();
        tool.arm(Some(MaskKind::Radial));
        tool.pointer_down(&shapes, &frame, centre);
        tool.pointer_move(
            &mut shapes,
            &frame,
            (centre.0 + 100.0, centre.1 + 20.0),
            false,
        );
        tool.pointer_up(&mut shapes, &frame);
        let ellipse = Ellipse::of(&frame, &shapes[0]).unwrap();
        // The handle along the ellipse's own x axis is level with the pin
        // on screen.
        let pin = frame.to_screen(ellipse.centre).unwrap();
        let handle = frame.to_screen(ellipse.handles()[0]).unwrap();
        assert!((pin.1 - handle.1).abs() < 1e-3, "{pin:?} {handle:?}");
        assert!(
            (handle.0 - pin.0 - 100.0).abs() < 1e-3,
            "{pin:?} {handle:?}"
        );
    }

    #[test]
    fn edits_move_resize_feather_and_rotate() {
        let frame = frame();
        let mut tool = MaskTool::new();
        let mut shapes = vec![radial(), linear()];
        tool.select(Some(0));
        let drag = |tool: &mut MaskTool,
                    shapes: &mut Vec<LocalShape>,
                    from: Point,
                    to: Point,
                    shift: bool| {
            assert!(tool.pointer_down(shapes, &frame, from));
            tool.pointer_move(shapes, &frame, to, shift);
            tool.pointer_up(shapes, &frame)
        };
        let pin = frame.to_screen((300.0, 200.0)).unwrap();
        assert_eq!(
            drag(&mut tool, &mut shapes, pin, (pin.0 + 30.0, pin.1), false),
            MaskRelease::Moved
        );
        let ellipse = Ellipse::of(&frame, &shapes[0]).unwrap();
        let moved = frame.to_screen(ellipse.centre).unwrap();
        assert!((moved.0 - pin.0 - 30.0).abs() < 1e-3);
        // Axis 0 out by 20 screen px, with Shift keeping the proportions.
        let handle = frame.to_screen(ellipse.handles()[0]).unwrap();
        let before = ellipse.radius;
        assert_eq!(
            drag(
                &mut tool,
                &mut shapes,
                handle,
                (handle.0 + 20.0, handle.1),
                true
            ),
            MaskRelease::Resized
        );
        let resized = Ellipse::of(&frame, &shapes[0]).unwrap();
        assert!(resized.radius.0 > before.0);
        assert!((resized.radius.0 / resized.radius.1 - before.0 / before.1).abs() < 1e-3);
        // The feather: the inner edge dragged to the middle of the radius.
        let inner = frame
            .to_screen(resized.world((resized.radius.0 * (1.0 - resized.feather), 0.0)))
            .unwrap();
        let middle = frame
            .to_screen(resized.world((resized.radius.0 * 0.8, 0.0)))
            .unwrap();
        assert_eq!(
            drag(&mut tool, &mut shapes, inner, middle, false),
            MaskRelease::Feathered
        );
        let feathered = Ellipse::of(&frame, &shapes[0]).unwrap();
        assert!(
            (feathered.feather - 0.2).abs() < 1e-3,
            "{}",
            feathered.feather
        );
        // A turn, snapped to 15°.
        let band = frame
            .to_screen(feathered.world((feathered.radius.0 * 0.75, feathered.radius.1 * 0.75)))
            .unwrap();
        let centre = frame.to_screen(feathered.centre).unwrap();
        let turned = add(centre, rotate(sub(band, centre), 40f64.to_radians()));
        assert_eq!(
            drag(&mut tool, &mut shapes, band, turned, true),
            MaskRelease::Rotated
        );
        let LocalShape::Radial { angle, .. } = shapes[0] else {
            panic!("radial");
        };
        assert!(
            (angle / 15.0 - (angle / 15.0).round()).abs() < 1e-3 && angle != 0.0,
            "{angle}"
        );
    }

    #[test]
    fn a_linear_mask_s_lines_widen_and_turn_about_the_pin() {
        let frame = frame();
        let mut tool = MaskTool::new();
        let mut shapes = vec![linear()];
        tool.select(Some(0));
        let at = |x: f32, y: f32| frame.to_screen(frame.pixels((x, y))).unwrap();
        // The end line down: the start stays.
        tool.pointer_down(&shapes, &frame, at(0.2, 0.6));
        tool.pointer_move(&mut shapes, &frame, at(0.3, 0.8), false);
        assert_eq!(tool.pointer_up(&mut shapes, &frame), MaskRelease::Resized);
        let LocalShape::Linear { start, end } = shapes[0] else {
            panic!("linear");
        };
        assert!(close(frame.pixels(start), frame.pixels((0.5, 0.2))));
        assert!(close(frame.pixels(end), frame.pixels((0.5, 0.8))));
        // Turned about its pin a quarter.
        let pin = frame.pixels((0.5, 0.5));
        tool.pointer_down(&shapes, &frame, at(0.2, 0.5));
        tool.pointer_move(
            &mut shapes,
            &frame,
            frame.to_screen((pin.0, pin.1 - 90.0)).unwrap(),
            true,
        );
        assert_eq!(tool.pointer_up(&mut shapes, &frame), MaskRelease::Rotated);
        let LocalShape::Linear { start, end } = shapes[0] else {
            panic!("linear");
        };
        let (a, b) = (frame.pixels(start), frame.pixels(end));
        assert!(close(scale(add(a, b), 0.5), pin));
        assert!((a.1 - b.1).abs() < 1e-3, "{a:?} {b:?}");
    }

    #[test]
    fn a_press_on_empty_photo_deselects_or_is_the_view_s() {
        let frame = frame();
        let shapes = [radial()];
        let mut tool = MaskTool::new();
        let empty = frame.to_screen((20.0, 20.0)).unwrap();
        assert!(
            !tool.pointer_down(&shapes, &frame, empty),
            "the view zooms or pans"
        );
        tool.select(Some(0));
        assert!(tool.pointer_down(&shapes, &frame, empty), "deselects");
        assert_eq!(tool.selected(1), None);
    }

    #[test]
    fn no_more_than_max_masks_are_drawn() {
        let frame = frame();
        let mut shapes = vec![radial(); MAX_MASKS];
        let mut tool = MaskTool::new();
        tool.arm(Some(MaskKind::Radial));
        let at = frame.to_screen((50.0, 50.0)).unwrap();
        assert!(tool.pointer_down(&shapes, &frame, at));
        assert_eq!(tool.pointer_up(&mut shapes, &frame), MaskRelease::None);
        assert_eq!(shapes.len(), MAX_MASKS);
    }

    fn strokes_of(shape: &LocalShape) -> BrushStrokes {
        let LocalShape::Brush(strokes) = *shape else {
            panic!("brush");
        };
        strokes
    }

    #[test]
    fn painting_adds_a_brush_mask_and_paints_on_it_while_armed() {
        let frame = frame();
        let mut shapes = vec![radial()];
        let mut tool = MaskTool::new();
        tool.select(Some(0));
        tool.arm(Some(MaskKind::Brush));
        let from = frame.to_screen((100.0, 100.0)).unwrap();
        let to = frame.to_screen((300.0, 120.0)).unwrap();
        // The radial is selected, so the stroke makes a brush mask.
        assert!(tool.pointer_down(&shapes, &frame, from));
        assert!(tool.pointer_move(&mut shapes, &frame, to, false));
        assert_eq!(shapes.len(), 2);
        assert!(tool.is_painting());
        let live = strokes_of(&shapes[1]);
        assert!(live.live().is_some(), "a live stroke while painting");
        assert_eq!(
            tool.pointer_up(&mut shapes, &frame),
            MaskRelease::Added(MaskKind::Brush)
        );
        assert!(!tool.is_painting());
        let first = strokes_of(&shapes[1]);
        assert!(first.live().is_none());
        assert_eq!(first.len(), 1);
        let stroke = first.strokes()[0];
        let start = frame.pixels(BrushStroke::fraction(stroke.points[0]));
        assert!(distance(start, (100.0, 100.0)) < 0.1, "{start:?}");
        assert_eq!(tool.selected(2), Some(1));
        assert_eq!(tool.armed(), Some(MaskKind::Brush), "the brush stays armed");
        assert_eq!(
            MaskRelease::Added(MaskKind::Brush).label(),
            Some("Add Brush Mask")
        );
        // The next stroke goes on the selected brush mask; a click is one dab.
        assert!(tool.pointer_down(&shapes, &frame, to));
        assert_eq!(tool.pointer_up(&mut shapes, &frame), MaskRelease::Painted);
        assert_eq!(shapes.len(), 2);
        assert_eq!(strokes_of(&shapes[1]).len(), 2);
        assert_eq!(strokes_of(&shapes[1]).strokes()[1].points.len(), 1);
        // Erasing.
        tool.set_brush(tool.brush().with(0.05, 0.0, 50.0, true));
        tool.pointer_down(&shapes, &frame, from);
        tool.pointer_move(&mut shapes, &frame, to, false);
        assert_eq!(tool.pointer_up(&mut shapes, &frame), MaskRelease::Erased);
        let strokes = strokes_of(&shapes[1]);
        let erase = strokes.strokes()[2];
        assert!(erase.erase && erase.radius == 0.05 && erase.flow == 50.0);
        assert_eq!(MaskRelease::Painted.label(), Some("Brush Stroke"));
        assert_eq!(MaskRelease::Erased.label(), Some("Erase Stroke"));
    }

    #[test]
    fn a_brush_mask_is_selected_by_its_pin_and_does_not_move() {
        let frame = frame();
        let mut shapes = Vec::new();
        let mut tool = MaskTool::new();
        tool.arm(Some(MaskKind::Brush));
        let at = frame.to_screen((200.0, 200.0)).unwrap();
        tool.pointer_down(&shapes, &frame, at);
        tool.pointer_up(&mut shapes, &frame);
        tool.arm(None);
        tool.select(None);
        let marks = tool.marks(&shapes, &frame);
        assert!(distance(marks[0].pin.unwrap(), at) < 0.1);
        assert!(tool.pointer_down(&shapes, &frame, at));
        assert_eq!(tool.selected(1), Some(0));
        let before = shapes[0];
        let away = frame.to_screen((260.0, 240.0)).unwrap();
        tool.pointer_move(&mut shapes, &frame, away, false);
        assert_eq!(tool.pointer_up(&mut shapes, &frame), MaskRelease::None);
        assert_eq!(shapes[0], before);
    }

    #[test]
    fn the_brush_resizes_in_range_and_shows_its_outline() {
        let frame = frame();
        let mut tool = MaskTool::new();
        let at = frame.to_screen((300.0, 200.0)).unwrap();
        assert!(tool.brush_outline(&frame, at).is_empty(), "not armed");
        tool.arm(Some(MaskKind::Brush));
        let outline = tool.brush_outline(&frame, at);
        assert_eq!(outline.len(), 2, "the edge and the full-effect edge");
        let radius = f64::from(BrushStroke::DEFAULT_RADIUS) * frame.long_side();
        let edge = frame.to_as_shot(outline[0][0]).unwrap();
        assert!((distance(edge, (300.0, 200.0)) - radius).abs() < 1e-6);
        tool.set_brush(tool.brush().resized(1e6));
        assert_eq!(tool.brush().radius, MAX_BRUSH_RADIUS);
        tool.set_brush(tool.brush().resized(1e-6));
        assert_eq!(tool.brush().radius, MIN_BRUSH_RADIUS);
        let hard = tool.brush().with(f32::NAN, 0.0, 300.0, false);
        assert_eq!(hard.radius, MIN_BRUSH_RADIUS);
        assert_eq!(hard.flow, 100.0);
        tool.set_brush(hard);
        assert_eq!(tool.brush_outline(&frame, at).len(), 1);
    }

    #[test]
    fn no_brush_mask_is_added_past_max_masks() {
        let frame = frame();
        let mut shapes = vec![radial(); MAX_MASKS];
        let mut tool = MaskTool::new();
        tool.arm(Some(MaskKind::Brush));
        let at = frame.to_screen((50.0, 50.0)).unwrap();
        assert!(tool.pointer_down(&shapes, &frame, at));
        assert_eq!(tool.pointer_up(&mut shapes, &frame), MaskRelease::None);
        assert_eq!(shapes.len(), MAX_MASKS);
    }

    #[test]
    fn dashes_cut_a_line() {
        let dashed = dashes(&[(0.0, 0.0), (25.0, 0.0)], 6.0, 4.0);
        assert_eq!(dashed.len(), 3);
        assert!(close(dashed[0][0], (0.0, 0.0)) && close(*dashed[0].last().unwrap(), (6.0, 0.0)));
        assert!(close(dashed[1][0], (10.0, 0.0)) && close(*dashed[1].last().unwrap(), (16.0, 0.0)));
        assert!(close(dashed[2][0], (20.0, 0.0)) && close(*dashed[2].last().unwrap(), (25.0, 0.0)));
    }

    #[test]
    fn lines_are_clipped_to_the_photo() {
        let frame = frame();
        let rect = frame.photo_rect();
        let mut tool = MaskTool::new();
        tool.select(Some(0));
        for mark in tool.marks(&[linear()], &frame) {
            for line in mark.solid.iter().chain(&mark.dashed) {
                for point in line {
                    assert!(point.0 >= rect[0] - 1e-6 && point.0 <= rect[2] + 1e-6);
                    assert!(point.1 >= rect[1] - 1e-6 && point.1 <= rect[3] + 1e-6);
                }
            }
        }
    }
}
