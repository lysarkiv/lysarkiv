//! Framing: where the developed frame lands in the Develop view and in
//! renders, after EXIF orientation, the user's quarter turns and flip, the
//! crop and the straighten angle (#61).
//!
//! Coordinate spaces, all continuous with the origin at the top-left corner
//! of the top-left pixel:
//!
//! - **stored**: the developed frame as decoded (`raw-loader`'s output
//!   frame, after its RAF crop framing), `W_s × H_s` pixels. Tiles, levels
//!   and the in-camera aspect crop live here.
//! - **as shot**: the stored frame shown with the EXIF orientation only,
//!   before the user's quarter turns and flip. Guided perspective's guides
//!   are kept normalised to it (#136), so turning or flipping the photo
//!   leaves them as they are; [`Framing::as_shot_to_oriented`] and
//!   [`Framing::oriented_to_as_shot`] map them.
//! - **oriented**: the stored frame shown with the EXIF orientation and then
//!   the user's quarter turns and flip ([`Orientation::with_user_transform`]),
//!   `W × H` pixels.
//! - **canvas**: the oriented frame corrected for perspective and lens
//!   distortion (#121), also `W × H` pixels; a canvas point shows the
//!   oriented point [`Warp::to_source`] gives. Without perspective or
//!   distortion it *is* the oriented frame. A [`CropRect`] is normalised to
//!   this frame.
//! - **output**: the cropped, straightened result, `w_c × h_c` pixels. This
//!   is the image the normal Develop view shows and renders produce.
//! - **tool**: the crop tool's view: a `D × D` square, `D = ⌈√(W² + H²)⌉`,
//!   with the canvas rotated by the straighten angle about its centre in the
//!   middle. Any angle fits, so the view does not jump while straightening.
//!
//! The crop in canvas pixels has edges `round(x·W)`, `round((x + w)·W)`
//! (and likewise vertically), at least one pixel wide. With a straighten
//! angle `θ` the image turns clockwise on screen by `θ` about the crop
//! centre `c`: an output point `q` shows the canvas point
//! `c + Rᵀ(q − q_c)`, where `q_c` is the output centre and `R` the clockwise
//! rotation by `θ`. The crop must stay inside the canvas, and, when the
//! canvas is warped, show only points of the oriented frame (*constrain
//! crop*): a crop that does not (after a straighten, perspective or
//! distortion change, or from hand-written settings) is shrunk about its
//! centre until it does, after moving the centre towards the canvas centre
//! if it shows nothing itself. The settings keep the crop as chosen, so
//! taking a correction back restores it.
//!
//! Every consumer samples through [`Framing::output_to_stored`] (or
//! [`Framing::tool_to_stored`]): output → canvas (affine) → oriented (the
//! warp) → stored (affine), one [`SourceMap`].
//!
//! The lens's own distortion (#92, the RAF's embedded profile under process
//! 7, [`Framing::with_lens`]) adds its radial terms to the same [`Warp`]
//! and scales the canvas so the corrected frame just fills it, as the
//! camera's own JPEG does: the canvas is then the *corrected* frame of the
//! design note, between the stored and the oriented frames (the radial
//! terms are centred on the frame and measured in half-diagonals, so they
//! commute with the orientation). Every canvas point still shows the
//! oriented frame, so a profile alone never constrains the crop, and a
//! normalised crop keeps its place in the picture's coordinates; the
//! content under it moves by the correction, which is why it is a process
//! version. The user's own perspective and distortion are settings, not
//! process: at zero they leave the framing exactly as before.

use image_domain::{CropRect, Geometry, LensDistortion, SourceMap, Warp};

use crate::affine::{Affine, map_bounds};
use crate::orientation::Orientation;
use crate::rect::{LevelRect, RectF};

/// The framing of one photo: its geometry resolved against the stored frame
/// size, EXIF orientation and in-camera default crop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Framing {
    stored: (u32, u32),
    orientation: Orientation,
    oriented: (u32, u32),
    geometry: Geometry,
    lens: Option<LensDistortion>,
    warp: Option<Warp>,
    fit_warp: Option<Warp>,
    crop: CropRect,
    centre: (f64, f64),
    output: (u32, u32),
    radians: f64,
}

impl Framing {
    /// Resolves `geometry` for a stored frame of `stored` pixels shown with
    /// the `exif` orientation. `default_crop` is the in-camera aspect crop in
    /// stored pixels, used when `geometry.crop` is `None`.
    pub fn new(
        stored: (u32, u32),
        exif: Orientation,
        geometry: Geometry,
        default_crop: Option<LevelRect>,
    ) -> Self {
        Self::with_lens(stored, exif, geometry, default_crop, None)
    }

