//! The crop tool's interaction model (#61), free of Slint and GPU.
//!
//! The tool works in *tool* coordinates (see [`crate::Framing`]): a square
//! holding the oriented frame turned by the straighten angle, in which the
//! crop is an upright rectangle. The view shows the tool square fitted; the
//! app converts pointer positions into tool pixels and draws the overlay from
//! [`CropTool::crop_rect`].
//!
//! Every edit keeps the crop inside the turned frame: drags and aspect
//! changes stop where the crop would leave it, and straightening shrinks the
//! crop about its centre from its size when the angle interaction started, so
//! turning back restores it.

use image_domain::{CropRect, Geometry};

use crate::affine::Affine;
use crate::framing::{Framing, fit_scale, tool_side, tool_to_oriented};
use crate::orientation::Orientation;
use crate::rect::{LevelRect, RectF};

/// The smallest crop side the tool makes, in oriented pixels.
const MIN_SIDE: f64 = 16.0;
/// How far outside the frame a corner may land, for rounding.
const SLACK: f64 = 1e-6;

/// Aspect ratio presets. Locked presets keep their ratio in the crop's
/// current orientation; [`CropTool::swap_orientation`] turns it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AspectPreset {
    /// The oriented frame's own ratio.
    Original,
    Square,
    FourFive,
    ThreeTwo,
    SixteenNine,
    Free,
}

impl AspectPreset {
    pub const ALL: [Self; 6] = [
        Self::Original,
        Self::Square,
        Self::FourFive,
        Self::ThreeTwo,
        Self::SixteenNine,
        Self::Free,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Original => "Original",
            Self::Square => "1:1",
            Self::FourFive => "4:5",
            Self::ThreeTwo => "3:2",
            Self::SixteenNine => "16:9",
            Self::Free => "Free",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.label() == label)
    }

    /// Long side over short side, or `None` for [`Self::Free`].
    fn long_ratio(self, oriented: (u32, u32)) -> Option<f64> {
        let (w, h) = (f64::from(oriented.0), f64::from(oriented.1));
        match self {
            Self::Original => Some(w.max(h) / w.min(h)),
            Self::Square => Some(1.0),
            Self::FourFive => Some(1.25),
            Self::ThreeTwo => Some(1.5),
            Self::SixteenNine => Some(16.0 / 9.0),
            Self::Free => None,
        }
    }
}

/// What a pointer position on the tool hits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CropHit {
    /// A corner handle: 0 top left, 1 top right, 2 bottom right, 3 bottom
    /// left.
    Corner(u8),
    /// An edge: 0 top, 1 right, 2 bottom, 3 left.
    Edge(u8),
    /// Inside the crop: dragging moves it.
    Inside,
    /// Outside the crop: dragging straightens.
    Outside,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Drag {
    hit: CropHit,
    start: (f64, f64),
    rect: RectF,
    centre: (f64, f64),
    size: (f64, f64),
    degrees: f32,
}

/// One crop tool session over one photo.
#[derive(Clone, Debug, PartialEq)]
pub struct CropTool {
    stored: (u32, u32),
    exif: Orientation,
    default_crop: Option<LevelRect>,
    initial: Geometry,
    geometry: Geometry,
    oriented: (u32, u32),
    /// Crop centre and size in oriented pixels, before straightening.
    centre: (f64, f64),
    size: (f64, f64),
    crop_touched: bool,
    preset: AspectPreset,
    portrait: bool,
    drag: Option<Drag>,
    straighten_base: Option<((f64, f64), (f64, f64))>,
}

impl CropTool {
    /// Opens the tool on a photo's committed `geometry`.
    pub fn new(
        stored: (u32, u32),
        exif: Orientation,
        geometry: Geometry,
        default_crop: Option<LevelRect>,
    ) -> Self {
        let mut tool = Self {
            stored,
            exif,
            default_crop,
            initial: geometry,
            geometry,
            oriented: (1, 1),
            centre: (0.0, 0.0),
            size: (1.0, 1.0),
            crop_touched: false,
            preset: AspectPreset::Free,
            portrait: false,
            drag: None,
            straighten_base: None,
        };
        tool.load(geometry, false);
        tool.preset = tool.matching_preset();
        tool
    }

