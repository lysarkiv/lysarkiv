//! The crop tool's interaction model (#61), free of Slint and GPU.
//!
//! The tool works in *tool* coordinates (see [`crate::Framing`]): a square
//! holding the canvas (the oriented frame corrected for perspective and
//! distortion) turned by the straighten angle, in which the
//! crop is an upright rectangle. The view shows the tool square fitted; the
//! app converts pointer positions into tool pixels and draws the overlay from
//! [`CropTool::crop_rect`].
//!
//! Every edit keeps the crop inside the turned frame (and, under a
//! perspective or distortion correction, inside the corrected image): drags
//! and aspect
//! changes stop where the crop would leave it, and straightening shrinks the
//! crop about its centre from its size when the angle interaction started, so
//! turning back restores it.

use image_domain::{CropRect, Geometry, LensDistortion, Warp};

use crate::affine::Affine;
use crate::framing::{
    Framing, fit_scale, outline_fits, tool_side, tool_to_canvas, warped_fit_scale,
};
use crate::orientation::Orientation;
use crate::rect::{LevelRect, RectF};

/// The smallest crop side the tool makes, in canvas pixels.
const MIN_SIDE: f64 = 16.0;

/// Aspect ratio presets. Locked presets keep their ratio in the crop's
/// current orientation; [`CropTool::swap_orientation`] turns it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AspectPreset {
    /// The oriented frame's own ratio.
    Original,
    /// The camera's framing (#177): its in-camera aspect crop's ratio, or
    /// the frame's when it has none.
    AsShot,
    Square,
    FourFive,
    SevenFive,
    ThreeTwo,
    SixteenNine,
    TwoOne,
    /// 65:24, the Hasselblad XPan's panorama.
    XPan,
    /// A ratio the user typed (#93).
    Custom(CustomAspect),
    Free,
}

impl AspectPreset {
    /// The built-in presets, in the crop panel's order.
    pub const ALL: [Self; 10] = [
        Self::Original,
        Self::AsShot,
        Self::Square,
        Self::FourFive,
        Self::SevenFive,
        Self::ThreeTwo,
        Self::SixteenNine,
        Self::TwoOne,
        Self::XPan,
        Self::Free,
    ];

    pub fn label(self) -> String {
        match self {
            Self::Original => "Original".to_owned(),
            Self::AsShot => "As Shot".to_owned(),
            Self::Square => "1:1".to_owned(),
            Self::FourFive => "4:5".to_owned(),
            Self::SevenFive => "7:5".to_owned(),
            Self::ThreeTwo => "3:2".to_owned(),
            Self::SixteenNine => "16:9".to_owned(),
            Self::TwoOne => "2:1".to_owned(),
            Self::XPan => "65:24".to_owned(),
            Self::Custom(aspect) => aspect.label(),
            Self::Free => "Free".to_owned(),
        }
    }

    /// A built-in preset by its label, else a typed ratio
    /// ([`CustomAspect::parse`]); a typed ratio equal to a built-in one, in
    /// either orientation, is that built-in.
    pub fn from_label(label: &str) -> Option<Self> {
        let label = label.trim();
        if let Some(preset) = Self::ALL.into_iter().find(|preset| preset.label() == label) {
            return Some(preset);
        }
        CustomAspect::parse(label).map(CustomAspect::preset)
    }

    /// The fixed ratio as long side : short side, reduced.
    fn sides(self) -> Option<(u64, u64)> {
        match self {
            Self::Square => Some((1, 1)),
            Self::FourFive => Some((5, 4)),
            Self::SevenFive => Some((7, 5)),
            Self::ThreeTwo => Some((3, 2)),
            Self::SixteenNine => Some((16, 9)),
            Self::TwoOne => Some((2, 1)),
            Self::XPan => Some((65, 24)),
            Self::Custom(aspect) => Some(aspect.reduced()),
            Self::Original | Self::AsShot | Self::Free => None,
        }
    }

    /// Long side over short side, or `None` for [`Self::Free`]: of the
    /// `oriented` frame for [`Self::Original`], of the camera's framing
    /// `as_shot` for [`Self::AsShot`].
    fn long_ratio(self, oriented: (u32, u32), as_shot: (u32, u32)) -> Option<f64> {
        let long = |(w, h): (u32, u32)| {
            let (w, h) = (f64::from(w.max(1)), f64::from(h.max(1)));
            w.max(h) / w.min(h)
        };
        match self {
            Self::Original => Some(long(oriented)),
            Self::AsShot => Some(long(as_shot)),
            Self::Free => None,
            preset => preset
                .sides()
                .map(|(long, short)| long as f64 / short as f64),
        }
    }
}