    /// [`Self::new`], correcting the lens's own distortion `lens` (#92)
    /// while `geometry.profile_corrections` is on. Pass the source's profile
    /// only under a process that corrects it.
    pub fn with_lens(
        stored: (u32, u32),
        exif: Orientation,
        geometry: Geometry,
        default_crop: Option<LevelRect>,
        lens: Option<LensDistortion>,
    ) -> Self {
        let stored = (stored.0.max(1), stored.1.max(1));
        let orientation =
            exif.with_user_transform(geometry.quarter_turns, geometry.flip_horizontal);
        let oriented = orientation.displayed_size(stored);
        let crop = geometry
            .crop
            .filter(CropRect::is_valid)
            .or_else(|| default_crop.and_then(|rect| normalised_default(rect, stored, orientation)))
            .unwrap_or(CropRect::FULL);
        let (w, h) = (f64::from(oriented.0), f64::from(oriented.1));
        let edges = |start: f32, length: f32, size: f64| {
            let lo = (f64::from(start) * size).round().clamp(0.0, size - 1.0);
            let hi = (f64::from(start + length) * size)
                .round()
                .clamp(lo + 1.0, size);
            (lo, hi)
        };
        let (x0, x1) = edges(crop.x, crop.width, w);
        let (y0, y1) = edges(crop.y, crop.height, h);
        let mut centre = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
        let lens = geometry.lens(lens.as_ref()).copied();
        let warp = geometry.warp_with_lens(oriented, lens.as_ref());
        let fit_warp = warp.filter(|_| geometry.warp(oriented).is_some());
        let degrees = if geometry.straighten_degrees.is_finite() {
            geometry
                .straighten_degrees
                .clamp(-Geometry::MAX_STRAIGHTEN, Geometry::MAX_STRAIGHTEN)
        } else {
            0.0
        };
        let radians = f64::from(degrees).to_radians();
        let mut size = (x1 - x0, y1 - y0);
        if let Some(warp) = &fit_warp {
            let scale;
            (centre, scale) = constrained(warp, (w, h), centre, size, radians);
            size = (size.0 * scale, size.1 * scale);
        } else if radians != 0.0 {
            let scale = fit_scale(centre, size, radians, (w, h));
            if scale < 1.0 {
                size = (size.0 * scale, size.1 * scale);
            }
        }
        let output = (
            (size.0 + 1e-6).floor().max(1.0) as u32,
            (size.1 + 1e-6).floor().max(1.0) as u32,
        );
        Self {
            stored,
            orientation,
            oriented,
            geometry,
            lens,
            warp,
            fit_warp,
            crop,
            centre,
            output,
            radians,
        }
    }

    /// The geometry this framing was built from.
    pub const fn geometry(&self) -> Geometry {
        self.geometry
    }

    pub const fn stored_size(&self) -> (u32, u32) {
        self.stored
    }

    /// EXIF orientation followed by the user's quarter turns and flip.
    pub const fn orientation(&self) -> Orientation {
        self.orientation
    }

    /// The oriented (whole, unstraightened) frame size, also the canvas
    /// size.
    pub const fn oriented_size(&self) -> (u32, u32) {
        self.oriented
    }

    /// The lens distortion profile this framing corrects: `None` without
    /// one, or while profile corrections are off.
    pub const fn lens(&self) -> Option<LensDistortion> {
        self.lens
    }

    /// The perspective and distortion correction, canvas → oriented pixels;
    /// `None` without one.
    pub const fn warp(&self) -> Option<Warp> {
        self.warp
    }

    /// The warp the crop must stay inside: [`Self::warp`] while a manual
    /// correction (perspective or the Distortion slider) warps, `None`
    /// when only the lens profile does, whose fill scale covers the whole
    /// canvas by construction (as the camera's JPEG does), so the crop is
    /// fitted as for an unwarped photo.
    pub const fn fit_warp(&self) -> Option<Warp> {
        self.fit_warp
    }

    /// The crop in effect, normalised to the canvas: the user's crop,
    /// else the in-camera default, else the whole frame.
    pub const fn crop(&self) -> CropRect {
        self.crop
    }

    /// Whether the crop is the default one (no user crop).
    pub const fn is_default_crop(&self) -> bool {
        self.geometry.crop.is_none()
    }

    /// The straighten angle in radians, clockwise on screen.
    pub const fn radians(&self) -> f64 {
        self.radians
    }

    /// The crop centre in canvas pixels.
    pub const fn crop_centre(&self) -> (f64, f64) {
        self.centre
    }

    /// The cropped, straightened output size.
    pub const fn output_size(&self) -> (u32, u32) {
        self.output
    }

    /// Whether the output is the whole stored frame, untransformed.
    pub fn is_identity(&self) -> bool {
        self.radians == 0.0
            && self.warp.is_none()
            && self.orientation == Orientation::NORMAL
            && self.output == self.stored
    }

    /// Output pixels → canvas pixels (the oriented frame when not warped).
    pub fn output_to_canvas(&self) -> Affine {
        let half = (
            f64::from(self.output.0) * 0.5,
            f64::from(self.output.1) * 0.5,
        );
        Affine::translation(-half.0, -half.1)
            .then(Affine::rotation(-self.radians))
            .then(Affine::translation(self.centre.0, self.centre.1))
    }

    /// Oriented pixels → stored pixels.
    pub fn oriented_to_stored(&self) -> Affine {
        self.orientation
            .affine((f64::from(self.stored.0), f64::from(self.stored.1)))
    }

    /// Canvas pixels → stored pixels.
    pub fn canvas_to_stored(&self) -> SourceMap {
        let to_stored = self.oriented_to_stored().coefficients();
        match &self.warp {
            Some(warp) => SourceMap::Warp(warp.then(to_stored)),
            None => SourceMap::Affine(to_stored),
        }
    }

    /// Output pixels → stored pixels: what renders and the compositor sample
    /// with. Affine unless the canvas is warped.
    pub fn output_to_stored(&self) -> SourceMap {
        self.canvas_to_stored()
            .after(self.output_to_canvas().coefficients())
    }

    /// The canvas point that shows the stored pixel `point`, the inverse
    /// of [`Self::canvas_to_stored`], or `None` where no canvas point does
    /// (past a warp's radial fold). Spot removal (#131) draws its spots,
    /// kept in the stored frame, with it.
    pub fn stored_to_canvas(&self, point: (f64, f64)) -> Option<(f64, f64)> {
        let oriented = self.oriented_to_stored().inverse()?.apply(point);
        match &self.warp {
            Some(warp) => warp.to_canvas(oriented),
            None => Some(oriented),
        }
    }