    fn load(&mut self, geometry: Geometry, crop_touched: bool) {
        let framing = Framing::new(self.stored, self.exif, geometry, self.default_crop);
        self.geometry = framing.geometry();
        self.oriented = framing.oriented_size();
        self.centre = framing.crop_centre();
        let output = framing.output_size();
        self.size = (f64::from(output.0), f64::from(output.1));
        self.crop_touched = crop_touched;
        self.portrait = self.size.1 > self.size.0;
        self.drag = None;
        self.straighten_base = None;
    }

    fn matching_preset(&self) -> AspectPreset {
        let ratio = self.size.0.max(self.size.1) / self.size.0.min(self.size.1);
        AspectPreset::ALL
            .into_iter()
            .find(|preset| {
                preset
                    .long_ratio(self.oriented)
                    .is_some_and(|long| (long - ratio).abs() <= long * 0.005)
            })
            .unwrap_or(AspectPreset::Free)
    }

    /// The edited geometry. The crop stays `None` (the default crop) until
    /// the crop itself is edited.
    pub fn geometry(&self) -> Geometry {
        let mut geometry = self.geometry;
        if self.crop_touched {
            let (w, h) = (f64::from(self.oriented.0), f64::from(self.oriented.1));
            geometry.crop = CropRect::new(
                ((self.centre.0 - self.size.0 * 0.5) / w) as f32,
                ((self.centre.1 - self.size.1 * 0.5) / h) as f32,
                (self.size.0 / w) as f32,
                (self.size.1 / h) as f32,
            )
            .clamped();
        }
        geometry
    }

    /// The geometry the tool was opened with.
    pub const fn initial(&self) -> Geometry {
        self.initial
    }

    /// Whether committing would change the photo.
    pub fn is_changed(&self) -> bool {
        self.geometry() != self.initial
    }

    /// The framing of the edited geometry.
    pub fn framing(&self) -> Framing {
        Framing::new(self.stored, self.exif, self.geometry(), self.default_crop)
    }

    pub const fn preset(&self) -> AspectPreset {
        self.preset
    }

    /// Whether a locked preset is applied in portrait orientation.
    pub const fn is_portrait(&self) -> bool {
        self.portrait
    }

    pub const fn straighten_degrees(&self) -> f32 {
        self.geometry.straighten_degrees
    }

    /// The tool square's size.
    pub fn tool_size(&self) -> (u32, u32) {
        let side = tool_side(self.oriented);
        (side, side)
    }

    fn to_oriented(&self) -> Affine {
        tool_to_oriented(
            self.oriented,
            f64::from(self.geometry.straighten_degrees).to_radians(),
        )
    }

    fn to_tool(&self) -> Affine {
        self.to_oriented()
            .inverse()
            .expect("rotations are invertible")
    }

    /// The crop in tool pixels.
    pub fn crop_rect(&self) -> RectF {
        let centre = self.to_tool().apply(self.centre);
        RectF::new(
            centre.0 - self.size.0 * 0.5,
            centre.1 - self.size.1 * 0.5,
            centre.0 + self.size.0 * 0.5,
            centre.1 + self.size.1 * 0.5,
        )
    }

    /// The oriented frame's corners in tool pixels (top left, top right,
    /// bottom right, bottom left).
    pub fn frame_corners(&self) -> [(f64, f64); 4] {
        self.to_tool().map_corners(RectF::new(
            0.0,
            0.0,
            f64::from(self.oriented.0),
            f64::from(self.oriented.1),
        ))
    }

    fn fits(&self, rect: RectF) -> bool {
        let (w, h) = (f64::from(self.oriented.0), f64::from(self.oriented.1));
        self.to_oriented()
            .map_corners(rect)
            .into_iter()
            .all(|(x, y)| x >= -SLACK && y >= -SLACK && x <= w + SLACK && y <= h + SLACK)
    }

    fn set_rect(&mut self, rect: RectF) {
        self.centre = self.to_oriented().apply(rect.center());
        self.size = (rect.width(), rect.height());
        self.crop_touched = true;
    }

