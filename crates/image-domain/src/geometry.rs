//! Nondestructive framing: crop, straighten, quarter turns and flip (#61),
//! and the perspective and distortion correction under them (#121).
//!
//! These are plain values. The coordinate system they live in, and the math
//! that turns them into a rendered frame, are in `develop_pyramid::Framing`.
//!
//! The *oriented frame* is the developed frame (stored orientation) shown
//! with the photo's EXIF orientation and then the user's
//! [`Geometry::quarter_turns`] and [`Geometry::flip_horizontal`]: it is the
//! whole photo as it appears on screen before straightening. A
//! [`CropRect`] is normalised to that frame (`0..=1` on both axes, origin top
//! left), and describes the crop as it would be with a straighten angle of
//! zero. A non-zero angle rotates the image under the crop about the crop's
//! centre (clockwise on screen for a positive angle); the crop itself stays
//! upright in the output.
//!
//! Perspective (Vertical, Horizontal) and Distortion warp the oriented frame
//! into a *corrected canvas* of the same size ([`crate::Warp`]); the crop is
//! normalised to that canvas, so at zero warp it is the oriented frame.
//! From process 7 the lens's own distortion profile (#92,
//! [`crate::LensDistortion`]) is part of the same warp while
//! [`Geometry::profile_corrections`] is on.

/// A rectangle normalised to the oriented frame: `x` and `width` are
/// fractions of its width, `y` and `height` of its height.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CropRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl CropRect {
    /// The whole oriented frame.
    pub const FULL: Self = Self::new(0.0, 0.0, 1.0, 1.0);
    /// The smallest normalised side a crop may have.
    pub const MIN_SIDE: f32 = 1e-4;

    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Finite, at least [`Self::MIN_SIDE`] on each side, and inside the
    /// frame (with a little tolerance for rounding).
    pub fn is_valid(&self) -> bool {
        const SLACK: f32 = 1e-5;
        [self.x, self.y, self.width, self.height]
            .iter()
            .all(|value| value.is_finite())
            && self.width >= Self::MIN_SIDE
            && self.height >= Self::MIN_SIDE
            && self.x >= -SLACK
            && self.y >= -SLACK
            && self.x + self.width <= 1.0 + SLACK
            && self.y + self.height <= 1.0 + SLACK
    }

    /// Clamps into the frame keeping as much of the rectangle as possible.
    /// Returns `None` for non-finite values.
    pub fn clamped(self) -> Option<Self> {
        if ![self.x, self.y, self.width, self.height]
            .iter()
            .all(|value| value.is_finite())
        {
            return None;
        }
        let width = self.width.clamp(Self::MIN_SIDE, 1.0);
        let height = self.height.clamp(Self::MIN_SIDE, 1.0);
        Some(Self::new(
            self.x.clamp(0.0, 1.0 - width) + 0.0,
            self.y.clamp(0.0, 1.0 - height) + 0.0,
            width,
            height,
        ))
    }

    /// The same region after the oriented frame turns 90° clockwise.
    pub fn rotated_clockwise(self) -> Self {
        Self::new(1.0 - self.y - self.height, self.x, self.height, self.width)
    }

    /// The same region after the oriented frame turns 90° counter-clockwise.
    pub fn rotated_counter_clockwise(self) -> Self {
        Self::new(self.y, 1.0 - self.x - self.width, self.height, self.width)
    }

    /// The same region after the oriented frame is mirrored left to right.
    pub fn flipped_horizontal(self) -> Self {
        Self::new(1.0 - self.x - self.width, self.y, self.width, self.height)
    }
}

/// The photo's framing on top of its EXIF orientation.
///
/// The default is the as-shot framing: no user turn or flip, no
/// straightening, and `crop: None`, which means the *default crop*: the
/// camera's in-camera aspect crop when the file records one (for example a
/// Fujifilm 1:1 setting), otherwise the whole frame. An explicit
/// `Some(CropRect::FULL)` is a user's choice of the whole frame and ignores
/// the in-camera crop.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default)
)]
pub struct Geometry {
    pub crop: Option<CropRect>,
    /// Straighten angle in degrees, clockwise on screen, within
    /// ±[`Self::MAX_STRAIGHTEN`].
    pub straighten_degrees: f32,
    /// Clockwise quarter turns applied after the EXIF orientation, `0..4`.
    pub quarter_turns: u8,
    /// Mirror left to right, applied after the quarter turns.
    pub flip_horizontal: bool,
    /// Vertical perspective, `−100..=100`: below zero widens the top
    /// (converging verticals of a camera tilted up).
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "is_zero"))]
    pub perspective_vertical: f32,
    /// Horizontal perspective, `−100..=100`: above zero widens the right.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "is_zero"))]
    pub perspective_horizontal: f32,
    /// Manual lens distortion, `−100..=100`: above zero corrects barrel
    /// distortion, below zero pincushion.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "is_zero"))]
    pub distortion: f32,
    /// Whether the lens's own distortion profile, where the photo's process
    /// and file have one, corrects the frame (#92): Develop ▸ Lens ▸ Enable
    /// profile corrections. On by default; stored only while off.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "is_true"))]
    pub profile_corrections: bool,
}

