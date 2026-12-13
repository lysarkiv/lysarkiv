//! Project-owned camera metadata captured at decode time.

use std::path::PathBuf;
use std::sync::Arc;

use image_domain::{Dimensions, ProcessVersion, ProfileRef, ProfileStage};

use crate::dynamic_range::AsShotDynamicRange;
use crate::gain_map::GainTableMap;
use crate::lens::EmbeddedLensData;
use crate::region::PixelRect;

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
    /// The capture ISO from EXIF (`ISOSpeedRatings`, else `ISOSpeed`, else
    /// `RecommendedExposureIndex`), or `None` when the file records none.
    /// Process 6 scales chroma noise reduction with it. A source opened for
    /// process 16 or later takes [`Self::maker_note_iso`] when EXIF has none
    /// ([`MakerNoteIso::Fallback`], #288).
    pub iso: Option<u32>,
    /// The ISO the maker's own records give for a file whose EXIF records
    /// none: a Canon CRW's CIFF `ShotInfo` (#287), which Info and the
    /// catalog show. `None` for every other file.
    pub maker_note_iso: Option<u32>,
    /// The image aspect ratio set in the camera (RAF `RawImageAspectRatio`),
    /// in stored (sensor) orientation. The camera's JPEG is cropped to it;
    /// the developed frame is not. `None` for PEF and for RAF files without
    /// the record. See [`AspectRatio::centred_crop`].
    pub in_camera_aspect: Option<AspectRatio>,
    /// Lens-correction profiles the file records (Fujifilm RAF FujiIFD);
    /// empty for PEF. Process 5 corrects vignetting from them. Boxed, as
    /// most metadata consumers never read it.
    pub embedded_lens: Box<EmbeddedLensData>,
    /// The camera's dynamic range setting (Fujifilm RAF maker notes, #174);
    /// `None` for PEF and for RAF files without readable maker notes.
    /// Process 8 applies its baseline exposure.
    pub dynamic_range: Option<AsShotDynamicRange>,
    /// Fujifilm RAF directory `RawExposureBias`, in EV (#342). Process 18
    /// subtracts it from a measured body baseline instead of adding DR twice.
    pub raw_exposure_bias: Option<f32>,
    /// A LinearRaw DNG's `BaselineExposure` plus `BaselineExposureOffset`,
    /// in EV (#279); `None` for every other file. Applied in every process
    /// (see [`crate::BaselineExposure::from_ev`]).
    pub baseline_exposure: Option<f32>,
    /// A LinearRaw DNG's `ProfileGainTableMap` (Apple ProRAW, #284); `None`
    /// for every other file. Process 14 applies it
    /// ([`crate::GainTableMapping::Embedded`]).
    pub gain_table_map: Option<Arc<GainTableMap>>,
    /// The camera profile a LinearRaw DNG embeds, when it has a
    /// `ProfileToneCurve` (Apple ProRAW, #284): its IFD0 profile tags, with
    /// the file's `AnalogBalance` folded into the colour matrices as the
    /// develop folds it, and without `BaselineExposureOffset` (the develop's
    /// baseline exposure includes it). `None` for every other file. Process
    /// 14 renders with it while no camera profile is chosen.
    pub embedded_profile: Option<ProfileRef>,
    /// The divisor of each side when the stored frame is too large to read
    /// whole (#285): a LinearRaw DNG over `rawler`'s 500 million samples is
    /// read with each sample the mean of a block of this size, and
    /// [`Self::dimensions`] is the reduced size. `None` when read whole.
    pub decode_reduction: Option<u32>,
    /// The photo's identity from its own content (#265): a hash of the
    /// camera, the mosaic's size and samples spread over the decoded mosaic,
    /// before any correction. The same file, or a copy of it, gets the same
    /// fingerprint in every catalog and process; it seeds the film grain.
    pub fingerprint: u64,
    pub source: PathBuf,
}

/// Whether a file's [`CameraMetadata::maker_note_iso`] stands in for the
/// EXIF ISO it lacks, so the spatial stage denoises by it (#288).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MakerNoteIso {
    /// Only the EXIF ISO counts (process 15 and earlier): a CRW is denoised
    /// as base ISO.
    Ignored,
    /// The maker's ISO counts where EXIF has none (process 16).
    #[default]
    Fallback,
}

impl MakerNoteIso {
    /// The choice of [`ProcessVersion::LATEST`].
    pub const LATEST: Self = Self::for_process(ProcessVersion::LATEST);