    /// The furthest `t ∈ [0, 1]` along `rect_at` that fits, assuming `t = 0`
    /// fits.
    fn furthest(&self, rect_at: impl Fn(f64) -> RectF) -> f64 {
        if self.fits(rect_at(1.0)) {
            return 1.0;
        }
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..40 {
            let mid = (lo + hi) * 0.5;
            if self.fits(rect_at(mid)) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        lo
    }

    fn ratio(&self) -> Option<f64> {
        self.preset
            .long_ratio(self.oriented)
            .map(|long| if self.portrait { 1.0 / long } else { long })
    }

    fn min_side(&self) -> f64 {
        MIN_SIDE.min(f64::from(self.oriented.0.min(self.oriented.1)))
    }

    /// What `point` (tool pixels) hits, with handles `tolerance` tool pixels
    /// wide.
    pub fn hit(&self, point: (f64, f64), tolerance: f64) -> CropHit {
        let rect = self.crop_rect();
        let corners = [
            (rect.x0, rect.y0),
            (rect.x1, rect.y0),
            (rect.x1, rect.y1),
            (rect.x0, rect.y1),
        ];
        for (index, corner) in corners.into_iter().enumerate() {
            if (point.0 - corner.0).abs() <= tolerance && (point.1 - corner.1).abs() <= tolerance {
                return CropHit::Corner(index as u8);
            }
        }
        let within_x = point.0 >= rect.x0 - tolerance && point.0 <= rect.x1 + tolerance;
        let within_y = point.1 >= rect.y0 - tolerance && point.1 <= rect.y1 + tolerance;
        if within_x && (point.1 - rect.y0).abs() <= tolerance {
            return CropHit::Edge(0);
        }
        if within_y && (point.0 - rect.x1).abs() <= tolerance {
            return CropHit::Edge(1);
        }
        if within_x && (point.1 - rect.y1).abs() <= tolerance {
            return CropHit::Edge(2);
        }
        if within_y && (point.0 - rect.x0).abs() <= tolerance {
            return CropHit::Edge(3);
        }
        if point.0 > rect.x0 && point.0 < rect.x1 && point.1 > rect.y0 && point.1 < rect.y1 {
            CropHit::Inside
        } else {
            CropHit::Outside
        }
    }

    /// Starts a drag at `point` and returns what it grabbed.
    pub fn begin_drag(&mut self, point: (f64, f64), tolerance: f64) -> CropHit {
        let hit = self.hit(point, tolerance);
        self.drag = Some(Drag {
            hit,
            start: point,
            rect: self.crop_rect(),
            centre: self.centre,
            size: self.size,
            degrees: self.geometry.straighten_degrees,
        });
        hit
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Continues the drag to `point`. Returns whether anything changed.
    pub fn drag_to(&mut self, point: (f64, f64)) -> bool {
        let Some(drag) = self.drag else {
            return false;
        };
        let before = (self.centre, self.size, self.geometry.straighten_degrees);
        match drag.hit {
            CropHit::Corner(corner) => self.drag_corner(&drag, corner, point),
            CropHit::Edge(edge) => self.drag_edge(&drag, edge, point),
            CropHit::Inside => self.drag_move(&drag, point),
            CropHit::Outside => {
                let centre = drag.rect.center();
                let angle = |p: (f64, f64)| (p.1 - centre.1).atan2(p.0 - centre.0);
                let mut delta = (angle(point) - angle(drag.start)).to_degrees();
                delta = (delta + 180.0).rem_euclid(360.0) - 180.0;
                self.straighten_from((drag.centre, drag.size), drag.degrees + delta as f32);
            }
        }
        before != (self.centre, self.size, self.geometry.straighten_degrees)
    }

    pub fn end_drag(&mut self) {
        self.drag = None;
    }

    fn drag_corner(&mut self, drag: &Drag, corner: u8, point: (f64, f64)) {
        let rect = drag.rect;
        let (sx, sy) = match corner {
            0 => (-1.0, -1.0),
            1 => (1.0, -1.0),
            2 => (1.0, 1.0),
            _ => (-1.0, 1.0),
        };
        let anchor = (
            if sx < 0.0 { rect.x1 } else { rect.x0 },
            if sy < 0.0 { rect.y1 } else { rect.y0 },
        );
        let min = self.min_side();
        let mut dx = ((point.0 - anchor.0) * sx).max(min);
        let mut dy = ((point.1 - anchor.1) * sy).max(min);
        if let Some(ratio) = self.ratio() {
            if dx > dy * ratio {
                dy = dx / ratio;
            } else {
                dx = dy * ratio;
            }
        }
        let start = (rect.width(), rect.height());
        let rect_at = |t: f64| {
            let w = start.0 + (dx - start.0) * t;
            let h = start.1 + (dy - start.1) * t;
            RectF::from_corners(anchor, (anchor.0 + sx * w, anchor.1 + sy * h))
        };
        let t = self.furthest(rect_at);
        self.set_rect(rect_at(t));
    }

    fn drag_edge(&mut self, drag: &Drag, edge: u8, point: (f64, f64)) {
        let rect = drag.rect;
        let min = self.min_side();
        let (cx, cy) = rect.center();
        let horizontal = edge == 1 || edge == 3;
        let target = if horizontal {
            let width = if edge == 1 {
                point.0 - rect.x0
            } else {
                rect.x1 - point.0
            }
            .max(min);
            let height = self.ratio().map_or(rect.height(), |ratio| width / ratio);
            let x0 = if edge == 1 { rect.x0 } else { rect.x1 - width };
            RectF::new(x0, cy - height * 0.5, x0 + width, cy + height * 0.5)
        } else {
            let height = if edge == 2 {
                point.1 - rect.y0
            } else {
                rect.y1 - point.1
            }
            .max(min);
            let width = self.ratio().map_or(rect.width(), |ratio| height * ratio);
            let y0 = if edge == 2 { rect.y0 } else { rect.y1 - height };
            RectF::new(cx - width * 0.5, y0, cx + width * 0.5, y0 + height)
        };
        let rect_at = |t: f64| lerp(rect, target, t);
        let t = self.furthest(rect_at);
        self.set_rect(rect_at(t));
    }

    fn drag_move(&mut self, drag: &Drag, point: (f64, f64)) {
        let rect = drag.rect;
        let delta = (point.0 - drag.start.0, point.1 - drag.start.1);
        // Each axis on its own, so the crop slides along an edge it meets.
        let along_x = |t: f64| offset(rect, delta.0 * t, 0.0);
        let tx = self.furthest(along_x);
        let moved = along_x(tx);
        let along_y = |t: f64| offset(moved, 0.0, delta.1 * t);
        let ty = self.furthest(along_y);
        self.set_rect(along_y(ty));
    }

    /// Sets the straighten angle (clamped to ±45°) as part of an angle
    /// interaction: the crop shrinks about its centre from its size when the
    /// interaction started. Call [`Self::end_straighten`] when it ends.
    pub fn set_straighten(&mut self, degrees: f32) {
        let base = *self.straighten_base.get_or_insert((self.centre, self.size));
        self.straighten_from(base, degrees);
    }

    pub fn end_straighten(&mut self) {
        self.straighten_base = None;
    }

    fn straighten_from(&mut self, base: ((f64, f64), (f64, f64)), degrees: f32) {
        if !degrees.is_finite() {
            return;
        }
        let degrees = degrees.clamp(-Geometry::MAX_STRAIGHTEN, Geometry::MAX_STRAIGHTEN) + 0.0;
        let (centre, size) = base;
        let frame = (f64::from(self.oriented.0), f64::from(self.oriented.1));
        let scale = fit_scale(centre, size, f64::from(degrees).to_radians(), frame);
        // An untouched (default) crop stays `None`: the framing shrinks it
        // the same way when it renders.
        self.geometry.straighten_degrees = degrees;
        self.centre = centre;
        self.size = (size.0 * scale, size.1 * scale);
    }

    /// Chooses an aspect preset. A locked preset makes the largest crop of
    /// that ratio around the current crop's centre, in its orientation
    /// ([`AspectPreset::Original`] on a square crop takes the frame's).
    pub fn set_preset(&mut self, preset: AspectPreset) {
        self.preset = preset;
        if preset == AspectPreset::Free {
            return;
        }
        self.portrait = if (self.size.0 - self.size.1).abs() < 0.5 {
            self.oriented.1 > self.oriented.0
        } else {
            self.size.1 > self.size.0
        };
        self.apply_ratio();
    }

    /// Turns the crop between landscape and portrait (the X key).
    pub fn swap_orientation(&mut self) {
        if let Some(ratio) = self.ratio()
            && (ratio - 1.0).abs() < 1e-9
        {
            return;
        }
        if self.preset == AspectPreset::Free {
            let rect = self.crop_rect();
            let (cx, cy) = rect.center();
            let (w, h) = (rect.height(), rect.width());
            let target = RectF::new(cx - w * 0.5, cy - h * 0.5, cx + w * 0.5, cy + h * 0.5);
            let rect_at = |t: f64| scale_about(target, (cx, cy), t);
            let t = self.furthest_scale(rect_at);
            self.set_rect(rect_at(t));
            return;
        }
        self.portrait = !self.portrait;
        self.apply_ratio();
    }

    fn apply_ratio(&mut self) {
        let Some(ratio) = self.ratio() else {
            return;
        };
        let centre = self.crop_rect().center();
        let side = f64::from(tool_side(self.oriented));
        let (w, h) = if ratio >= 1.0 {
            (side, side / ratio)
        } else {
            (side * ratio, side)
        };
        let target = RectF::new(
            centre.0 - w * 0.5,
            centre.1 - h * 0.5,
            centre.0 + w * 0.5,
            centre.1 + h * 0.5,
        );
        let rect_at = |t: f64| scale_about(target, centre, t);
        let t = self.furthest_scale(rect_at);
        self.set_rect(rect_at(t));
    }

    /// [`Self::furthest`] for scalings about a centre, where `t = 0` is a
    /// point; keeps at least the minimum side.
    fn furthest_scale(&self, rect_at: impl Fn(f64) -> RectF) -> f64 {
        let t = self.furthest(&rect_at);
        let rect = rect_at(t);
        let min = self.min_side();
        let short = rect.width().min(rect.height());
        if short < min && short > 0.0 {
            t * min / short
        } else {
            t
        }
    }

    /// Turns the photo a quarter turn; the crop turns with it.
    pub fn rotate(&mut self, clockwise: bool) {
        let mut geometry = self.geometry();
        if clockwise {
            geometry.rotate_clockwise();
        } else {
            geometry.rotate_counter_clockwise();
        }
        self.reload(geometry);
    }

    /// Mirrors the photo left to right; the crop and angle mirror with it.
    pub fn flip(&mut self) {
        let mut geometry = self.geometry();
        geometry.flip();
        self.reload(geometry);
    }

    fn reload(&mut self, geometry: Geometry) {
        let touched = self.crop_touched;
        let preset = self.preset;
        self.load(geometry, touched);
        self.preset = preset;
    }

    /// Back to the whole frame, level (an explicit full-frame crop, which
    /// also replaces an in-camera crop). Quarter turns and flip are kept.
    pub fn reset(&mut self) {
        let geometry = Geometry {
            crop: Some(CropRect::FULL),
            straighten_degrees: 0.0,
            ..self.geometry
        };
        self.load(geometry, true);
        self.preset = AspectPreset::Original;
    }
}

fn lerp(a: RectF, b: RectF, t: f64) -> RectF {
    RectF::new(
        a.x0 + (b.x0 - a.x0) * t,
        a.y0 + (b.y0 - a.y0) * t,
        a.x1 + (b.x1 - a.x1) * t,
        a.y1 + (b.y1 - a.y1) * t,
    )
}

fn offset(rect: RectF, dx: f64, dy: f64) -> RectF {
    RectF::new(rect.x0 + dx, rect.y0 + dy, rect.x1 + dx, rect.y1 + dy)
}

fn scale_about(rect: RectF, centre: (f64, f64), t: f64) -> RectF {
    RectF::new(
        centre.0 + (rect.x0 - centre.0) * t,
        centre.1 + (rect.y0 - centre.1) * t,
        centre.0 + (rect.x1 - centre.0) * t,
        centre.1 + (rect.y1 - centre.1) * t,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const STORED: (u32, u32) = (6000, 4000);

    fn tool() -> CropTool {
        CropTool::new(STORED, Orientation::NORMAL, Geometry::default(), None)
    }

    fn inside(tool: &CropTool) -> bool {
        tool.fits(tool.crop_rect())
    }

    fn ratio(rect: RectF) -> f64 {
        rect.width() / rect.height()
    }

    #[test]
    fn opening_and_committing_untouched_changes_nothing() {
        let square = LevelRect::new(1000, 0, 5000, 4000);
        let tool = CropTool::new(
            STORED,
            Orientation::NORMAL,
            Geometry::default(),
            Some(square),
        );
        assert!(!tool.is_changed());
        assert_eq!(tool.geometry().crop, None, "still the default crop");
        assert_eq!(tool.preset(), AspectPreset::Square);
        let rect = tool.crop_rect();
        assert!((rect.width() - 4000.0).abs() < 1e-6);
        assert_eq!(tool.tool_size(), (7212, 7212));
        assert_eq!(self::tool().preset(), AspectPreset::Original);
    }

    #[test]
    fn a_corner_drag_keeps_the_ratio_and_stays_inside() {
        let mut tool = tool();
        let rect = tool.crop_rect();
        // Drag the top-left corner inwards.
        assert_eq!(
            tool.begin_drag((rect.x0, rect.y0), 20.0),
            CropHit::Corner(0)
        );
        assert!(tool.drag_to((rect.x0 + 600.0, rect.y0 + 100.0)));
        tool.end_drag();
        let cropped = tool.crop_rect();
        assert!((ratio(cropped) - 1.5).abs() < 1e-9);
        assert_eq!((cropped.x1, cropped.y1), (rect.x1, rect.y1), "anchored");
        // The larger of the two extents wins: 3900 high is 5850 wide.
        assert!((cropped.width() - 5850.0).abs() < 1e-6);
        // Dragging far outside stops at the frame.
        let start = (cropped.x0, cropped.y0);
        tool.begin_drag(start, 20.0);
        tool.drag_to((start.0 - 5000.0, start.1 - 5000.0));
        tool.end_drag();
        assert!(inside(&tool));
        assert!((tool.crop_rect().width() - 6000.0).abs() < 1e-3);
        let geometry = tool.geometry();
        let crop = geometry.crop.expect("touched");
        assert!(crop.is_valid());
        assert!(tool.is_changed() || crop == CropRect::FULL);
    }

    #[test]
    fn free_edges_move_alone_and_moves_slide_along_edges() {
        let mut tool = tool();
        tool.set_preset(AspectPreset::Free);
        let rect = tool.crop_rect();
        let mid_right = (rect.x1, rect.center().1);
        assert_eq!(tool.begin_drag(mid_right, 20.0), CropHit::Edge(1));
        tool.drag_to((rect.x1 - 2000.0, mid_right.1));
        tool.end_drag();
        let narrowed = tool.crop_rect();
        assert!((narrowed.width() - 4000.0).abs() < 1e-6);
        assert!((narrowed.height() - 4000.0).abs() < 1e-6);
        // Move right and down: x is free, y is already at the frame.
        let centre = narrowed.center();
        assert_eq!(tool.begin_drag(centre, 20.0), CropHit::Inside);
        tool.drag_to((centre.0 + 5000.0, centre.1 + 300.0));
        tool.end_drag();
        let moved = tool.crop_rect();
        assert!((moved.x1 - rect.x1).abs() < 1e-3, "slid to the right edge");
        assert!((moved.y0 - narrowed.y0).abs() < 1e-3, "no room vertically");
        assert!(inside(&tool));
        let crop = tool.geometry().crop.expect("crop");
        assert!((crop.x - 2.0 / 6.0).abs() < 1e-5 && (crop.width - 4.0 / 6.0).abs() < 1e-5);
    }

    #[test]
    fn straightening_shrinks_from_the_start_and_turning_back_restores() {
        let mut tool = tool();
        let full = tool.crop_rect();
        for degrees in [2.0, 6.0, 12.0, -20.0, 60.0] {
            tool.set_straighten(degrees);
            assert!(inside(&tool), "{degrees}");
            assert!((ratio(tool.crop_rect()) - 1.5).abs() < 1e-9);
        }
        assert_eq!(tool.straighten_degrees(), 45.0);
        tool.set_straighten(0.0);
        tool.end_straighten();
        assert!((tool.crop_rect().width() - full.width()).abs() < 1e-6);
        assert!(!tool.is_changed(), "back where it started");

        // Dragging outside the crop turns it, clockwise for a clockwise drag.
        let rect = tool.crop_rect();
        let centre = rect.center();
        assert_eq!(
            tool.begin_drag((centre.0 + 3500.0, centre.1), 1.0),
            CropHit::Outside
        );
        let angle = 5.0_f64.to_radians();
        tool.drag_to((
            centre.0 + 3500.0 * angle.cos(),
            centre.1 + 3500.0 * angle.sin(),
        ));
        tool.end_drag();
        assert!((tool.straighten_degrees() - 5.0).abs() < 1e-3);
        assert!(inside(&tool));
        let framing = tool.framing();
        assert!((framing.radians() - angle).abs() < 1e-5);
    }

    #[test]
    fn presets_and_orientation_swap() {
        let mut tool = tool();
        tool.set_preset(AspectPreset::Square);
        assert!((ratio(tool.crop_rect()) - 1.0).abs() < 1e-9);
        assert!((tool.crop_rect().height() - 4000.0).abs() < 1e-3);
        tool.swap_orientation();
        assert!((ratio(tool.crop_rect()) - 1.0).abs() < 1e-9, "square stays");
        tool.set_preset(AspectPreset::FourFive);
        // A square crop takes the frame's (landscape) orientation: 5:4.
        assert!((ratio(tool.crop_rect()) - 1.25).abs() < 1e-9);
        tool.swap_orientation();
        assert!(tool.is_portrait());
        assert!((ratio(tool.crop_rect()) - 0.8).abs() < 1e-9);
        assert!((tool.crop_rect().height() - 4000.0).abs() < 1e-3);
        tool.set_preset(AspectPreset::SixteenNine);
        assert!(
            (ratio(tool.crop_rect()) - 9.0 / 16.0).abs() < 1e-9,
            "keeps portrait"
        );
        tool.set_preset(AspectPreset::Free);
        tool.swap_orientation();
        assert!((ratio(tool.crop_rect()) - 16.0 / 9.0).abs() < 1e-6);
        assert!(inside(&tool));
        assert_eq!(
            AspectPreset::from_label("4:5"),
            Some(AspectPreset::FourFive)
        );
    }

    #[test]
    fn turns_flips_and_reset() {
        let square = LevelRect::new(1000, 0, 5000, 4000);
        let mut tool = CropTool::new(
            STORED,
            Orientation::NORMAL,
            Geometry::default(),
            Some(square),
        );
        tool.rotate(true);
        assert_eq!(tool.geometry().quarter_turns, 1);
        assert_eq!(tool.geometry().crop, None, "the default crop turns along");
        assert_eq!(tool.tool_size(), (7212, 7212));
        tool.flip();
        assert!(tool.geometry().flip_horizontal);
        tool.set_straighten(3.0);
        tool.end_straighten();
        tool.reset();
        let geometry = tool.geometry();
        assert_eq!(geometry.crop, Some(CropRect::FULL));
        assert_eq!(geometry.straighten_degrees, 0.0);
        assert_eq!(
            (geometry.quarter_turns, geometry.flip_horizontal),
            (1, true)
        );
        assert_eq!(tool.framing().output_size(), (4000, 6000));
    }

    #[test]
    fn a_crop_edited_on_a_turned_photo_lands_on_the_same_stored_pixels() {
        for value in 1..=8 {
            let exif = Orientation::from_exif(value);
            let mut tool = CropTool::new(STORED, exif, Geometry::default(), None);
            tool.set_preset(AspectPreset::Free);
            let rect = tool.crop_rect();
            tool.begin_drag((rect.x0, rect.y0), 10.0);
            tool.drag_to((rect.x0 + 400.0, rect.y0 + 200.0));
            tool.end_drag();
            let framing = tool.framing();
            let before = framing.stored_bounds();
            let mut turned = tool.clone();
            turned.rotate(true);
            turned.flip();
            assert_eq!(turned.framing().stored_bounds(), before, "exif {value}");
        }
    }
}
