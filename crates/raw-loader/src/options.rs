//! The process-dependent choices of as-shot development.

use image_domain::ProcessVersion;

use crate::dynamic_range::DynamicRangeCompensation;
use crate::highlights::HighlightMode;
use crate::lens::{DistortionCorrection, VignettingCorrection};
use crate::xtrans::XTransDemosaic;

/// Every choice of as-shot development that a [`ProcessVersion`] pins.
///
/// Use [`Self::for_process`] to develop a photo exactly as its stored process
/// defines; the fields allow experiments with other combinations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DevelopOptions {
    pub highlights: HighlightMode,
    pub xtrans_demosaic: XTransDemosaic,
    pub vignetting: VignettingCorrection,
    /// Not a develop choice: the develop is the same either way. It rides
    /// here so a [`crate::MosaicSource`] opened for a process reports the
    /// lens warp its framing applies ([`crate::MosaicSource::lens_distortion`]).
    pub distortion: DistortionCorrection,
    /// The as-shot dynamic range's baseline exposure (#174).
    pub dynamic_range: DynamicRangeCompensation,
}

impl DevelopOptions {
    /// The options of [`ProcessVersion::LATEST`].
    pub const LATEST: Self = Self::for_process(ProcessVersion::LATEST);

    /// The development a photo's process version defines.
    pub const fn for_process(process: ProcessVersion) -> Self {
        Self {
            highlights: HighlightMode::for_process(process),
            xtrans_demosaic: XTransDemosaic::for_process(process),
            vignetting: VignettingCorrection::for_process(process),
            distortion: DistortionCorrection::for_process(process),
            dynamic_range: DynamicRangeCompensation::for_process(process),
        }
    }

    /// The latest options with `highlights` instead of the latest highlight
    /// handling.
    pub const fn with_highlights(highlights: HighlightMode) -> Self {
        Self {
            highlights,
            xtrans_demosaic: XTransDemosaic::LATEST,
            vignetting: VignettingCorrection::LATEST,
            distortion: DistortionCorrection::LATEST,
            dynamic_range: DynamicRangeCompensation::LATEST,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_matches_the_latest_process_and_the_default() {
        assert_eq!(
            DevelopOptions::LATEST,
            DevelopOptions::for_process(ProcessVersion::LATEST)
        );
        assert_eq!(DevelopOptions::LATEST, DevelopOptions::default());
    }

    #[test]
    fn process_four_develops_like_process_three() {
        // Process 4 changes only the final display pass (the base tone curve).
        assert_eq!(
            DevelopOptions::for_process(ProcessVersion::V4),
            DevelopOptions::for_process(ProcessVersion::V3)
        );
    }

    #[test]
    fn process_eight_adds_only_dynamic_range_compensation() {
        let eight = DevelopOptions::for_process(ProcessVersion::V8);
        assert_eq!(eight.dynamic_range, DynamicRangeCompensation::AsShot);
        assert_eq!(
            DevelopOptions {
                dynamic_range: DynamicRangeCompensation::Off,
                ..eight
            },
            DevelopOptions::for_process(ProcessVersion::V7)
        );
    }

    #[test]
    fn process_seven_adds_only_distortion_correction() {
        let seven = DevelopOptions::for_process(ProcessVersion::V7);
        assert_eq!(seven.distortion, DistortionCorrection::Embedded);
        assert_eq!(
            DevelopOptions {
                distortion: DistortionCorrection::Off,
                ..seven
            },
            DevelopOptions::for_process(ProcessVersion::V6)
        );
    }

    #[test]
    fn process_five_adds_only_vignetting_correction() {
        let five = DevelopOptions::for_process(ProcessVersion::V5);
        assert_eq!(five.vignetting, VignettingCorrection::Embedded);
        assert_eq!(
            DevelopOptions {
                vignetting: VignettingCorrection::Off,
                ..five
            },
            DevelopOptions::for_process(ProcessVersion::V4)
        );
    }
}
