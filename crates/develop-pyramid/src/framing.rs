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
//! - **oriented**: the stored frame shown with the EXIF orientation and then
//!   the user's quarter turns and flip ([`Orientation::with_user_transform`]),
//!   `W × H` pixels. A [`CropRect`] is normalised to this frame.
//! - **output**: the cropped, straightened result, `w_c × h_c` pixels. This
//!   is the image the normal Develop view shows and renders produce.
//! - **tool**: the crop tool's view: a `D × D` square, `D = ⌈√(W² + H²)⌉`,
//!   with the oriented frame rotated by the straighten angle about its centre
//!   in the middle. Any angle fits, so the view does not jump while
//!   straightening.
//!
//! The crop in oriented pixels has edges `round(x·W)`, `round((x + w)·W)`
//! (and likewise vertically), at least one pixel wide. With a straighten
//! angle `θ` the image turns clockwise on screen by `θ` about the crop
//! centre `c`: an output point `q` shows the oriented point
//! `c + Rᵀ(q − q_c)`, where `q_c` is the output centre and `R` the clockwise
//! rotation by `θ`. The crop must stay inside the oriented frame; a crop that
//! does not (only possible from hand-written settings) is shrunk about its
//! centre until it does.
//!
//! A future change to the developed frame itself (for example distortion
//! correction, #78) changes `W_s × H_s` or its content placement; settings
//! written before it keep their normalised crop, so such a change needs a
//! process version and a rule mapping old crops to the new frame.

use image_domain::{CropRect, Geometry};

use crate::affine::Affine;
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
        let centre = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
        let degrees = if geometry.straighten_degrees.is_finite() {
            geometry
                .straighten_degrees
                .clamp(-Geometry::MAX_STRAIGHTEN, Geometry::MAX_STRAIGHTEN)
        } else {
            0.0
        };
        let radians = f64::from(degrees).to_radians();
        let mut size = (x1 - x0, y1 - y0);
        if radians != 0.0 {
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

    /// The oriented (whole, unstraightened) frame size.
    pub const fn oriented_size(&self) -> (u32, u32) {
        self.oriented
    }

    /// The crop in effect, normalised to the oriented frame: the user's crop,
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

    /// The crop centre in oriented pixels.
    pub const fn crop_centre(&self) -> (f64, f64) {
        self.centre
    }

    /// The cropped, straightened output size.
    pub const fn output_size(&self) -> (u32, u32) {
        self.output
    }

    /// Whether the output is the whole stored frame, untransformed.
    pub fn is_identity(&self) -> bool {
        self.radians == 0.0 && self.orientation == Orientation::NORMAL && self.output == self.stored
    }

    /// Output pixels → oriented pixels.
    pub fn output_to_oriented(&self) -> Affine {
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

    /// Output pixels → stored pixels: what renders and the compositor sample
    /// with.
    pub fn output_to_stored(&self) -> Affine {
        self.output_to_oriented().then(self.oriented_to_stored())
    }

    /// The stored region the output covers (its bounding box, clipped to the
    /// frame). Only tiles intersecting it are ever developed.
    pub fn stored_bounds(&self) -> RectF {
        self.output_to_stored()
            .map_rect_bounds(RectF::new(
                0.0,
                0.0,
                f64::from(self.output.0),
                f64::from(self.output.1),
            ))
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

    /// Tool pixels → oriented pixels: the oriented frame rotated about its
    /// centre, centred in the tool square.
    pub fn tool_to_oriented(&self) -> Affine {
        tool_to_oriented(self.oriented, self.radians)
    }

    /// Tool pixels → stored pixels.
    pub fn tool_to_stored(&self) -> Affine {
        self.tool_to_oriented().then(self.oriented_to_stored())
    }

    /// The crop as the axis-aligned rectangle the crop tool draws, in tool
    /// pixels.
    pub fn tool_crop_rect(&self) -> RectF {
        let to_tool = self
            .tool_to_oriented()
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

/// The crop tool's square side for an oriented frame: its diagonal, so the
/// frame fits at any angle.
pub(crate) fn tool_side(oriented: (u32, u32)) -> u32 {
    let (w, h) = (f64::from(oriented.0), f64::from(oriented.1));
    (w.hypot(h).ceil() as u32).max(1)
}

pub(crate) fn tool_to_oriented(oriented: (u32, u32), radians: f64) -> Affine {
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
            let stored = (6000.0, 4000.0);
            for point in [(0.0, 0.0), (10.5, 20.25), (3999.0, 0.5)] {
                assert!(close(map.apply(point), exif.to_stored(point, stored)));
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
        let map = framing.output_to_stored();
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
        let to_oriented = framing.tool_to_oriented();
        let frame = to_oriented
            .inverse()
            .expect("invertible")
            .map_rect_bounds(RectF::new(0.0, 0.0, 4000.0, 6000.0));
        assert!(frame.x0 >= 0.0 && frame.y0 >= 0.0 && frame.x1 <= 7212.0 && frame.y1 <= 7212.0);
        // The tool crop rectangle maps onto the output exactly.
        let rect = framing.tool_crop_rect();
        let output_corner = framing.output_to_oriented().apply((0.0, 0.0));
        assert!(close(to_oriented.apply((rect.x0, rect.y0)), output_corner));
        assert!((rect.width() - f64::from(framing.output_size().0)).abs() < 1e-9);
    }
}