/// A typed aspect ratio such as `65:24` or `2.39:1` (#93). Each side keeps
/// the precision it was typed with (up to hundredths) for its label; two
/// ratios are equal when their proportions are, in either orientation,
/// because the crop tool applies a ratio in the crop's own orientation.
#[derive(Clone, Copy, Debug)]
pub struct CustomAspect {
    /// The sides as typed, in hundredths.
    width: u32,
    height: u32,
}

impl CustomAspect {
    /// The largest side a ratio may be typed with.
    pub const LARGEST_SIDE: f64 = 1000.0;
    /// [`Self::LARGEST_SIDE`] in hundredths.
    const MAX_SIDE: u32 = 100_000;
    /// Long side over short side at most, so the crop stays usable.
    pub const MAX_RATIO: f64 = 10.0;

    /// Reads `W:H` (also `W x H`, `W/H`, or a lone `W` for `W:1`) with
    /// positive sides of at most two decimals, and a ratio up to
    /// [`Self::MAX_RATIO`].
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (width, height) = match text.find([':', 'x', 'X', '\u{d7}', '/']) {
            Some(at) => {
                let separator = text[at..].chars().next()?.len_utf8();
                (&text[..at], &text[at + separator..])
            }
            None => (text, "1"),
        };
        let aspect = Self {
            width: hundredths(width)?,
            height: hundredths(height)?,
        };
        let (long, short) = aspect.reduced();
        (long as f64 <= short as f64 * Self::MAX_RATIO).then_some(aspect)
    }

    /// The ratio as typed, for example `65:24` or `2.39:1`.
    pub fn label(self) -> String {
        format!("{}:{}", side_text(self.width), side_text(self.height))
    }

    /// The built-in preset with this ratio, else [`AspectPreset::Custom`].
    pub fn preset(self) -> AspectPreset {
        AspectPreset::ALL
            .into_iter()
            .find(|preset| preset.sides() == Some(self.reduced()))
            .unwrap_or(AspectPreset::Custom(self))
    }

    /// Long side : short side in lowest terms.
    fn reduced(self) -> (u64, u64) {
        let (a, b) = (u64::from(self.width), u64::from(self.height));
        let divisor = gcd(a, b);
        (a.max(b) / divisor, a.min(b) / divisor)
    }
}

impl PartialEq for CustomAspect {
    fn eq(&self, other: &Self) -> bool {
        self.reduced() == other.reduced()
    }
}

impl Eq for CustomAspect {}

impl std::hash::Hash for CustomAspect {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.reduced().hash(state);
    }
}

/// A positive decimal with at most two decimals, in hundredths.
fn hundredths(text: &str) -> Option<u32> {
    let text = text.trim();
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    if (whole.is_empty() && fraction.is_empty())
        || fraction.len() > 2
        || !digits(whole)
        || !digits(fraction)
    {
        return None;
    }
    let whole: u32 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let fraction: u32 = format!("{fraction:0<2}").parse().ok()?;
    let value = whole.checked_mul(100)?.checked_add(fraction)?;
    (1..=CustomAspect::MAX_SIDE)
        .contains(&value)
        .then_some(value)
}

fn side_text(hundredths: u32) -> String {
    let (whole, fraction) = (hundredths / 100, hundredths % 100);
    match fraction {
        0 => whole.to_string(),
        _ if fraction % 10 == 0 => format!("{whole}.{}", fraction / 10),
        _ => format!("{whole}.{fraction:02}"),
    }
}

const fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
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
    /// The source's lens distortion profile, under a process correcting it.
    lens: Option<LensDistortion>,
    initial: Geometry,
    geometry: Geometry,
    oriented: (u32, u32),
    /// The perspective and distortion correction of the canvas.
    warp: Option<Warp>,
    /// What the crop must stay inside ([`Framing::fit_warp`]).
    fit_warp: Option<Warp>,
    /// Crop centre and size in canvas pixels, before straightening.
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
        Self::with_lens(stored, exif, geometry, default_crop, None)
    }

    /// [`Self::new`] for a photo whose framing corrects `lens`
    /// ([`Framing::with_lens`]).
    pub fn with_lens(
        stored: (u32, u32),
        exif: Orientation,
        geometry: Geometry,
        default_crop: Option<LevelRect>,
        lens: Option<LensDistortion>,
    ) -> Self {
        let mut tool = Self {
            stored,
            exif,
            default_crop,
            lens,
            initial: geometry,
            geometry,
            oriented: (1, 1),
            warp: None,
            fit_warp: None,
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
        let framing = Framing::with_lens(
            self.stored,
            self.exif,
            geometry,
            self.default_crop,
            self.lens,
        );
        self.geometry = framing.geometry();
        self.oriented = framing.oriented_size();
        self.warp = framing.warp();
        self.fit_warp = framing.fit_warp();
        self.centre = framing.crop_centre();
        let output = framing.output_size();
        self.size = (f64::from(output.0), f64::from(output.1));
        self.crop_touched = crop_touched;
        self.portrait = self.size.1 > self.size.0;
        self.drag = None;
        self.straighten_base = None;
    }

    /// The first built-in preset the crop has; an in-camera crop with a
    /// named ratio (1:1, 16:9) reads as that ratio rather than As Shot.
    fn matching_preset(&self) -> AspectPreset {
        AspectPreset::ALL
            .into_iter()
            .filter(|&preset| preset != AspectPreset::AsShot)
            .chain([AspectPreset::AsShot])
            .find(|&preset| self.crop_has(preset))
            .unwrap_or(AspectPreset::Free)
    }

    /// Whether the crop has `preset`'s ratio, within half a percent.
    fn crop_has(&self, preset: AspectPreset) -> bool {
        let ratio = self.size.0.max(self.size.1) / self.size.0.min(self.size.1);
        preset
            .long_ratio(self.oriented, self.as_shot_size())
            .is_some_and(|long| (long - ratio).abs() <= long * 0.005)
    }

    /// The camera's framing: its in-camera crop's size, else the frame's.
    /// (A ratio, so the quarter turns do not matter.)
    fn as_shot_size(&self) -> (u32, u32) {
        self.default_crop
            .map_or(self.oriented, |rect| (rect.width(), rect.height()))
    }

    /// Shows the first of the user's `saved` ratios (#93) that the crop has
    /// as its preset, when no built-in one matched.
    pub fn recognise(&mut self, saved: &[CustomAspect]) {
        if self.preset != AspectPreset::Free {
            return;
        }
        if let Some(&aspect) = saved
            .iter()
            .find(|&&aspect| self.crop_has(AspectPreset::Custom(aspect)))
        {
            self.preset = AspectPreset::Custom(aspect);
        }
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
        Framing::with_lens(
            self.stored,
            self.exif,
            self.geometry(),
            self.default_crop,
            self.lens,
        )
    }

    /// The source's lens distortion profile, whether or not the edited
    /// geometry applies it.
    pub const fn source_lens(&self) -> Option<LensDistortion> {
        self.lens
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
        tool_to_canvas(
            self.oriented,
            f64::from(self.geometry.straighten_degrees).to_radians(),
        )
    }

    fn to_tool(&self) -> Affine {
        self.to_oriented()
            .inverse()
            .expect("rotations are invertible")
    }

    /// The oriented frame's size, also the canvas's.
    pub const fn oriented_size(&self) -> (u32, u32) {
        self.oriented
    }

    /// The point of the oriented frame (before any perspective or
    /// distortion correction) that the tool point `point` shows; `None`
    /// where the correction shows nothing.
    pub fn tool_to_oriented(&self, point: (f64, f64)) -> Option<(f64, f64)> {
        let canvas = self.to_oriented().apply(point);
        match &self.warp {
            Some(warp) => warp.to_source(canvas),
            None => Some(canvas),
        }
    }

    /// Where the tool shows the oriented point `point`; `None` where the
    /// correction does not show it.
    pub fn oriented_to_tool(&self, point: (f64, f64)) -> Option<(f64, f64)> {
        let canvas = match &self.warp {
            Some(warp) => warp.to_canvas(point)?,
            None => point,
        };
        Some(self.to_tool().apply(canvas))
    }

    /// Where the oriented frame shows the as-shot point at fractions
    /// `(u, v)` of the as-shot frame (the photo before the user's quarter
    /// turns and flip, #136), in oriented pixels.
    pub fn as_shot_to_oriented(&self, point: (f64, f64)) -> (f64, f64) {
        crate::framing::as_shot_to_oriented(
            crate::framing::user_orientation(&self.geometry),
            self.oriented,
            point,
        )
    }

    /// The as-shot point, in fractions of the as-shot frame, at the
    /// oriented pixel `point`.
    pub fn oriented_to_as_shot(&self, point: (f64, f64)) -> (f64, f64) {
        crate::framing::oriented_to_as_shot(
            crate::framing::user_orientation(&self.geometry),
            self.oriented,
            point,
        )
    }

    /// Whether the user's quarter turns swap the as-shot frame's axes: a
    /// guide plumb as shot is level in the oriented frame.
    pub fn turns_axes(&self) -> bool {
        crate::framing::user_orientation(&self.geometry).swaps_axes()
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

    /// The canvas corners in tool pixels (top left, top right, bottom right,
    /// bottom left).
    pub fn frame_corners(&self) -> [(f64, f64); 4] {
        self.to_tool().map_corners(RectF::new(
            0.0,
            0.0,
            f64::from(self.oriented.0),
            f64::from(self.oriented.1),
        ))
    }

    /// What the crop tool's view fits (#142), in tool pixels: the photo
    /// as the tool shows it (the oriented frame turned, and through the
    /// perspective and distortion correction), together with the crop,
    /// within the tool square.
    pub fn view_bounds(&self) -> RectF {
        // Points per edge of a warped frame, whose edges may bow.
        const SAMPLES: u32 = 32;
        let (w, h) = (f64::from(self.oriented.0), f64::from(self.oriented.1));
        let mut bounds = self.crop_rect();
        let mut add = |(x, y): (f64, f64)| {
            if x.is_finite() && y.is_finite() {
                bounds = bounds.union(RectF::new(x, y, x, y));
            }
        };
        if self.warp.is_some() {
            for step in 0..SAMPLES {
                let t = f64::from(step) / f64::from(SAMPLES);
                for point in [
                    (w * t, 0.0),
                    (w, h * t),
                    (w * (1.0 - t), h),
                    (0.0, h * (1.0 - t)),
                ] {
                    if let Some(shown) = self.oriented_to_tool(point) {
                        add(shown);
                    }
                }
            }
        } else {
            for corner in self.frame_corners() {
                add(corner);
            }
        }
        let side = f64::from(tool_side(self.oriented));
        bounds.intersect(RectF::new(0.0, 0.0, side, side))
    }

    fn fits(&self, rect: RectF) -> bool {
        let canvas = (f64::from(self.oriented.0), f64::from(self.oriented.1));
        let corners = self.to_oriented().map_corners(rect);
        outline_fits(self.fit_warp.as_ref(), canvas, corners)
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
            .long_ratio(self.oriented, self.as_shot_size())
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

    /// Whether a straighten or perspective change is under way: between
    /// [`Self::set_straighten`] or [`Self::set_perspective`] and
    /// [`Self::end_straighten`].
    pub const fn is_straightening(&self) -> bool {
        self.straighten_base.is_some()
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
        let radians = f64::from(degrees).to_radians();
        let scale = match &self.fit_warp {
            Some(warp) => warped_fit_scale(warp, frame, centre, size, radians),
            None => fit_scale(centre, size, radians, frame),
        };
        // An untouched (default) crop stays `None`: the framing shrinks it
        // the same way when it renders.
        self.geometry.straighten_degrees = degrees;
        self.centre = centre;
        self.size = (size.0 * scale, size.1 * scale);
    }

    /// Sets Vertical and Horizontal perspective (`−100..=100`) and the
    /// straighten angle together, as part of an angle interaction (guided
    /// perspective, #129): the crop is fitted to the corrected image from
    /// its size and place when the interaction started, so a correction
    /// taken back restores it. Call [`Self::end_straighten`] when it ends.
    pub fn set_perspective(&mut self, vertical: f32, horizontal: f32, degrees: f32) {
        if ![vertical, horizontal, degrees]
            .iter()
            .all(|value| value.is_finite())
        {
            return;
        }
        self.reframe(|geometry| {
            geometry.perspective_vertical =
                vertical.clamp(-Geometry::MAX_WARP, Geometry::MAX_WARP) + 0.0;
            geometry.perspective_horizontal =
                horizontal.clamp(-Geometry::MAX_WARP, Geometry::MAX_WARP) + 0.0;
            geometry.straighten_degrees =
                degrees.clamp(-Geometry::MAX_STRAIGHTEN, Geometry::MAX_STRAIGHTEN) + 0.0;
        });
    }

    /// Sets the manual Distortion amount (`−100..=100`) and whether the lens
    /// profile corrects the frame (#170), as part of an angle interaction
    /// like [`Self::set_perspective`]: the crop is fitted to the newly
    /// corrected image from where the interaction started. Call
    /// [`Self::end_straighten`] when it ends.
    pub fn set_lens_corrections(&mut self, distortion: f32, profile_corrections: bool) {
        if !distortion.is_finite() {
            return;
        }
        self.reframe(|geometry| {
            geometry.distortion = distortion.clamp(-Geometry::MAX_WARP, Geometry::MAX_WARP) + 0.0;
            geometry.profile_corrections = profile_corrections;
        });
    }

    /// Reloads the tool on `edit`ed values, fitting the crop the
    /// interaction started with to the new correction and keeping the
    /// aspect preset and orientation.
    fn reframe(&mut self, edit: impl FnOnce(&mut Geometry)) {
        let base = *self.straighten_base.get_or_insert((self.centre, self.size));
        let mut geometry = self.geometry;
        edit(&mut geometry);
        if self.crop_touched {
            let (w, h) = (f64::from(self.oriented.0), f64::from(self.oriented.1));
            let ((cx, cy), (bw, bh)) = base;
            geometry.crop = CropRect::new(
                ((cx - bw * 0.5) / w) as f32,
                ((cy - bh * 0.5) / h) as f32,
                (bw / w) as f32,
                (bh / h) as f32,
            )
            .clamped();
        }
        let (preset, portrait) = (self.preset, self.portrait);
        self.load(geometry, self.crop_touched);
        (self.preset, self.portrait) = (preset, portrait);
        self.straighten_base = Some(base);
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

    /// Whether the crop keeps its ratio while dragged (#177): any preset
    /// but [`AspectPreset::Free`].
    pub fn is_locked(&self) -> bool {
        self.preset != AspectPreset::Free
    }

    /// Locks the crop's current ratio without changing the crop (#177):
    /// the built-in preset it has, else the first of the user's `saved`
    /// ratios it has, else its own ratio to hundredths (which reads as a
    /// typed one). A crop longer than [`CustomAspect::MAX_RATIO`] stays
    /// free. Does nothing while locked.
    pub fn lock(&mut self, saved: &[CustomAspect]) {
        if self.is_locked() {
            return;
        }
        let matched = self.matching_preset();
        if matched != AspectPreset::Free {
            self.preset = matched;
        } else {
            self.recognise(saved);
        }
        if !self.is_locked() {
            let (w, h) = self.size;
            let aspect = CustomAspect {
                width: (w / w.min(h) * 100.0).round() as u32,
                height: (h / w.min(h) * 100.0).round() as u32,
            };
            let (long, short) = aspect.reduced();
            if long as f64 <= short as f64 * CustomAspect::MAX_RATIO {
                self.preset = aspect.preset();
            }
        }
        self.portrait = self.size.1 > self.size.0;
    }

    /// Lets the crop's ratio change as it is dragged ([`AspectPreset::Free`]).
    pub fn unlock(&mut self) {
        self.preset = AspectPreset::Free;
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

    /// Reset Geometry (#169): the default crop, level, without perspective
    /// or manual distortion and with the lens profile on, as a photo that
    /// was never framed ([`Geometry::reset_keeping_orientation`]). Quarter
    /// turns and flip are kept.
    pub fn reset_geometry(&mut self) {
        self.load(self.geometry.reset_keeping_orientation(), false);
        self.preset = self.matching_preset();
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
    fn the_view_bounds_are_the_turned_and_corrected_photo() {
        let mut tool = tool();
        let side = f64::from(tool.tool_size().0);
        let level = tool.view_bounds();
        assert!((level.width() - 6000.0).abs() < 1e-6, "{level:?}");
        assert!((level.height() - 4000.0).abs() < 1e-6);
        assert!((level.center().0 - side * 0.5).abs() < 1e-6);

        // Turned 20°: the turned frame's bounding box.
        tool.set_straighten(20.0);
        assert!(tool.is_straightening());
        tool.end_straighten();
        assert!(!tool.is_straightening());
        let (sin, cos) = 20_f64.to_radians().sin_cos();
        let turned = tool.view_bounds();
        assert!((turned.width() - (6000.0 * cos + 4000.0 * sin)).abs() < 1e-6);
        assert!((turned.height() - (6000.0 * sin + 4000.0 * cos)).abs() < 1e-6);
        assert!(turned.x0 >= 0.0 && turned.x1 <= side);

        // A keystone correction: the corrected outline, which holds the
        // crop and stays in the square.
        tool.set_perspective(-40.0, 0.0, 20.0);
        tool.end_straighten();
        let warped = tool.view_bounds();
        let crop = tool.crop_rect();
        assert_ne!(warped, turned);
        assert!(warped.x0 <= crop.x0 && warped.x1 >= crop.x1);
        assert!(warped.y0 <= crop.y0 && warped.y1 >= crop.y1);
        assert!(warped.x0 >= 0.0 && warped.y0 >= 0.0);
        assert!(warped.x1 <= side && warped.y1 <= side);
        // Every frame point the tool shows in its square lies inside.
        for point in [(0.0, 0.0), (6000.0, 0.0), (3000.0, 4000.0), (0.0, 2000.0)] {
            let (x, y) = tool.oriented_to_tool(point).expect("shown");
            let (x, y) = (x.clamp(0.0, side), y.clamp(0.0, side));
            assert!(
                x >= warped.x0 - 1e-6 && x <= warped.x1 + 1e-6,
                "{point:?} -> {x}"
            );
            assert!(y >= warped.y0 - 1e-6 && y <= warped.y1 + 1e-6);
        }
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

    fn custom(text: &str) -> CustomAspect {
        CustomAspect::parse(text).unwrap_or_else(|| panic!("{text} parses"))
    }

    #[test]
    fn typed_ratios_parse_keep_their_label_and_compare_by_proportion() {
        assert_eq!(custom("2.39:1").label(), "2.39:1");
        assert_eq!(custom(" 2.39 : 1 ").label(), "2.39:1");
        assert_eq!(custom("1.85").label(), "1.85:1", "a lone number is N:1");
        assert_eq!(custom("2.4x1").label(), "2.4:1");
        assert_eq!(custom("6 \u{d7} 17").label(), "6:17");
        assert_eq!(custom("3/1").label(), "3:1");
        assert_eq!(custom(".5:1").label(), "0.5:1");
        assert_eq!(custom("2.50:1").label(), "2.5:1");
        for bad in [
            "",
            ":",
            "abc",
            "0:1",
            "1:0",
            "-2:1",
            "1e3:1",
            "2.391:1",
            "1:2:3",
            "11:1",
            "1001:1000",
        ] {
            assert_eq!(CustomAspect::parse(bad), None, "{bad:?}");
        }
        assert_eq!(custom("10:1").label(), "10:1", "the largest ratio");
        assert_eq!(custom("6:17"), custom("17:6"), "either orientation");
        assert_eq!(custom("2.4:1"), custom("12:5"));
        assert_ne!(custom("2.39:1"), custom("2.4:1"));
        let mut set = std::collections::HashSet::new();
        set.insert(custom("2.4:1"));
        assert!(set.contains(&custom("5:12")), "hash follows equality");

        // Built-in ratios come back as the built-in preset.
        assert_eq!(
            AspectPreset::from_label("1.5:1"),
            Some(AspectPreset::ThreeTwo)
        );
        assert_eq!(AspectPreset::from_label("24:65"), Some(AspectPreset::XPan));
        assert_eq!(
            AspectPreset::from_label("2.39:1"),
            Some(AspectPreset::Custom(custom("2.39:1")))
        );
        assert_eq!(AspectPreset::from_label("nonsense"), None);
        for preset in AspectPreset::ALL {
            assert_eq!(AspectPreset::from_label(&preset.label()), Some(preset));
        }
    }

    #[test]
    fn a_custom_ratio_crops_like_a_preset_and_swaps_with_x() {
        let mut tool = tool();
        let cinema = custom("2.39:1");
        tool.set_preset(AspectPreset::Custom(cinema));
        assert_eq!(tool.preset().label(), "2.39:1");
        assert!((ratio(tool.crop_rect()) - 2.39).abs() < 1e-9);
        assert!((tool.crop_rect().width() - 6000.0).abs() < 1e-3, "widest");
        assert!(inside(&tool));
        tool.swap_orientation();
        assert!(tool.is_portrait());
        assert!((ratio(tool.crop_rect()) - 1.0 / 2.39).abs() < 1e-9);
        assert!(inside(&tool));

        // Reopened, the crop shows the saved ratio it has, after built-ins.
        let geometry = tool.geometry();
        let mut reopened = CropTool::new(STORED, Orientation::NORMAL, geometry, None);
        assert_eq!(reopened.preset(), AspectPreset::Free);
        reopened.recognise(&[custom("2:1"), cinema]);
        assert_eq!(reopened.preset(), AspectPreset::Custom(cinema));
        assert!(reopened.is_portrait());
        tool.set_preset(AspectPreset::XPan);
        let mut xpan = CropTool::new(STORED, Orientation::NORMAL, tool.geometry(), None);
        xpan.recognise(&[custom("65:24")]);
        assert_eq!(xpan.preset(), AspectPreset::XPan, "a built-in wins");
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

    /// Under a keystone correction, drags stop at the corrected image's
    /// edge, straightening shrinks into it, and an untouched crop commits
    /// unchanged (so the settings keep the crop for when the correction is
    /// taken back).
    #[test]
    fn edits_stay_inside_a_warped_frame() {
        let geometry = Geometry {
            perspective_vertical: -70.0,
            ..Geometry::default()
        };
        let mut tool = CropTool::new(STORED, Orientation::NORMAL, geometry, None);
        assert_eq!(tool.geometry(), geometry);
        assert!(inside(&tool));
        let start = tool.crop_rect();
        assert!(start.width() < 6000.0);
        // Dragging the top-left corner far out stops where it still fits.
        tool.set_preset(AspectPreset::Free);
        tool.begin_drag((start.x0, start.y0), 4.0);
        tool.drag_to((start.x0 - 3000.0, start.y0 - 3000.0));
        tool.end_drag();
        assert!(inside(&tool));
        tool.set_straighten(8.0);
        tool.end_straighten();
        assert!(inside(&tool));
        let framing = tool.framing();
        assert!(framing.warp().is_some());
        let committed = tool.geometry();
        assert_eq!(committed.perspective_vertical, -70.0);
        let map = framing.output_to_stored();
        let (w, h) = framing.output_size();
        for (x, y) in [(0, 0), (w, 0), (w, h), (0, h), (w / 2, 0), (0, h / 2)] {
            let (sx, sy) = map
                .apply((f64::from(x), f64::from(y)))
                .expect("shows the frame");
            assert!((-1e-3..=6000.001).contains(&sx) && (-1e-3..=4000.001).contains(&sy));
        }
    }

    /// Guided perspective (#129) sets the tilt and angle mid-session: the
    /// crop fits the corrected image from where the interaction started,
    /// so taking the correction back in the same interaction restores it,
    /// and tool and oriented points map both ways through the warp.
    #[test]
    fn perspective_changes_mid_session_refit_the_crop() {
        let mut tool = tool();
        tool.set_preset(AspectPreset::Free);
        let start = tool.crop_rect();
        tool.begin_drag((start.x0, start.y0), 4.0);
        tool.drag_to((start.x0 + 600.0, start.y0 + 400.0));
        tool.end_drag();
        let cropped = tool.crop_rect();

        tool.set_perspective(-60.0, 20.0, 3.0);
        assert!(inside(&tool));
        assert!(tool.crop_rect().width() < cropped.width());
        let geometry = tool.geometry();
        assert_eq!(
            (
                geometry.perspective_vertical,
                geometry.perspective_horizontal,
                geometry.straighten_degrees
            ),
            (-60.0, 20.0, 3.0)
        );
        assert!(tool.is_changed());
        for point in [(1000.0, 800.0), (3000.0, 2000.0), (5500.0, 3700.0)] {
            let shown = tool.oriented_to_tool(point).expect("shown");
            let back = tool.tool_to_oriented(shown).expect("a source");
            assert!((back.0 - point.0).abs() < 1e-6 && (back.1 - point.1).abs() < 1e-6);
        }
        tool.set_perspective(0.0, 0.0, 0.0);
        tool.end_straighten();
        let back = tool.crop_rect();
        assert!(
            (back.width() - cropped.width()).abs() < 1e-6
                && (back.center().0 - cropped.center().0).abs() < 1e-6,
            "{back:?} vs {cropped:?}"
        );
        assert_eq!(tool.geometry().perspective_vertical, 0.0);
        // Out-of-range values are clamped, non-finite ones ignored.
        tool.set_perspective(-250.0, f32::NAN, 0.0);
        assert_eq!(tool.geometry().perspective_vertical, 0.0);
        tool.set_perspective(-250.0, 0.0, 60.0);
        assert_eq!(tool.geometry().perspective_vertical, -Geometry::MAX_WARP);
        assert_eq!(tool.straighten_degrees(), Geometry::MAX_STRAIGHTEN);
        assert!(tool.geometry().is_valid());
    }

    /// The lens profile toggle and the Distortion slider (#170) apply
    /// mid-session: on top of a keystone correction the crop is refitted
    /// to the combined warp from where the interaction started and stays
    /// inside it, and taking the change back in the same interaction
    /// restores the crop.
    #[test]
    fn lens_corrections_change_mid_session_and_keep_the_crop_inside() {
        let lens = LensDistortion::new(STORED, [-0.0388, -0.0006, 0.0064]).expect("barrel");
        let geometry = Geometry {
            perspective_vertical: -40.0,
            straighten_degrees: 2.0,
            ..Geometry::default()
        };
        let mut tool = CropTool::with_lens(STORED, Orientation::NORMAL, geometry, None, Some(lens));
        tool.set_preset(AspectPreset::Square);
        assert!(inside(&tool));
        let square = tool.crop_rect();

        tool.set_lens_corrections(0.0, false);
        tool.end_straighten();
        assert!(!tool.geometry().profile_corrections);
        assert!(inside(&tool));
        assert_eq!(tool.preset(), AspectPreset::Square, "the preset stays");
        assert!((ratio(tool.crop_rect()) - 1.0).abs() < 1e-6);
        assert_eq!(tool.straighten_degrees(), 2.0);

        tool.set_lens_corrections(60.0, false);
        assert!(inside(&tool));
        assert_eq!(tool.geometry().distortion, 60.0);
        let off = tool.crop_rect();
        tool.set_lens_corrections(0.0, false);
        tool.end_straighten();
        let back = tool.crop_rect();
        assert!(back.width() >= off.width());
        assert!(
            (back.width() - square.width()).abs() > 1.0,
            "the toggle shrank the crop: {back:?} vs {square:?}"
        );
        tool.set_lens_corrections(30.0, false);
        tool.set_lens_corrections(0.0, false);
        tool.end_straighten();
        let again = tool.crop_rect();
        assert!(
            (again.width() - back.width()).abs() < 1e-6
                && (again.center().0 - back.center().0).abs() < 1e-6,
            "{again:?} vs {back:?}"
        );
        // Out-of-range values are clamped, non-finite ones ignored.
        tool.set_lens_corrections(f32::NAN, true);
        assert!(!tool.geometry().profile_corrections);
        tool.set_lens_corrections(-250.0, true);
        tool.end_straighten();
        assert_eq!(tool.geometry().distortion, -Geometry::MAX_WARP);
        assert!(inside(&tool));
        assert!(tool.geometry().is_valid());
    }

    /// Reset Geometry (#169) in the tool returns to a never-framed photo's
    /// geometry, keeping the turn and flip, and shows the default crop.
    #[test]
    fn reset_geometry_keeps_only_the_orientation() {
        let edited = Geometry {
            crop: Some(CropRect::new(0.1, 0.1, 0.5, 0.5)),
            straighten_degrees: 4.0,
            perspective_vertical: -30.0,
            perspective_horizontal: 12.0,
            distortion: 20.0,
            profile_corrections: false,
            ..Geometry::default()
        };
        let mut tool = CropTool::new(STORED, Orientation::NORMAL, edited, None);
        tool.rotate(true);
        tool.flip();
        tool.reset_geometry();
        assert_eq!(
            tool.geometry(),
            Geometry {
                quarter_turns: 1,
                flip_horizontal: true,
                ..Geometry::default()
            }
        );
        assert_eq!(tool.preset(), AspectPreset::Original);
        assert_eq!(tool.framing().output_size(), (4000, 6000));
        assert!(tool.is_changed());
    }

    /// As Shot (#177) is the camera's framing: its in-camera crop's ratio,
    /// else the frame's. A named in-camera ratio still reads as itself.
    #[test]
    fn as_shot_takes_the_in_camera_crops_ratio() {
        let mut level = tool();
        level.set_preset(AspectPreset::Square);
        level.set_preset(AspectPreset::AsShot);
        assert!((ratio(level.crop_rect()) - 1.5).abs() < 1e-9);

        // A 5:4 in-camera crop of a 3:2 frame.
        let five_four = LevelRect::new(500, 0, 5500, 4000);
        let mut tool = CropTool::new(
            STORED,
            Orientation::NORMAL,
            Geometry::default(),
            Some(five_four),
        );
        assert_eq!(tool.preset(), AspectPreset::FourFive, "named first");
        tool.set_preset(AspectPreset::Original);
        assert!((ratio(tool.crop_rect()) - 1.5).abs() < 1e-9);
        tool.set_preset(AspectPreset::AsShot);
        assert!((ratio(tool.crop_rect()) - 1.25).abs() < 1e-9);
        assert!(inside(&tool));
        assert_eq!(
            AspectPreset::from_label("As Shot"),
            Some(AspectPreset::AsShot)
        );

        // An unnamed in-camera ratio reads as As Shot.
        let odd = LevelRect::new(0, 0, 6000, 2900);
        let tool = CropTool::new(STORED, Orientation::NORMAL, Geometry::default(), Some(odd));
        assert_eq!(tool.preset(), AspectPreset::AsShot);
    }

    /// The lock (#177) keeps the crop and holds its ratio: the built-in
    /// or saved one it has, else its own; unlocked, a drag changes it.
    #[test]
    fn locking_keeps_the_crop_and_holds_its_ratio() {
        let mut tool = tool();
        assert!(tool.is_locked(), "Original");
        tool.unlock();
        assert!(!tool.is_locked());
        tool.lock(&[]);
        assert_eq!(tool.preset(), AspectPreset::Original);

        // A free drag to an odd ratio, then the lock keeps it.
        tool.unlock();
        let rect = tool.crop_rect();
        tool.begin_drag((rect.x1, rect.y1), 1.0);
        tool.drag_to((rect.x1 - 1000.0, rect.y1 - 200.0));
        tool.end_drag();
        let free = tool.crop_rect();
        let odd = ratio(free);
        assert!((odd - 5000.0 / 3800.0).abs() < 1e-6, "{odd}");
        tool.lock(&[]);
        assert_eq!(tool.crop_rect(), free, "the crop stays");
        assert_eq!(tool.preset().label(), "1.32:1");
        assert!(!tool.is_portrait());
        tool.begin_drag((free.x1, free.y1), 1.0);
        tool.drag_to((free.x1 - 500.0, free.y1));
        tool.end_drag();
        assert!((ratio(tool.crop_rect()) - 1.32).abs() < 1e-3);
        assert!(inside(&tool));

        // A saved ratio it has is chosen over its own.
        let saved = [custom("4:3.04")];
        tool.unlock();
        tool.set_rect(free);
        tool.lock(&saved);
        assert_eq!(tool.preset(), AspectPreset::Custom(saved[0]));
    }
}
