//! Validated, nonzero image dimensions.

use crate::error::DomainError;

/// A validated nonzero width/height pair.
///
/// Dimensions can only be constructed through [`Dimensions::new`], so every
/// value of this type is guaranteed nonzero for the lifetime of the program.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Dimensions {
    width: u32,
    height: u32,
}

impl Dimensions {
    /// Validates and constructs dimensions. Fails if either edge is zero.
    pub fn new(width: u32, height: u32) -> Result<Self, DomainError> {
        if width == 0 || height == 0 {
            return Err(DomainError::EmptyDimensions);
        }
        Ok(Self { width, height })
    }

    pub const fn width(self) -> u32 {
        self.width
    }

    pub const fn height(self) -> u32 {
        self.height
    }

    /// The number of pixels covered by these dimensions.
    ///
    /// Fails if `width * height` cannot be represented as a `usize` on the
    /// current platform (relevant for extremely large images on 32-bit
    /// targets).
    pub fn pixel_count(self) -> Result<usize, DomainError> {
        let count = u64::from(self.width) * u64::from(self.height);
        usize::try_from(count).map_err(|_| DomainError::DimensionsTooLarge)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_zero_width_or_height() {
        assert_eq!(Dimensions::new(0, 10), Err(DomainError::EmptyDimensions));
        assert_eq!(Dimensions::new(10, 0), Err(DomainError::EmptyDimensions));
    }

    #[test]
    fn accepts_nonzero_dimensions_and_reports_pixel_count() {
        let dimensions = Dimensions::new(4, 5).expect("valid dimensions");
        assert_eq!(dimensions.width(), 4);
        assert_eq!(dimensions.height(), 5);
        assert_eq!(dimensions.pixel_count(), Ok(20));
    }
}