#[cfg(feature = "serde")]
fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

#[cfg(feature = "serde")]
fn is_true(value: &bool) -> bool {
    *value
}

impl Default for Geometry {
    fn default() -> Self {
        Self::AS_SHOT
    }
}

impl Geometry {
    pub const MAX_STRAIGHTEN: f32 = 45.0;
    /// The range of the perspective and distortion sliders, `±` this.
    pub const MAX_WARP: f32 = 100.0;

    /// The as-shot framing (a `const` [`Default`]).
    pub const AS_SHOT: Self = Self {
        crop: None,
        straighten_degrees: 0.0,
        quarter_turns: 0,
        flip_horizontal: false,
        perspective_vertical: 0.0,
        perspective_horizontal: 0.0,
        distortion: 0.0,
        profile_corrections: true,
    };

    /// Whether the values are in range: a valid crop, a finite angle within
    /// the limit, fewer than four quarter turns and finite warp sliders in
    /// range.
    pub fn is_valid(&self) -> bool {
        self.crop.is_none_or(|crop| crop.is_valid())
            && self.straighten_degrees.is_finite()
            && self.straighten_degrees.abs() <= Self::MAX_STRAIGHTEN
            && self.quarter_turns < 4
            && self
                .warp_sliders()
                .iter()
                .all(|value| value.is_finite() && value.abs() <= Self::MAX_WARP)
    }

    /// Vertical, horizontal and distortion.
    pub const fn warp_sliders(&self) -> [f32; 3] {
        [
            self.perspective_vertical,
            self.perspective_horizontal,
            self.distortion,
        ]
    }

    /// Whether perspective or distortion correct the frame.
    pub fn is_warped(&self) -> bool {
        self.warp_sliders() != [0.0; 3]
    }

    /// The correction of an oriented frame of `oriented` pixels: canvas
    /// pixels → oriented pixels; `None` without perspective or distortion.
    pub fn warp(&self, oriented: (u32, u32)) -> Option<crate::Warp> {
        self.warp_with_lens(oriented, None)
    }

    /// [`Self::warp`] on top of the lens's own distortion `lens` (#92),
    /// which applies while [`Self::profile_corrections`] is on. The caller
    /// passes `lens` only where the photo's process corrects it
    /// ([`crate::ProcessVersion::corrects_lens_distortion`]) and its file
    /// has a usable profile.
    pub fn warp_with_lens(
        &self,
        oriented: (u32, u32),
        lens: Option<&crate::LensDistortion>,
    ) -> Option<crate::Warp> {
        crate::Warp::corrected(
            oriented,
            crate::Tilt::from_sliders(self.perspective_vertical, self.perspective_horizontal),
            [crate::radial_k1(self.distortion), 0.0, 0.0],
            self.lens(lens),
        )
    }

