//! Project-owned camera metadata captured at decode time.

use std::path::PathBuf;

use image_domain::Dimensions;

/// Camera and file metadata captured when a RAW file is decoded.
///
/// Every field here is a plain project-owned value: nothing from `rawler`
/// leaks through this type.
#[derive(Clone, Debug, PartialEq)]
pub struct CameraMetadata {
    pub make: String,
    pub model: String,
    pub dimensions: Dimensions,
    pub bits_per_sample: usize,
    pub components_per_pixel: usize,
    pub photometric: String,
    pub black_level: String,
    pub white_level: String,
    pub as_shot_white_balance: [f32; 4],
    /// How the developed frame is meant to be displayed, from the file's
    /// EXIF Orientation tag. The developed frame itself is never rotated.
    pub orientation: ExifOrientation,
    pub source: PathBuf,
}

/// The eight EXIF/TIFF Orientation values (tag 0x0112): how stored pixels map
/// to the displayed image. Missing or invalid tags are [`Self::Normal`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ExifOrientation {
    /// 1: stored as displayed.
    #[default]
    Normal,
    /// 2: mirrored left to right.
    MirrorHorizontal,
    /// 3: rotated 180 degrees.
    Rotate180,
    /// 4: mirrored top to bottom.
    MirrorVertical,
    /// 5: mirrored across the main diagonal.
    Transpose,
    /// 6: display after rotating the stored pixels 90 degrees clockwise.
    Rotate90Cw,
    /// 7: mirrored across the anti-diagonal.
    Transverse,
    /// 8: display after rotating the stored pixels 270 degrees clockwise.
    Rotate270Cw,
}

impl ExifOrientation {
    /// Interprets an EXIF Orientation value; anything outside 1..=8 is
    /// treated as [`Self::Normal`].
    pub const fn from_exif(value: u16) -> Self {
        match value {
            2 => Self::MirrorHorizontal,
            3 => Self::Rotate180,
            4 => Self::MirrorVertical,
            5 => Self::Transpose,
            6 => Self::Rotate90Cw,
            7 => Self::Transverse,
            8 => Self::Rotate270Cw,
            _ => Self::Normal,
        }
    }

    pub const fn exif_value(self) -> u16 {
        match self {
            Self::Normal => 1,
            Self::MirrorHorizontal => 2,
            Self::Rotate180 => 3,
            Self::MirrorVertical => 4,
            Self::Transpose => 5,
            Self::Rotate90Cw => 6,
            Self::Transverse => 7,
            Self::Rotate270Cw => 8,
        }
    }

    /// Whether the displayed image's width is the stored image's height.
    pub const fn swaps_axes(self) -> bool {
        matches!(
            self,
            Self::Transpose | Self::Rotate90Cw | Self::Transverse | Self::Rotate270Cw
        )
    }

    /// The displayed size of a `stored` image.
    pub fn displayed_dimensions(self, stored: Dimensions) -> Dimensions {
        if self.swaps_axes() {
            Dimensions::new(stored.height(), stored.width())
                .expect("swapping valid dimensions stays valid")
        } else {
            stored
        }
    }

    /// The stored pixel shown at displayed pixel `(u, v)` of an image whose
    /// stored size is `stored_width` x `stored_height`. Both coordinates must
    /// be inside the displayed frame.
    pub const fn stored_coordinate(
        self,
        u: u32,
        v: u32,
        stored_width: u32,
        stored_height: u32,
    ) -> (u32, u32) {
        let (last_x, last_y) = (stored_width - 1, stored_height - 1);
        match self {
            Self::Normal => (u, v),
            Self::MirrorHorizontal => (last_x - u, v),
            Self::Rotate180 => (last_x - u, last_y - v),
            Self::MirrorVertical => (u, last_y - v),
            Self::Transpose => (v, u),
            Self::Rotate90Cw => (v, last_y - u),
            Self::Transverse => (last_x - v, last_y - u),
            Self::Rotate270Cw => (last_x - v, u),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [ExifOrientation; 8] = [
        ExifOrientation::Normal,
        ExifOrientation::MirrorHorizontal,
        ExifOrientation::Rotate180,
        ExifOrientation::MirrorVertical,
        ExifOrientation::Transpose,
        ExifOrientation::Rotate90Cw,
        ExifOrientation::Transverse,
        ExifOrientation::Rotate270Cw,
    ];

    #[test]
    fn exif_values_round_trip_and_invalid_values_are_normal() {
        for orientation in ALL {
            assert_eq!(
                ExifOrientation::from_exif(orientation.exif_value()),
                orientation
            );
        }
        assert_eq!(ExifOrientation::from_exif(0), ExifOrientation::Normal);
        assert_eq!(ExifOrientation::from_exif(9), ExifOrientation::Normal);
    }

    #[test]
    fn every_orientation_is_a_bijection_onto_the_stored_frame() {
        let (width, height) = (5_u32, 3_u32);
        for orientation in ALL {
            let displayed = orientation
                .displayed_dimensions(Dimensions::new(width, height).expect("valid dimensions"));
            let mut seen = vec![false; (width * height) as usize];
            for v in 0..displayed.height() {
                for u in 0..displayed.width() {
                    let (x, y) = orientation.stored_coordinate(u, v, width, height);
                    assert!(x < width && y < height, "{orientation:?}");
                    let index = (y * width + x) as usize;
                    assert!(!seen[index], "{orientation:?} repeats ({x}, {y})");
                    seen[index] = true;
                }
            }
        }
    }

    #[test]
    fn rotations_place_the_stored_top_left_where_expected() {
        // A stored 4x2 image: the displayed top-left shows this stored pixel.
        let top_left = |orientation: ExifOrientation| orientation.stored_coordinate(0, 0, 4, 2);
        assert_eq!(top_left(ExifOrientation::Normal), (0, 0));
        // Rotating 90 degrees clockwise brings the stored bottom-left to the top-left.
        assert_eq!(top_left(ExifOrientation::Rotate90Cw), (0, 1));
        // Rotating 270 degrees clockwise brings the stored top-right to the top-left.
        assert_eq!(top_left(ExifOrientation::Rotate270Cw), (3, 0));
        assert_eq!(top_left(ExifOrientation::Rotate180), (3, 1));
    }
}
