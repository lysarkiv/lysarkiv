//! Nondestructive framing: crop, straighten, quarter turns and flip (#61).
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
#[derive(Clone, Copy, Debug, Default, PartialEq)]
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
}

impl Geometry {
    pub const MAX_STRAIGHTEN: f32 = 45.0;

    /// Whether the values are in range: a valid crop, a finite angle within
    /// the limit and fewer than four quarter turns.
    pub fn is_valid(&self) -> bool {
        self.crop.is_none_or(|crop| crop.is_valid())
            && self.straighten_degrees.is_finite()
            && self.straighten_degrees.abs() <= Self::MAX_STRAIGHTEN
            && self.quarter_turns < 4
    }

    /// Whether this is the as-shot framing.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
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
    }

    /// Turns the photo 90° counter-clockwise on screen.
    pub fn rotate_counter_clockwise(&mut self) {
        self.quarter_turns = if self.flip_horizontal {
            (self.quarter_turns + 1) % 4
        } else {
            (self.quarter_turns + 3) % 4
        };
        self.crop = self.crop.map(CropRect::rotated_counter_clockwise);
    }

    /// Mirrors the photo left to right on screen. The straighten angle is
    /// mirrored too, so the same content stays level.
    pub fn flip(&mut self) {
        self.flip_horizontal = !self.flip_horizontal;
        self.crop = self.crop.map(CropRect::flipped_horizontal);
        self.straighten_degrees = -self.straighten_degrees + 0.0;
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
    }
}