    /// The output point that shows the stored pixel `point`: the inverse of
    /// [`Self::output_to_stored`], or `None` where no output point does.
    pub fn stored_to_output(&self, point: (f64, f64)) -> Option<(f64, f64)> {
        let canvas = self.stored_to_canvas(point)?;
        Some(self.output_to_canvas().inverse()?.apply(canvas))
    }

    /// The stored region the output covers (its bounding box, clipped to the
    /// frame). Only tiles intersecting it are ever developed.
    pub fn stored_bounds(&self) -> RectF {
        map_bounds(
            &self.output_to_stored(),
            RectF::new(0.0, 0.0, f64::from(self.output.0), f64::from(self.output.1)),
        )
        .intersect(RectF::new(
            0.0,
            0.0,
            f64::from(self.stored.0),
            f64::from(self.stored.1),
        ))
    }

    /// The crop tool's square side `D`.
    pub fn tool_size(&self) -> (u32, u32) {
        let side = tool_side(self.oriented);
        (side, side)
    }

    /// Tool pixels → canvas pixels: the canvas rotated about its centre,
    /// centred in the tool square.
    pub fn tool_to_canvas(&self) -> Affine {
        tool_to_canvas(self.oriented, self.radians)
    }

    /// Tool pixels → stored pixels.
    pub fn tool_to_stored(&self) -> SourceMap {
        self.canvas_to_stored()
            .after(self.tool_to_canvas().coefficients())
    }

    /// The crop as the axis-aligned rectangle the crop tool draws, in tool
    /// pixels.
    pub fn tool_crop_rect(&self) -> RectF {
        let to_tool = self
            .tool_to_canvas()
            .inverse()
            .expect("rotations are invertible");
        let centre = to_tool.apply(self.centre);
        let half = (
            f64::from(self.output.0) * 0.5,
            f64::from(self.output.1) * 0.5,
        );
        RectF::new(
            centre.0 - half.0,
            centre.1 - half.1,
            centre.0 + half.0,
            centre.1 + half.1,
        )
    }
}

impl Framing {
    /// The user's quarter turns and flip alone, as an orientation whose
    /// "stored" frame is the as-shot frame and whose displayed frame is the
    /// oriented one.
    pub fn user_orientation(&self) -> Orientation {
        user_orientation(&self.geometry)
    }

    /// Where the oriented frame shows the as-shot point at fractions
    /// `(u, v)` of the as-shot frame, in oriented pixels.
    pub fn as_shot_to_oriented(&self, point: (f64, f64)) -> (f64, f64) {
        as_shot_to_oriented(self.user_orientation(), self.oriented, point)
    }

    /// The as-shot point, in fractions of the as-shot frame, at the
    /// oriented pixel `point`.
    pub fn oriented_to_as_shot(&self, point: (f64, f64)) -> (f64, f64) {
        oriented_to_as_shot(self.user_orientation(), self.oriented, point)
    }
}

pub(crate) fn user_orientation(geometry: &Geometry) -> Orientation {
    Orientation::NORMAL.with_user_transform(geometry.quarter_turns, geometry.flip_horizontal)
}

/// The as-shot frame's size in pixels, for an `oriented` frame turned from
/// it by `user`.
fn as_shot_size(user: Orientation, oriented: (u32, u32)) -> (f64, f64) {
    let (w, h) = (f64::from(oriented.0), f64::from(oriented.1));
    if user.swaps_axes() { (h, w) } else { (w, h) }
}

pub(crate) fn as_shot_to_oriented(
    user: Orientation,
    oriented: (u32, u32),
    (u, v): (f64, f64),
) -> (f64, f64) {
    let size = as_shot_size(user, oriented);
    user.to_displayed((u * size.0, v * size.1), size)
}

pub(crate) fn oriented_to_as_shot(
    user: Orientation,
    oriented: (u32, u32),
    point: (f64, f64),
) -> (f64, f64) {
    let size = as_shot_size(user, oriented);
    let (x, y) = user.to_stored(point, size);
    (x / size.0, y / size.1)
}

/// The crop tool's square side for an oriented frame: its diagonal, so the
/// frame fits at any angle.
pub(crate) fn tool_side(oriented: (u32, u32)) -> u32 {
    let (w, h) = (f64::from(oriented.0), f64::from(oriented.1));
    (w.hypot(h).ceil() as u32).max(1)
}

pub(crate) fn tool_to_canvas(oriented: (u32, u32), radians: f64) -> Affine {
    let half = f64::from(tool_side(oriented)) * 0.5;
    Affine::translation(-half, -half)
        .then(Affine::rotation(-radians))
        .then(Affine::translation(
            f64::from(oriented.0) * 0.5,
            f64::from(oriented.1) * 0.5,
        ))
}

/// The largest scale `≤ 1` at which a `size` rectangle centred at `centre`
/// and turned by `radians` fits inside `[0, frame]`. Its bounding box
/// fitting is equivalent, because the frame is axis-aligned.
pub(crate) fn fit_scale(
    centre: (f64, f64),
    size: (f64, f64),
    radians: f64,
    frame: (f64, f64),
) -> f64 {
    let (sin, cos) = (radians.sin().abs(), radians.cos().abs());
    let ex = (cos * size.0 + sin * size.1) * 0.5;
    let ey = (sin * size.0 + cos * size.1) * 0.5;
    let room = [
        centre.0 / ex,
        (frame.0 - centre.0) / ex,
        centre.1 / ey,
        (frame.1 - centre.1) / ey,
    ];
    room.into_iter().fold(1.0_f64, f64::min).max(0.0)
}

