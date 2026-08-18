//! Exposure adjustment and the edit parameters applied to a frame.

use crate::error::DomainError;

/// A finite exposure adjustment, bounded to -5 through +5 EV.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExposureEv(f32);

impl ExposureEv {
    pub const MIN: f32 = -5.0;
    pub const MAX: f32 = 5.0;

    /// Validates and constructs an exposure value. Fails if `stops` is NaN,
    /// infinite, or outside [`Self::MIN`]..=[`Self::MAX`].
    pub fn new(stops: f32) -> Result<Self, DomainError> {
        if !stops.is_finite() || !(Self::MIN..=Self::MAX).contains(&stops) {
            return Err(DomainError::InvalidExposure);
        }
        Ok(Self(stops))
    }

    pub const fn stops(self) -> f32 {
        self.0
    }

    /// The linear-light multiplier implied by this exposure value
    /// (`2^stops`).
    pub fn scale(self) -> f32 {
        2.0_f32.powf(self.0)
    }
}

/// The edit parameters applied when rendering a frame.
///
/// This is deliberately small: it is the seam other crates extend as more
/// edit controls are introduced, without image-domain depending on them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditParameters {
    pub exposure: ExposureEv,
}

impl EditParameters {
    pub const fn new(exposure: ExposureEv) -> Self {
        Self { exposure }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_bounds_inclusive() {
        assert!(ExposureEv::new(-5.0).is_ok());
        assert!(ExposureEv::new(5.0).is_ok());
        assert!(ExposureEv::new(0.0).is_ok());
    }

    #[test]
    fn rejects_out_of_range_and_non_finite() {
        assert_eq!(ExposureEv::new(5.01), Err(DomainError::InvalidExposure));
        assert_eq!(ExposureEv::new(-5.01), Err(DomainError::InvalidExposure));
        assert_eq!(ExposureEv::new(f32::NAN), Err(DomainError::InvalidExposure));
        assert_eq!(
            ExposureEv::new(f32::INFINITY),
            Err(DomainError::InvalidExposure)
        );
    }

    #[test]
    fn scale_doubles_per_stop() {
        let exposure = ExposureEv::new(1.0).expect("valid exposure");
        assert!((exposure.scale() - 2.0).abs() < f32::EPSILON);
        let neutral = ExposureEv::new(0.0).expect("valid exposure");
        assert!((neutral.scale() - 1.0).abs() < f32::EPSILON);
    }
}
