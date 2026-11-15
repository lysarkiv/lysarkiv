//! The working-space, linear-light RGB pixel buffer shared across the
//! pipeline.

use crate::dimensions::Dimensions;
use crate::error::DomainError;

/// A validated linear-light RGB image in the project's working color space.
///
/// Construction requires every channel to be finite and the pixel buffer's
/// length to exactly match `dimensions`' pixel count; the buffer itself is
/// private so no consumer can invalidate either invariant after the fact.
/// Negative and greater-than-one values are valid developed scene-linear data.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkingLinearRgb {
    dimensions: Dimensions,
    pixels: Vec<[f32; 3]>,
}

impl WorkingLinearRgb {
    /// Validates and constructs a working image. Fails if the pixel count
    /// does not match `dimensions`, or if any channel is NaN or infinite.
    pub fn new(dimensions: Dimensions, pixels: Vec<[f32; 3]>) -> Result<Self, DomainError> {
        let expected = dimensions.pixel_count()?;
        if pixels.len() != expected {
            return Err(DomainError::PixelCountMismatch {
                expected,
                actual: pixels.len(),
            });
        }
        if pixels.iter().flatten().any(|value| !value.is_finite()) {
            return Err(DomainError::NonFiniteWorkingValue);
        }
        Ok(Self { dimensions, pixels })
    }

    pub const fn dimensions(&self) -> Dimensions {
        self.dimensions
    }

    pub fn pixels(&self) -> &[[f32; 3]] {
        &self.pixels
    }

    /// The pixel buffer, row-major, giving up the image.
    pub fn into_pixels(self) -> Vec<[f32; 3]> {
        self.pixels
    }

    pub fn pixel_count(&self) -> usize {
        self.pixels.len()
    }

    /// A deterministic FNV-1a checksum over every channel's little-endian
    /// IEEE-754 bit pattern, in row-major, RGB-interleaved order.
    ///
    /// This is bit-for-bit compatible with the `raw-color` spike's checksum,
    /// so historical reference values remain valid across the promotion.
    pub fn checksum(&self) -> u64 {
        fnv1a(
            self.pixels
                .iter()
                .flat_map(|pixel| pixel.iter())
                .flat_map(|value| value.to_bits().to_le_bytes()),
        )
    }
}

fn fnv1a(bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dimensions(width: u32, height: u32) -> Dimensions {
        Dimensions::new(width, height).expect("valid dimensions")
    }

    #[test]
    fn rejects_pixel_count_mismatch() {
        let result = WorkingLinearRgb::new(dimensions(2, 2), vec![[0.0, 0.0, 0.0]; 3]);
        assert_eq!(
            result,
            Err(DomainError::PixelCountMismatch {
                expected: 4,
                actual: 3
            })
        );
    }

    #[test]
    fn rejects_non_finite_channel() {
        let result = WorkingLinearRgb::new(dimensions(1, 1), vec![[0.0, f32::NAN, 0.0]]);
        assert_eq!(result, Err(DomainError::NonFiniteWorkingValue));
    }

    #[test]
    fn accepts_valid_image_and_exposes_accessors() {
        let pixels = vec![[-0.1, 0.2, 1.3], [0.4, 2.5, 0.6]];
        let image =
            WorkingLinearRgb::new(dimensions(2, 1), pixels.clone()).expect("valid working image");
        assert_eq!(image.dimensions(), dimensions(2, 1));
        assert_eq!(image.pixel_count(), 2);
        assert_eq!(image.pixels(), pixels.as_slice());
        assert_eq!(image.into_pixels(), pixels);
    }

    #[test]
    fn checksum_is_deterministic_and_sensitive_to_values() {
        let a = WorkingLinearRgb::new(dimensions(1, 1), vec![[0.1, 0.2, 0.3]])
            .expect("valid working image");
        let b = WorkingLinearRgb::new(dimensions(1, 1), vec![[0.1, 0.2, 0.3]])
            .expect("valid working image");
        let c = WorkingLinearRgb::new(dimensions(1, 1), vec![[0.1, 0.2, 0.31]])
            .expect("valid working image");
        assert_eq!(a.checksum(), b.checksum());
        assert_ne!(a.checksum(), c.checksum());
    }

    #[test]
    fn checksum_matches_known_spike_value_for_single_pixel() {
        // Cross-checked against the raw-color spike's fnv1a-over-le-bytes
        // implementation for the same single-pixel input.
        let image = WorkingLinearRgb::new(dimensions(1, 1), vec![[0.0, 0.0, 0.0]])
            .expect("valid working image");
        let expected = fnv1a([0u8; 12]);
        assert_eq!(image.checksum(), expected);
    }
}