/// Samples per edge when checking a crop outline against a warp.
const OUTLINE_SAMPLES: u32 = 64;
/// How far inside the oriented frame a warped crop's outline must map, as
/// a fraction of the frame's half-diagonal, so the curved edges between
/// samples stay inside too. Relative, so a stand-in's small preview frames
/// exactly like the developed photo.
const WARP_MARGIN: f64 = 2e-4;
/// How far outside the canvas a corner may land, for rounding.
const SLACK: f64 = 1e-6;

/// The corners (in order) of a `size` rectangle centred at `centre` and
/// turned clockwise by `radians`.
pub(crate) fn turned_corners(
    centre: (f64, f64),
    size: (f64, f64),
    radians: f64,
) -> [(f64, f64); 4] {
    let half = (size.0 * 0.5, size.1 * 0.5);
    let to_canvas = Affine::rotation(-radians).then(Affine::translation(centre.0, centre.1));
    to_canvas.map_corners(RectF::new(-half.0, -half.1, half.0, half.1))
}

/// Whether the canvas point `point` shows a point of the oriented frame
/// through `warp`, with `margin` pixels to spare.
fn shows_frame(warp: &Warp, canvas: (f64, f64), point: (f64, f64), margin: f64) -> bool {
    let on_canvas = (-SLACK..=canvas.0 + SLACK).contains(&point.0)
        && (-SLACK..=canvas.1 + SLACK).contains(&point.1);
    on_canvas
        && warp.to_source(point).is_some_and(|(x, y)| {
            x >= margin && y >= margin && x <= canvas.0 - margin && y <= canvas.1 - margin
        })
}

/// Whether the canvas outline `corners` (a convex quadrilateral, in order)
/// lies on the canvas and, through `warp`, shows only the oriented frame
/// (its boundary does, so its inside does: the warp is one-to-one where it
/// is defined).
pub(crate) fn outline_fits(
    warp: Option<&Warp>,
    canvas: (f64, f64),
    corners: [(f64, f64); 4],
) -> bool {
    let Some(warp) = warp else {
        return corners.into_iter().all(|(x, y)| {
            x >= -SLACK && y >= -SLACK && x <= canvas.0 + SLACK && y <= canvas.1 + SLACK
        });
    };
    let margin = WARP_MARGIN * canvas.0.hypot(canvas.1) * 0.5;
    (0..4).all(|edge| {
        let (a, b) = (corners[edge], corners[(edge + 1) % 4]);
        (0..OUTLINE_SAMPLES).all(|step| {
            let t = f64::from(step) / f64::from(OUTLINE_SAMPLES);
            let point = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
            shows_frame(warp, canvas, point, margin)
        })
    })
}

