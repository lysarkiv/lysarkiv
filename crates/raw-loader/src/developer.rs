//! As-shot RAW development into the project's bounded working-space image.

use std::fmt;

use rawler::imgop::develop::{Intermediate, ProcessingStep, RawDevelop};

use image_domain::{Dimensions, DomainError, WorkingLinearRgb};

use crate::decoder::CameraRaw;

/// Develops a decoded [`CameraRaw`] into a [`WorkingLinearRgb`] using the
/// camera's as-shot white balance.
#[derive(Clone, Copy, Debug, Default)]
pub struct RawDeveloper;

impl RawDeveloper {
    /// Develops `camera` at its as-shot white balance.
    ///
    /// This runs rawler's Rescale, Demosaic, CropActiveArea, WhiteBalance
    /// (using the as-shot coefficients already captured on the decoded
    /// frame), Calibrate, and CropDefault steps, with no exposure applied.
    ///
    /// The returned image is nonetheless a *bounded* scene-linear working
    /// image: its channels are clamped to `0.0..=1.0`. This preserves the
    /// exact deterministic checksum established by the `raw-color` spike,
    /// which built its reference `WorkingLinearRgb` and then applied a 0 EV
    /// exposure adjustment (a clamp with no scaling change). Full,
    /// unclamped HDR scene-linear development is not provided by this
    /// function; a future exposure/tone slice can introduce it separately
    /// if unbounded values are needed upstream of display clamping.
    pub fn develop_as_shot(&self, camera: &CameraRaw) -> Result<WorkingLinearRgb, DevelopError> {
        let develop = RawDevelop {
            steps: vec![
                ProcessingStep::Rescale,
                ProcessingStep::Demosaic,
                ProcessingStep::CropActiveArea,
                ProcessingStep::WhiteBalance,
                ProcessingStep::Calibrate,
                ProcessingStep::CropDefault,
            ],
        };
        let intermediate = develop
            .develop_intermediate(&camera.raw)
            .map_err(|message| DevelopError::Development(message.to_string()))?;
        let Intermediate::ThreeColor(image) = intermediate else {
            return Err(DevelopError::UnsupportedComponents);
        };
        let dimensions = Dimensions::new(
            u32::try_from(image.width).map_err(|_| DomainError::DimensionsTooLarge)?,
            u32::try_from(image.height).map_err(|_| DomainError::DimensionsTooLarge)?,
        )?;
        let bounded_pixels: Vec<[f32; 3]> = image
            .into_inner()
            .into_iter()
            .map(|pixel| pixel.map(|channel| channel.clamp(0.0, 1.0)))
            .collect();
        WorkingLinearRgb::new(dimensions, bounded_pixels).map_err(DevelopError::InvalidDomain)
    }
}

/// A failure while developing a decoded RAW frame.
#[derive(Debug)]
pub enum DevelopError {
    /// The underlying rawler development pipeline failed.
    Development(String),
    /// The development pipeline did not produce three-color RGB output.
    UnsupportedComponents,
    /// The developed frame did not satisfy this crate's domain invariants.
    InvalidDomain(DomainError),
}

impl fmt::Display for DevelopError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Development(message) => write!(formatter, "RAW development failed: {message}"),
            Self::UnsupportedComponents => {
                write!(formatter, "RAW development did not produce three-color RGB")
            }
            Self::InvalidDomain(source) => write!(formatter, "invalid working image: {source}"),
        }
    }
}

impl std::error::Error for DevelopError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidDomain(source) => Some(source),
            _ => None,
        }
    }
}

impl From<DomainError> for DevelopError {
    fn from(source: DomainError) -> Self {
        Self::InvalidDomain(source)
    }
}
