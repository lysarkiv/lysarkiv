//! Validation errors shared by this crate's value types.

use std::fmt;

/// Explicit validation failure for a domain value.
///
/// Every fallible constructor in this crate returns this type instead of
/// panicking, so callers can react to invalid project state (rather than a
/// process abort) even though the values themselves are otherwise immutable
/// once constructed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DomainError {
    /// [`crate::Dimensions`] were constructed with a zero width or height.
    EmptyDimensions,
    /// A dimensions value's pixel count does not fit in `usize` on this
    /// platform.
    DimensionsTooLarge,
    /// A pixel buffer's length does not match the pixel count implied by its
    /// dimensions.
    PixelCountMismatch { expected: usize, actual: usize },
    /// A working-image pixel channel was NaN or infinite.
    NonFiniteWorkingValue,
    /// An exposure value was NaN, infinite, or outside -5..=+5 EV.
    InvalidExposure,
    /// A spot list was too long, or a spot was out of range (#131).
    InvalidSpots,
}

impl fmt::Display for DomainError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyDimensions => write!(formatter, "image dimensions must be nonzero"),
            Self::DimensionsTooLarge => {
                write!(formatter, "image dimensions exceed addressable memory")
            }
            Self::PixelCountMismatch { expected, actual } => write!(
                formatter,
                "pixel count mismatch: expected {expected}, received {actual}"
            ),
            Self::NonFiniteWorkingValue => {
                write!(formatter, "working image contains a non-finite value")
            }
            Self::InvalidExposure => write!(
                formatter,
                "exposure must be finite and within -5 through +5 EV"
            ),
            Self::InvalidSpots => write!(
                formatter,
                "spots must number at most {} and lie within the frame",
                crate::spots::MAX_SPOTS
            ),
        }
    }
}

impl std::error::Error for DomainError {}