    /// The choice a photo's process version makes.
    pub const fn for_process(process: ProcessVersion) -> Self {
        if process.denoises_by_maker_note_iso() {
            Self::Fallback
        } else {
            Self::Ignored
        }
    }

    /// The ISO `metadata` is denoised by under this choice.
    pub fn iso(self, metadata: &CameraMetadata) -> Option<u32> {
        match (self, metadata.maker_note_iso) {
            (_, None) => metadata.iso,
            (Self::Fallback, Some(iso)) => Some(iso),
            (Self::Ignored, Some(_)) => None,
        }
    }
}

impl CameraMetadata {
    /// The profile the photo renders with when none is chosen (#284): from
    /// process 14, the one its LinearRaw DNG embeds, bound to its camera
    /// matrix and the white balance `multipliers`; else none.
    pub fn embedded_profile_stage(
        &self,
        process: ProcessVersion,
        camera_to_working: [[f64; 3]; 3],
        multipliers: [f32; 3],
    ) -> Option<ProfileStage> {
        if !process.applies_dng_rendering() {
            return None;
        }
        ProfileStage::bind(self.embedded_profile?, camera_to_working, multipliers)
    }

    /// The grain's seed (#265): the fingerprint folded to 32 bits.
    pub const fn grain_seed(&self) -> u32 {
        (self.fingerprint ^ (self.fingerprint >> 32)) as u32
    }
}

/// An image aspect ratio, `width:height`, as the camera records it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AspectRatio {
    width: u16,
    height: u16,
}

impl AspectRatio {
    /// `None` when either term is zero.
    pub const fn new(width: u16, height: u16) -> Option<Self> {
        if width == 0 || height == 0 {
            None
        } else {
            Some(Self { width, height })
        }
    }

    pub const fn width(self) -> u16 {
        self.width
    }

    pub const fn height(self) -> u16 {
        self.height
    }

    /// The largest rectangle of this ratio centred in a `frame`-sized image,
    /// which is how the camera crops its JPEG from the recorded frame (for
    /// example 1:1 on a GFX 50R's 8256x6192 is 6192x6192 at x = 1032). Sizes
    /// round down and the margins split evenly, with any odd pixel on the
    /// right or bottom, and neither size drops below one pixel. A ratio
    /// equal to the frame's returns the whole frame.
    ///
    /// Callers can apply it as a default non-destructive crop; nothing in
    /// this crate does.
    pub fn centred_crop(self, frame: Dimensions) -> PixelRect {
        let (frame_width, frame_height) = (u64::from(frame.width()), u64::from(frame.height()));
        let (ratio_width, ratio_height) = (u64::from(self.width), u64::from(self.height));
        let (width, height) = if frame_width * ratio_height >= frame_height * ratio_width {
            (frame_height * ratio_width / ratio_height, frame_height)
        } else {
            (frame_width, frame_width * ratio_height / ratio_width)
        };
        // Both sizes are at most the frame's, so they fit in u32; an extreme
        // ratio still keeps one pixel.
        let (width, height) = ((width as u32).max(1), (height as u32).max(1));
        PixelRect::new(
            (frame.width() - width) / 2,
            (frame.height() - height) / 2,
            width,
            height,
        )
    }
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

    #[test]
    fn centred_crops_match_the_cameras_aspect_crops() {
        let gfx = Dimensions::new(8256, 6192).unwrap();
        let x_trans = Dimensions::new(6000, 4000).unwrap();
        let crop = |w, h, frame| AspectRatio::new(w, h).unwrap().centred_crop(frame);
        assert_eq!(crop(1, 1, gfx), PixelRect::new(1032, 0, 6192, 6192));
        assert_eq!(crop(4, 3, gfx), PixelRect::new(0, 0, 8256, 6192));
        assert_eq!(crop(65, 24, gfx), PixelRect::new(0, 1572, 8256, 3048));
        assert_eq!(crop(3, 2, x_trans), PixelRect::new(0, 0, 6000, 4000));
        assert_eq!(crop(16, 9, x_trans), PixelRect::new(0, 312, 6000, 3375));
        assert_eq!(crop(5, 4, x_trans), PixelRect::new(500, 0, 5000, 4000));
        assert_eq!(AspectRatio::new(0, 1), None);
        assert_eq!(AspectRatio::new(1, 0), None);
        let tall = Dimensions::new(1, 65535).unwrap();
        assert_eq!(crop(65535, 1, tall), PixelRect::new(0, 32767, 1, 1));
    }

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
