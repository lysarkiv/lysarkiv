//! EXIF display orientation as an exact displayed ↔ stored mapping.

use crate::rect::RectF;

/// How the stored (developed-frame) image is shown: the eight EXIF/TIFF
/// Orientation values (tag 0x0112) as one axis swap followed by flips.
///
/// A displayed continuous coordinate `(x, y)` maps to the stored coordinate
/// by first swapping the axes when [`Self::swaps_axes`], then mirroring the
/// flipped axes inside the stored frame. Pixel centres map to pixel centres,
/// so this agrees pixel for pixel with `raw-loader`'s
/// `ExifOrientation::stored_coordinate` (a test pins every value).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Orientation {
    swap: bool,
    flip_x: bool,
    flip_y: bool,
}

impl Orientation {
    pub const NORMAL: Self = Self::new(false, false, false);

    const fn new(swap: bool, flip_x: bool, flip_y: bool) -> Self {
        Self {
            swap,
            flip_x,
            flip_y,
        }
    }

    /// Interprets an EXIF Orientation value; anything outside 1..=8 is
    /// [`Self::NORMAL`].
    pub const fn from_exif(value: u16) -> Self {
        match value {
            2 => Self::new(false, true, false),
            3 => Self::new(false, true, true),
            4 => Self::new(false, false, true),
            5 => Self::new(true, false, false),
            6 => Self::new(true, false, true),
            7 => Self::new(true, true, true),
            8 => Self::new(true, true, false),
            _ => Self::NORMAL,
        }
    }

    pub const fn exif_value(self) -> u16 {
        match (self.swap, self.flip_x, self.flip_y) {
            (false, false, false) => 1,
            (false, true, false) => 2,
            (false, true, true) => 3,
            (false, false, true) => 4,
            (true, false, false) => 5,
            (true, false, true) => 6,
            (true, true, true) => 7,
            (true, true, false) => 8,
        }
    }

    pub const fn swaps_axes(self) -> bool {
        self.swap
    }

    /// The displayed size of a stored `(width, height)` frame.
    pub const fn displayed_size(self, stored: (u32, u32)) -> (u32, u32) {
        if self.swap {
            (stored.1, stored.0)
        } else {
            stored
        }
    }

    /// Maps a displayed continuous point into the stored frame of size
    /// `stored`.
    pub fn to_stored(self, displayed: (f64, f64), stored: (f64, f64)) -> (f64, f64) {
        let (a, b) = if self.swap {
            (displayed.1, displayed.0)
        } else {
            displayed
        };
        (
            if self.flip_x { stored.0 - a } else { a },
            if self.flip_y { stored.1 - b } else { b },
        )
    }

    /// Maps a stored continuous point to displayed coordinates; the inverse
    /// of [`Self::to_stored`].
    pub fn to_displayed(self, point: (f64, f64), stored: (f64, f64)) -> (f64, f64) {
        let a = if self.flip_x {
            stored.0 - point.0
        } else {
            point.0
        };
        let b = if self.flip_y {
            stored.1 - point.1
        } else {
            point.1
        };
        if self.swap { (b, a) } else { (a, b) }
    }

    /// The stored rectangle covered by a displayed rectangle. Orientations
    /// are axis-aligned, so this is exact.
    pub fn rect_to_stored(self, displayed: RectF, stored: (f64, f64)) -> RectF {
        RectF::from_corners(
            self.to_stored((displayed.x0, displayed.y0), stored),
            self.to_stored((displayed.x1, displayed.y1), stored),
        )
    }

    /// The affine map `stored = [a b; c d] · displayed + [e f]` as
    /// `[a, b, c, d, e, f]`, for shaders.
    pub fn stored_affine(self, stored: (f64, f64)) -> [f64; 6] {
        let (mut a, mut b, mut c, mut d) = if self.swap {
            (0.0, 1.0, 1.0, 0.0)
        } else {
            (1.0, 0.0, 0.0, 1.0)
        };
        let (mut e, mut f) = (0.0, 0.0);
        if self.flip_x {
            a = -a;
            b = -b;
            e = stored.0;
        }
        if self.flip_y {
            c = -c;
            d = -d;
            f = stored.1;
        }
        [a, b, c, d, e, f]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The EXIF definitions, written out independently per value: the stored
    /// pixel shown at displayed pixel `(u, v)`.
    fn exif_stored_pixel(value: u16, u: u32, v: u32, w: u32, h: u32) -> (u32, u32) {
        let (lx, ly) = (w - 1, h - 1);
        match value {
            1 => (u, v),
            2 => (lx - u, v),
            3 => (lx - u, ly - v),
            4 => (u, ly - v),
            5 => (v, u),
            6 => (v, ly - u),
            7 => (lx - v, ly - u),
            8 => (lx - v, u),
            _ => unreachable!(),
        }
    }

    #[test]
    fn every_value_maps_pixel_centres_like_the_exif_definition() {
        let (w, h) = (5_u32, 3_u32);
        for value in 1..=8 {
            let orientation = Orientation::from_exif(value);
            assert_eq!(orientation.exif_value(), value);
            let (dw, dh) = orientation.displayed_size((w, h));
            for v in 0..dh {
                for u in 0..dw {
                    let (sx, sy) =
                        orientation.to_stored((f64::from(u) + 0.5, f64::from(v) + 0.5), (5.0, 3.0));
                    let expected = exif_stored_pixel(value, u, v, w, h);
                    assert_eq!(
                        ((sx - 0.5) as u32, (sy - 0.5) as u32),
                        expected,
                        "orientation {value} at ({u}, {v})"
                    );
                    let back = orientation.to_displayed((sx, sy), (5.0, 3.0));
                    assert_eq!(back, (f64::from(u) + 0.5, f64::from(v) + 0.5));
                    let m = orientation.stored_affine((5.0, 3.0));
                    let (x, y) = (f64::from(u) + 0.5, f64::from(v) + 0.5);
                    assert_eq!(
                        (m[0] * x + m[1] * y + m[4], m[2] * x + m[3] * y + m[5]),
                        (sx, sy)
                    );
                }
            }
        }
        assert_eq!(Orientation::from_exif(0), Orientation::NORMAL);
        assert_eq!(Orientation::from_exif(9), Orientation::NORMAL);
    }

    #[test]
    fn rect_mapping_is_exact_and_axis_aligned() {
        let stored = (40.0, 30.0);
        let rotate = Orientation::from_exif(6);
        assert_eq!(rotate.displayed_size((40, 30)), (30, 40));
        let displayed = RectF::new(0.0, 0.0, 10.0, 20.0);
        // Displayed top-left 10x20 of a 90° clockwise view is the stored
        // bottom-left 20x10.
        assert_eq!(
            rotate.rect_to_stored(displayed, stored),
            RectF::new(0.0, 20.0, 20.0, 30.0)
        );
    }
}
