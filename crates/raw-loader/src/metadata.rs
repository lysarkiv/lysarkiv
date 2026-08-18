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
    pub source: PathBuf,
}