/// The centre and scale of a `size` crop centred at `centre`, turned by
/// `radians`, constrained to what `warp` shows: shrunk about its centre, or,
/// when that would leave less than half the size the crop could have at the
/// canvas centre (a crop over a corner the correction pulled away), first
/// moved the least distance towards the canvas centre that leaves that.
fn constrained(
    warp: &Warp,
    canvas: (f64, f64),
    centre: (f64, f64),
    size: (f64, f64),
    radians: f64,
) -> ((f64, f64), f64) {
    let fit = |centre: (f64, f64)| warped_fit_scale(warp, canvas, centre, size, radians);
    let middle = (canvas.0 * 0.5, canvas.1 * 0.5);
    let wanted = fit(middle) * 0.5;
    let scale = fit(centre);
    if scale >= wanted {
        return (centre, scale);
    }
    let at = |t: f64| {
        (
            centre.0 + (middle.0 - centre.0) * t,
            centre.1 + (middle.1 - centre.1) * t,
        )
    };
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..24 {
        let mid = (lo + hi) * 0.5;
        if fit(at(mid)) >= wanted {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    (at(hi), fit(at(hi)))
}

/// The largest scale `≤ 1` at which a `size` crop centred at `centre` and
/// turned by `radians` fits the canvas and shows only the oriented frame
/// through `warp` (*constrain crop*).
pub(crate) fn warped_fit_scale(
    warp: &Warp,
    canvas: (f64, f64),
    centre: (f64, f64),
    size: (f64, f64),
    radians: f64,
) -> f64 {
    let fits = |scale: f64| {
        let corners = turned_corners(centre, (size.0 * scale, size.1 * scale), radians);
        outline_fits(Some(warp), canvas, corners)
    };
    let upper = fit_scale(centre, size, radians, canvas).min(1.0);
    if fits(upper) {
        return upper;
    }
    let (mut lo, mut hi) = (0.0, upper);
    for _ in 0..40 {
        let mid = (lo + hi) * 0.5;
        if fits(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// The in-camera crop (stored pixels) normalised to the oriented frame.
fn normalised_default(
    rect: LevelRect,
    stored: (u32, u32),
    orientation: Orientation,
) -> Option<CropRect> {
    let size = (f64::from(stored.0), f64::from(stored.1));
    let clipped = RectF::new(
        f64::from(rect.x0),
        f64::from(rect.y0),
        f64::from(rect.x1),
        f64::from(rect.y1),
    )
    .intersect(RectF::new(0.0, 0.0, size.0, size.1));
    if clipped.is_empty() {
        return None;
    }
    let a = orientation.to_displayed((clipped.x0, clipped.y0), size);
    let b = orientation.to_displayed((clipped.x1, clipped.y1), size);
    let displayed = RectF::from_corners(a, b);
    let (w, h) = orientation.displayed_size(stored);
    let (w, h) = (f64::from(w), f64::from(h));
    let crop = CropRect::new(
        (displayed.x0 / w) as f32,
        (displayed.y0 / h) as f32,
        (displayed.width() / w) as f32,
        (displayed.height() / h) as f32,
    );
    crop.clamped()
}

#[cfg(test)]
mod tests {
    use super::*;

    const STORED: (u32, u32) = (6000, 4000);

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
    }

    fn geometry(crop: Option<CropRect>, degrees: f32, turns: u8, flip: bool) -> Geometry {
        Geometry {
            crop,
            straighten_degrees: degrees,
            quarter_turns: turns,
            flip_horizontal: flip,
            ..Geometry::default()
        }
    }

    #[test]
    fn as_shot_framing_is_the_oriented_frame() {
        for value in 1..=8 {
            let exif = Orientation::from_exif(value);
            let framing = Framing::new(STORED, exif, Geometry::default(), None);
            assert_eq!(framing.output_size(), exif.displayed_size(STORED));
            assert_eq!(framing.is_identity(), value == 1);
            let map = framing.output_to_stored();
            assert!(!map.is_warped());
            let stored = (6000.0, 4000.0);
            for point in [(0.0, 0.0), (10.5, 20.25), (3999.0, 0.5)] {
                assert!(close(
                    map.apply_or_outside(point),
                    exif.to_stored(point, stored)
                ));
            }
            assert_eq!(
                framing.stored_bounds(),
                RectF::new(0.0, 0.0, 6000.0, 4000.0)
            );
        }
    }

    /// A crop's corners land on the same stored pixels however the photo is
    /// oriented, turned or flipped, and the normalised crop round-trips
    /// through the oriented frame.
    #[test]
    fn crops_round_trip_through_all_orientations_and_user_transforms() {
        let crop = CropRect::new(0.25, 0.1, 0.5, 0.3);
        for value in 1..=8 {
            let exif = Orientation::from_exif(value);
            let base = Framing::new(STORED, exif, geometry(Some(crop), 0.0, 0, false), None);
            let expected = base.stored_bounds();
            // The crop in oriented pixels, mapped to stored pixels, is an
            // exact rectangle of the expected size.
            let (w, h) = base.oriented_size();
            assert_eq!(
                base.output_size(),
                (
                    (0.5 * f64::from(w)).round() as u32,
                    (0.3 * f64::from(h)).round() as u32
                )
            );
            let mut user = geometry(Some(crop), 0.0, 0, false);
            for step in 0..8 {
                if step == 4 {
                    user.flip();
                } else {
                    user.rotate_clockwise();
                }
                let framing = Framing::new(STORED, exif, user, None);
                let bounds = framing.stored_bounds();
                assert!(
                    close((bounds.x0, bounds.y0), (expected.x0, expected.y0))
                        && close((bounds.x1, bounds.y1), (expected.x1, expected.y1)),
                    "exif {value} step {step}: {bounds:?} vs {expected:?}"
                );
                // Normalised → oriented pixels → stored → oriented → normalised.
                let to_oriented = framing.oriented_to_stored().inverse().expect("invertible");
                let corners = to_oriented.map_rect_bounds(bounds);
                let (w, h) = framing.oriented_size();
                let back = framing.crop();
                assert!((corners.x0 / f64::from(w) - f64::from(back.x)).abs() < 1e-6);
                assert!((corners.y0 / f64::from(h) - f64::from(back.y)).abs() < 1e-6);
                assert!((corners.width() / f64::from(w) - f64::from(back.width)).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn the_in_camera_crop_applies_only_without_a_user_crop() {
        // A 1:1 in-camera crop of a 4:3 GFX frame.
        let stored = (8256, 6192);
        let square = LevelRect::new(1032, 0, 7224, 6192);
        for value in 1..=8 {
            let exif = Orientation::from_exif(value);
            let default = Framing::new(stored, exif, Geometry::default(), Some(square));
            assert!(default.is_default_crop());
            assert_eq!(default.output_size(), (6192, 6192));
            assert_eq!(
                default.stored_bounds(),
                RectF::new(1032.0, 0.0, 7224.0, 6192.0)
            );
            // Turning the photo keeps the in-camera crop on the same pixels.
            let turned = Framing::new(stored, exif, geometry(None, 0.0, 1, true), Some(square));
            assert_eq!(turned.stored_bounds(), default.stored_bounds());

            // A user crop, including an explicit whole frame, replaces it.
            let full = Framing::new(
                stored,
                exif,
                geometry(Some(CropRect::FULL), 0.0, 0, false),
                Some(square),
            );
            assert!(!full.is_default_crop());
            assert_eq!(full.output_size(), exif.displayed_size(stored));
        }
        // Without an in-camera crop the default is the whole frame.
        let plain = Framing::new(stored, Orientation::NORMAL, Geometry::default(), None);
        assert_eq!(plain.output_size(), stored);
        assert_eq!(plain.crop(), CropRect::FULL);
    }

    #[test]
    fn straightening_rotates_about_the_crop_centre_and_stays_inside() {
        let framing = Framing::new(
            STORED,
            Orientation::NORMAL,
            geometry(Some(CropRect::FULL), 10.0, 0, false),
            None,
        );
        // The whole frame shrinks so its turned corners stay inside.
        let (cw, ch) = framing.output_size();
        assert!(cw < 6000 && ch < 4000);
        assert!(((f64::from(cw) / f64::from(ch)) - 1.5).abs() < 1e-3);
        let map = Affine(framing.output_to_stored().affine().expect("affine"));
        let corners = map.map_corners(RectF::new(0.0, 0.0, f64::from(cw), f64::from(ch)));
        for (x, y) in corners {
            assert!((-1e-6..=6000.0 + 1e-6).contains(&x), "{x}");
            assert!((-1e-6..=4000.0 + 1e-6).contains(&y), "{y}");
        }
        // The output centre is the crop centre.
        assert!(close(
            map.apply((f64::from(cw) * 0.5, f64::from(ch) * 0.5)),
            (3000.0, 2000.0)
        ));
        // A positive angle turns the image clockwise: the output's level top
        // edge runs up to the right in the source.
        let left = map.apply((0.0, 0.0));
        let right = map.apply((f64::from(cw), 0.0));
        assert!(right.1 < left.1);
        // A small central crop does not shrink.
        let small = Framing::new(
            STORED,
            Orientation::NORMAL,
            geometry(Some(CropRect::new(0.4, 0.4, 0.2, 0.2)), 30.0, 0, false),
            None,
        );
        assert_eq!(small.output_size(), (1200, 800));
    }

    #[test]
    fn the_tool_view_contains_the_turned_frame_and_the_crop() {
        let framing = Framing::new(
            STORED,
            Orientation::from_exif(6),
            geometry(Some(CropRect::new(0.1, 0.2, 0.5, 0.5)), -7.5, 0, false),
            None,
        );
        let (d, _) = framing.tool_size();
        assert_eq!(d, 7212);
        let to_oriented = framing.tool_to_canvas();
        let frame = to_oriented
            .inverse()
            .expect("invertible")
            .map_rect_bounds(RectF::new(0.0, 0.0, 4000.0, 6000.0));
        assert!(frame.x0 >= 0.0 && frame.y0 >= 0.0 && frame.x1 <= 7212.0 && frame.y1 <= 7212.0);
        // The tool crop rectangle maps onto the output exactly.
        let rect = framing.tool_crop_rect();
        let output_corner = framing.output_to_canvas().apply((0.0, 0.0));
        assert!(close(to_oriented.apply((rect.x0, rect.y0)), output_corner));
        assert!((rect.width() - f64::from(framing.output_size().0)).abs() < 1e-9);
    }

    fn warped(crop: Option<CropRect>, vertical: f32, horizontal: f32, distortion: f32) -> Geometry {
        Geometry {
            crop,
            perspective_vertical: vertical,
            perspective_horizontal: horizontal,
            distortion,
            ..Geometry::default()
        }
    }

    /// Every output pixel of `framing` shows a point of the stored frame.
    fn shows_only_the_frame(framing: &Framing) -> bool {
        let map = framing.output_to_stored();
        let (w, h) = framing.output_size();
        let (sw, sh) = framing.stored_size();
        let steps = 48;
        (0..=steps).all(|j| {
            (0..=steps).all(|i| {
                let point = (
                    f64::from(w) * f64::from(i) / f64::from(steps),
                    f64::from(h) * f64::from(j) / f64::from(steps),
                );
                map.apply(point).is_some_and(|(x, y)| {
                    (-1e-6..=f64::from(sw) + 1e-6).contains(&x)
                        && (-1e-6..=f64::from(sh) + 1e-6).contains(&y)
                })
            })
        })
    }

    #[test]
    fn zero_warp_keeps_the_affine_framing() {
        let plain = geometry(Some(CropRect::new(0.1, 0.2, 0.5, 0.5)), 4.0, 1, true);
        let framing = Framing::new(STORED, Orientation::from_exif(8), plain, None);
        assert!(framing.warp().is_none());
        assert!(!framing.output_to_stored().is_warped());
        assert!(!framing.tool_to_stored().is_warped());
    }

    /// Constrain crop: a keystone or distortion correction shrinks the crop
    /// about its centre, keeping its proportions, until every output pixel
    /// shows the frame; the output centre still shows the crop centre.
    #[test]
    fn a_warp_shrinks_the_crop_to_the_corrected_frame() {
        for (exif, vertical, horizontal, distortion) in [
            (1, -60.0, 0.0, 0.0),
            (1, 0.0, 45.0, 0.0),
            (6, -100.0, 100.0, 0.0),
            (3, 0.0, 0.0, -100.0),
            (8, 30.0, -20.0, 60.0),
        ] {
            let exif = Orientation::from_exif(exif);
            let framing = Framing::new(
                STORED,
                exif,
                warped(None, vertical, horizontal, distortion),
                None,
            );
            assert!(framing.warp().is_some());
            let (w, h) = framing.output_size();
            let (ow, oh) = framing.oriented_size();
            assert!(w < ow && h < oh, "{w}x{h}");
            assert!(w > ow / 4 && h > oh / 4, "{w}x{h}");
            let ratio = f64::from(w) / f64::from(h);
            let frame_ratio = f64::from(ow) / f64::from(oh);
            assert!(
                (ratio - frame_ratio).abs() < 2e-3,
                "{ratio} vs {frame_ratio}"
            );
            assert!(shows_only_the_frame(&framing));
            // Snug: a slightly larger crop would show outside the frame.
            let warp = framing.warp().expect("warp");
            let canvas = (f64::from(ow), f64::from(oh));
            let larger = turned_corners(
                framing.crop_centre(),
                (f64::from(w) * 1.02, f64::from(h) * 1.02),
                0.0,
            );
            assert!(!outline_fits(Some(&warp), canvas, larger));
        }
        // Correcting barrel distortion pulls the corners inwards: the whole
        // canvas still shows the frame.
        let barrel = Framing::new(
            STORED,
            Orientation::NORMAL,
            warped(None, 0.0, 0.0, 80.0),
            None,
        );
        assert_eq!(barrel.output_size(), STORED);
        assert!(barrel.stored_bounds().width() < 6000.0);
    }

    /// A crop chosen at zero warp survives a correction and its removal: the
    /// settings keep it, so taking the sliders back restores the framing
    /// exactly, with no drift and no permanent shrink.
    #[test]
    fn a_crop_survives_warping_and_unwarping() {
        let crop = CropRect::new(0.1, 0.2, 0.5, 0.5);
        for exif in [1, 6] {
            let exif = Orientation::from_exif(exif);
            let base = geometry(Some(crop), 3.0, 0, false);
            let before = Framing::new(STORED, exif, base, None);
            let mut edited = base;
            for (vertical, horizontal, distortion) in [
                (-80.0, 0.0, 0.0),
                (-80.0, 35.0, 0.0),
                (-80.0, 35.0, 70.0),
                (0.0, 0.0, 0.0),
            ] {
                edited.perspective_vertical = vertical;
                edited.perspective_horizontal = horizontal;
                edited.distortion = distortion;
                let framing = Framing::new(STORED, exif, edited, None);
                assert_eq!(framing.crop(), crop);
                if edited.is_warped() {
                    assert!(shows_only_the_frame(&framing));
                }
            }
            assert_eq!(Framing::new(STORED, exif, edited, None), before);
        }
    }

    /// A crop whose centre shows nothing (a bottom corner when Vertical
    /// widens the top) moves towards the middle instead of collapsing.
    #[test]
    fn a_crop_outside_the_corrected_frame_moves_inwards() {
        let corner = Framing::new(
            STORED,
            Orientation::NORMAL,
            warped(Some(CropRect::new(0.0, 0.9, 0.1, 0.1)), -100.0, 0.0, 0.0),
            None,
        );
        let (w, h) = corner.output_size();
        assert!(w >= 300 && h >= 200, "{w}x{h}");
        assert!(shows_only_the_frame(&corner));
        let centre = corner.crop_centre();
        assert!(centre.0 > 300.0 && centre.1 < 3800.0, "{centre:?}");
        // The top corner shows the frame as it is.
        let top = Framing::new(
            STORED,
            Orientation::NORMAL,
            warped(Some(CropRect::new(0.0, 0.0, 0.1, 0.1)), -100.0, 0.0, 0.0),
            None,
        );
        assert_eq!(top.crop_centre(), (300.0, 200.0));
    }

    /// Turning or mirroring a warped photo turns its framing with it: the
    /// output shows the same stored region.
    #[test]
    fn a_warped_framing_turns_and_flips_with_the_photo() {
        let mut user = warped(Some(CropRect::new(0.2, 0.1, 0.6, 0.7)), -40.0, 25.0, 30.0);
        user.straighten_degrees = 2.0;
        let base = Framing::new(STORED, Orientation::NORMAL, user, None);
        let expected = base.stored_bounds();
        let centre = base
            .output_to_stored()
            .apply_or_outside(half(base.output_size()));
        for step in 0..8 {
            if step == 4 {
                user.flip();
            } else {
                user.rotate_clockwise();
            }
            let framing = Framing::new(STORED, Orientation::NORMAL, user, None);
            let bounds = framing.stored_bounds();
            let near = |a: f64, b: f64| (a - b).abs() < 2.0;
            assert!(
                near(bounds.x0, expected.x0)
                    && near(bounds.y0, expected.y0)
                    && near(bounds.x1, expected.x1)
                    && near(bounds.y1, expected.y1),
                "step {step}: {bounds:?} vs {expected:?}"
            );
            let turned = framing
                .output_to_stored()
                .apply_or_outside(half(framing.output_size()));
            assert!(near(turned.0, centre.0) && near(turned.1, centre.1));
        }
    }

    fn half((w, h): (u32, u32)) -> (f64, f64) {
        (f64::from(w) * 0.5, f64::from(h) * 0.5)
    }

    /// Guides kept as shot (#136) land on the same stored pixel whatever
    /// the quarter turns and flip, under every EXIF orientation, and the
    /// crop tool maps them the same way.
    #[test]
    fn as_shot_points_follow_the_photo_through_turns_and_flips() {
        for value in 1..=8 {
            let exif = Orientation::from_exif(value);
            let shown = exif.displayed_size(STORED);
            let shown = (f64::from(shown.0), f64::from(shown.1));
            let stored = (f64::from(STORED.0), f64::from(STORED.1));
            for (u, v) in [(0.25, 0.9), (0.69, 0.1), (0.0, 1.0)] {
                let target = exif.to_stored((u * shown.0, v * shown.1), stored);
                for turns in 0..4 {
                    for flip in [false, true] {
                        let geometry = geometry(None, 0.0, turns, flip);
                        let framing = Framing::new(STORED, exif, geometry, None);
                        let oriented = framing.as_shot_to_oriented((u, v));
                        let at = framing.orientation().to_stored(oriented, stored);
                        assert!(close(at, target), "{value} {turns} {flip}: {at:?}");
                        assert!(close(framing.oriented_to_as_shot(oriented), (u, v)));
                        let tool = crate::CropTool::new(STORED, exif, geometry, None);
                        assert!(close(tool.as_shot_to_oriented((u, v)), oriented));
                        assert!(close(tool.oriented_to_as_shot(oriented), (u, v)));
                        assert_eq!(tool.turns_axes(), turns % 2 == 1);
                    }
                }
            }
        }
    }

    #[test]
    fn stored_points_round_trip_through_the_output() {
        for geometry in [
            geometry(None, 0.0, 0, false),
            geometry(Some(CropRect::new(0.1, 0.2, 0.7, 0.6)), 7.0, 1, true),
            warped(None, -30.0, 20.0, 15.0),
        ] {
            for exif in [1, 6] {
                let orientation = Orientation::from_exif(exif);
                let framing = Framing::new(STORED, orientation, geometry, None);
                let (w, h) = framing.output_size();
                let map = framing.output_to_stored();
                for point in [(0.3, 0.4), (0.5, 0.5), (0.8, 0.7)] {
                    let output = (point.0 * f64::from(w), point.1 * f64::from(h));
                    let stored = map.apply(output).expect("inside");
                    let back = framing.stored_to_output(stored).expect("shown");
                    assert!(
                        (back.0 - output.0).abs() < 1e-6 && (back.1 - output.1).abs() < 1e-6,
                        "{geometry:?} {orientation:?}: {output:?} -> {stored:?} -> {back:?}"
                    );
                }
            }
        }
    }

    /// The GFX 50R fixture's barrel profile, fitted, and the X-Pro2's
    /// pincushion.
    fn lenses() -> [LensDistortion; 2] {
        [
            LensDistortion::new(STORED, [-0.0388, -0.0006, 0.0064]).expect("barrel"),
            LensDistortion::new(STORED, [0.0106, 0.002, -0.0029]).expect("pincushion"),
        ]
    }

    /// The profile scales the corrected frame to just fill the canvas, as
    /// the camera's JPEG does: the output stays the whole frame and shows
    /// only the frame, and a user crop keeps its size. Turning profile
    /// corrections off restores the plain framing exactly.
    #[test]
    fn a_lens_profile_fills_the_frame_and_keeps_the_crop() {
        let crop = CropRect::new(0.1, 0.2, 0.5, 0.5);
        for lens in lenses() {
            for exif in [1, 6, 8] {
                let exif = Orientation::from_exif(exif);
                for user in [None, Some(crop)] {
                    let base = geometry(user, 0.0, 0, false);
                    let plain = Framing::new(STORED, exif, base, None);
                    let framing = Framing::with_lens(STORED, exif, base, None, Some(lens));
                    assert_eq!(framing.lens(), Some(lens));
                    assert!(framing.warp().is_some());
                    // The fill covers the canvas: the crop is not fitted
                    // to the profile.
                    assert_eq!(framing.fit_warp(), None);
                    assert_eq!(framing.output_size(), plain.output_size(), "{exif:?}");
                    assert_eq!(framing.crop(), plain.crop());
                    assert!(shows_only_the_frame(&framing), "{exif:?} {user:?}");
                    let off = Geometry {
                        profile_corrections: false,
                        ..base
                    };
                    let unchanged = Framing::with_lens(STORED, exif, off, None, Some(lens));
                    assert_eq!(unchanged.lens(), None);
                    assert_eq!(unchanged, Framing::new(STORED, exif, off, None));
                }
            }
        }
    }

    /// The correction is centred on the frame and radial, so it commutes
    /// with orientation: correcting the stored frame and then turning it
    /// shows each stored point where turning and then correcting does.
    /// The canvas is the *corrected* frame between stored and oriented.
    #[test]
    fn the_lens_profile_commutes_with_orientation() {
        let size = (f64::from(STORED.0), f64::from(STORED.1));
        for lens in lenses() {
            let upright = Framing::with_lens(
                STORED,
                Orientation::NORMAL,
                Geometry::default(),
                None,
                Some(lens),
            );
            for exif in 2..=8 {
                let orientation = Orientation::from_exif(exif);
                let turned =
                    Framing::with_lens(STORED, orientation, Geometry::default(), None, Some(lens));
                for point in [
                    (10.0, 10.0),
                    (1500.0, 3000.0),
                    (3000.0, 2000.0),
                    (5990.0, 20.0),
                ] {
                    let corrected = upright.stored_to_canvas(point).expect("shown");
                    let expected = orientation.to_displayed(corrected, size);
                    let got = turned.stored_to_canvas(point).expect("shown");
                    assert!(
                        (got.0 - expected.0).abs() < 1e-6 && (got.1 - expected.1).abs() < 1e-6,
                        "exif {exif} {point:?}: {got:?} vs {expected:?}"
                    );
                }
            }
        }
    }

    /// Straighten, perspective and the manual slider constrain the crop on
    /// top of the profile, like without it; stored points (spots) still
    /// round-trip through the output.
    #[test]
    fn manual_corrections_constrain_the_crop_on_top_of_the_profile() {
        for lens in lenses() {
            for edited in [
                geometry(None, 7.0, 1, true),
                warped(None, -30.0, 20.0, 15.0),
                warped(Some(CropRect::new(0.0, 0.0, 0.6, 0.6)), 0.0, 0.0, -40.0),
            ] {
                let exif = Orientation::from_exif(6);
                let framing = Framing::with_lens(STORED, exif, edited, None, Some(lens));
                assert!(shows_only_the_frame(&framing), "{edited:?}");
                // Straightening alone fits the crop as without the profile.
                let plain = Framing::new(STORED, exif, edited, None);
                assert_eq!(framing.fit_warp().is_some(), plain.warp().is_some());
                if plain.warp().is_none() {
                    assert_eq!(framing.output_size(), plain.output_size());
                    assert_eq!(framing.crop_centre(), plain.crop_centre());
                }
                let (w, h) = framing.output_size();
                let map = framing.output_to_stored();
                for point in [(0.3, 0.4), (0.5, 0.5), (0.8, 0.7)] {
                    let output = (point.0 * f64::from(w), point.1 * f64::from(h));
                    let stored = map.apply(output).expect("inside");
                    let back = framing.stored_to_output(stored).expect("shown");
                    assert!(close(back, output), "{output:?} -> {back:?}");
                }
            }
        }
    }
}