    /// `lens` while [`Self::profile_corrections`] is on, else `None`.
    pub fn lens<'a>(
        &self,
        lens: Option<&'a crate::LensDistortion>,
    ) -> Option<&'a crate::LensDistortion> {
        lens.filter(|_| self.profile_corrections)
    }

    /// Whether this is the as-shot framing.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Reset Geometry (#169): the as-shot framing (the default crop, level,
    /// no perspective or manual distortion, the lens profile on) keeping
    /// only this geometry's quarter turns and flip.
    pub const fn reset_keeping_orientation(&self) -> Self {
        Self {
            quarter_turns: self.quarter_turns,
            flip_horizontal: self.flip_horizontal,
            ..Self::AS_SHOT
        }
    }

    /// Turns the photo 90° clockwise on screen, taking the crop along.
    pub fn rotate_clockwise(&mut self) {
        // The user turn is `flip · turns`; turning the result clockwise is
        // `R · F · Rᵏ = F · Rᵏ⁻¹` while flipped.
        self.quarter_turns = if self.flip_horizontal {
            (self.quarter_turns + 3) % 4
        } else {
            (self.quarter_turns + 1) % 4
        };
        self.crop = self.crop.map(CropRect::rotated_clockwise);
        // The old top is now the right side.
        (self.perspective_vertical, self.perspective_horizontal) = (
            self.perspective_horizontal,
            -self.perspective_vertical + 0.0,
        );
    }

    /// Turns the photo 90° counter-clockwise on screen.
    pub fn rotate_counter_clockwise(&mut self) {
        self.quarter_turns = if self.flip_horizontal {
            (self.quarter_turns + 1) % 4
        } else {
            (self.quarter_turns + 3) % 4
        };
        self.crop = self.crop.map(CropRect::rotated_counter_clockwise);
        (self.perspective_vertical, self.perspective_horizontal) = (
            -self.perspective_horizontal + 0.0,
            self.perspective_vertical,
        );
    }

    /// Mirrors the photo left to right on screen. The straighten angle and
    /// horizontal perspective are mirrored too, so the same content stays
    /// level and upright.
    pub fn flip(&mut self) {
        self.flip_horizontal = !self.flip_horizontal;
        self.crop = self.crop.map(CropRect::flipped_horizontal);
        self.straighten_degrees = -self.straighten_degrees + 0.0;
        self.perspective_horizontal = -self.perspective_horizontal + 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: CropRect, b: CropRect) -> bool {
        [
            (a.x, b.x),
            (a.y, b.y),
            (a.width, b.width),
            (a.height, b.height),
        ]
        .iter()
        .all(|(a, b)| (a - b).abs() < 1e-6)
    }

    #[test]
    fn four_turns_and_two_flips_are_the_identity() {
        let crop = CropRect::new(0.1, 0.2, 0.3, 0.5);
        let mut geometry = Geometry {
            crop: Some(crop),
            straighten_degrees: 3.5,
            perspective_vertical: -20.0,
            perspective_horizontal: 7.0,
            distortion: 12.0,
            ..Geometry::default()
        };
        let start = geometry;
        for _ in 0..4 {
            geometry.rotate_clockwise();
        }
        assert_eq!(geometry.quarter_turns, 0);
        assert!(close(geometry.crop.unwrap(), crop));
        geometry.flip();
        assert_eq!(geometry.straighten_degrees, -3.5);
        geometry.flip();
        assert_eq!(geometry.straighten_degrees, start.straighten_degrees);
        assert!(close(geometry.crop.unwrap(), crop));
        geometry.rotate_clockwise();
        geometry.rotate_counter_clockwise();
        assert_eq!(geometry.quarter_turns, 0);
        assert!(close(geometry.crop.unwrap(), crop));
        assert_eq!(geometry.warp_sliders(), start.warp_sliders());
        geometry.rotate_clockwise();
        assert_eq!(
            (
                geometry.perspective_vertical,
                geometry.perspective_horizontal
            ),
            (7.0, 20.0)
        );
        geometry.flip();
        assert_eq!(geometry.perspective_horizontal, -20.0);
        assert_eq!(geometry.distortion, 12.0);
    }

    #[test]
    fn a_clockwise_turn_moves_the_top_left_corner_to_the_top_right() {
        let turned = CropRect::new(0.0, 0.0, 0.25, 0.5).rotated_clockwise();
        assert!(close(turned, CropRect::new(0.5, 0.0, 0.5, 0.25)));
        let flipped = CropRect::new(0.0, 0.0, 0.25, 0.5).flipped_horizontal();
        assert!(close(flipped, CropRect::new(0.75, 0.0, 0.25, 0.5)));
    }

    #[test]
    fn turning_while_flipped_still_turns_clockwise_on_screen() {
        let mut geometry = Geometry::default();
        geometry.flip();
        geometry.rotate_clockwise();
        assert_eq!(
            (geometry.quarter_turns, geometry.flip_horizontal),
            (3, true)
        );
    }

    #[test]
    fn validity_and_clamping() {
        assert!(Geometry::default().is_valid());
        assert!(CropRect::FULL.is_valid());
        assert!(!CropRect::new(0.5, 0.0, 0.6, 1.0).is_valid());
        assert!(!CropRect::new(0.0, 0.0, 0.0, 1.0).is_valid());
        assert!(!CropRect::new(f32::NAN, 0.0, 0.5, 1.0).is_valid());
        let clamped = CropRect::new(0.7, -0.2, 0.6, 2.0).clamped().unwrap();
        assert!(close(clamped, CropRect::new(0.4, 0.0, 0.6, 1.0)));
        assert!(clamped.is_valid());
        assert_eq!(CropRect::new(f32::NAN, 0.0, 1.0, 1.0).clamped(), None);
        let tilted = Geometry {
            straighten_degrees: 46.0,
            ..Geometry::default()
        };
        assert!(!tilted.is_valid());
        let keystone = Geometry {
            perspective_vertical: -100.0,
            distortion: 100.0,
            ..Geometry::default()
        };
        assert!(keystone.is_valid() && keystone.is_warped());
        assert!(keystone.warp((6000, 4000)).is_some());
        assert!(Geometry::default().warp((6000, 4000)).is_none());
        for invalid in [101.0, f32::NAN] {
            let geometry = Geometry {
                perspective_horizontal: invalid,
                ..Geometry::default()
            };
            assert!(!geometry.is_valid());
        }
        assert_eq!(Geometry::AS_SHOT, Geometry::default());
    }
}
