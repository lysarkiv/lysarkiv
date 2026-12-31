//! The process-dependent choices of as-shot development.

use image_domain::ProcessVersion;

use crate::chromatic::ChromaticCorrection;
use crate::developer::CameraColour;
use crate::dynamic_range::DynamicRangeCompensation;
use crate::gain_map::GainTableMapping;
use crate::highlights::HighlightMode;
use crate::jxl::JpegXlDecoding;
use crate::lens::{DistortionCorrection, VignettingCorrection};
use crate::metadata::MakerNoteIso;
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
    /// Lateral chromatic aberration correction of the mosaic (#167). A
    /// photo with Profile corrections off develops with
    /// [`ChromaticCorrection::Off`] whatever its process.
    pub chromatic: ChromaticCorrection,
    /// A LinearRaw DNG's `ProfileGainTableMap` (#284).
    pub gain_table_map: GainTableMapping,
    /// How a JPEG XL compressed LinearRaw DNG's samples decode (#290).
    pub jpeg_xl: JpegXlDecoding,
    /// Not a develop choice either: whether a CRW's CIFF ISO stands in for
    /// the EXIF ISO it lacks (#288). It rides here so a
    /// [`crate::MosaicSource`] opened for a process reports the ISO its
    /// spatial stage denoises by.
    pub maker_note_iso: MakerNoteIso,
    /// How camera RGB becomes working RGB without a camera profile: one
    /// fixed matrix, or the two-illuminant model that follows the white
    /// balance (process 19).
    pub camera_colour: CameraColour,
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
            chromatic: ChromaticCorrection::for_process(process),
            gain_table_map: GainTableMapping::for_process(process),
            jpeg_xl: JpegXlDecoding::for_process(process),
            maker_note_iso: MakerNoteIso::for_process(process),
            camera_colour: CameraColour::for_process(process),
        }
    }

    /// The development of a photo under `process` with its Develop ▸ Lens ▸
    /// Profile corrections on or off: off develops without the lateral
    /// chromatic aberration correction (#167). The distortion profile, the
    /// other correction the setting gates, is applied in framing, not here.
    pub const fn for_photo(process: ProcessVersion, profile_corrections: bool) -> Self {
        let options = Self::for_process(process);
        if profile_corrections {
            options
        } else {
            Self {
                chromatic: ChromaticCorrection::Off,
                ..options
            }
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
            chromatic: ChromaticCorrection::LATEST,
            gain_table_map: GainTableMapping::LATEST,
            jpeg_xl: JpegXlDecoding::LATEST,
            maker_note_iso: MakerNoteIso::LATEST,
            camera_colour: CameraColour::LATEST,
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
    fn process_twelve_adds_only_chromatic_aberration_correction() {
        let twelve = DevelopOptions::for_process(ProcessVersion::V12);
        assert_eq!(twelve.chromatic, ChromaticCorrection::Embedded);
        assert_eq!(
            DevelopOptions {
                chromatic: ChromaticCorrection::Off,
                ..twelve
            },
            DevelopOptions::for_process(ProcessVersion::V11)
        );
        for process in ProcessVersion::ALL {
            if process < ProcessVersion::V12 {
                assert_eq!(
                    DevelopOptions::for_process(process).chromatic,
                    ChromaticCorrection::Off
                );
            }
        }
    }

    #[test]
    fn process_thirteen_changes_only_the_highlight_reconstruction() {
        let thirteen = DevelopOptions::for_process(ProcessVersion::V13);
        assert_eq!(thirteen.highlights, HighlightMode::ReconstructHue);
        assert_eq!(
            DevelopOptions {
                highlights: HighlightMode::Reconstruct,
                ..thirteen
            },
            DevelopOptions::for_process(ProcessVersion::V12)
        );
    }

    #[test]
    fn process_fourteen_adds_only_the_gain_table_map() {
        let fourteen = DevelopOptions::for_process(ProcessVersion::V14);
        assert_eq!(fourteen.gain_table_map, GainTableMapping::Embedded);
        assert_eq!(
            DevelopOptions {
                gain_table_map: GainTableMapping::Off,
                ..fourteen
            },
            DevelopOptions::for_process(ProcessVersion::V13)
        );
        for process in ProcessVersion::ALL {
            if process < ProcessVersion::V14 {
                assert_eq!(
                    DevelopOptions::for_process(process).gain_table_map,
                    GainTableMapping::Off
                );
            }
        }
    }

    #[test]
    fn process_fifteen_changes_only_the_jpeg_xl_decoding() {
        let fifteen = DevelopOptions::for_process(ProcessVersion::V15);
        assert_eq!(fifteen.jpeg_xl, JpegXlDecoding::Linear);
        assert_eq!(
            DevelopOptions {
                jpeg_xl: JpegXlDecoding::ToneMapped,
                ..fifteen
            },
            DevelopOptions::for_process(ProcessVersion::V14)
        );
        for process in ProcessVersion::ALL {
            if process < ProcessVersion::V15 {
                assert_eq!(
                    DevelopOptions::for_process(process).jpeg_xl,
                    JpegXlDecoding::ToneMapped
                );
            }
        }
    }

    #[test]
    fn process_sixteen_changes_only_the_maker_note_iso() {
        let sixteen = DevelopOptions::for_process(ProcessVersion::V16);
        assert_eq!(sixteen.maker_note_iso, MakerNoteIso::Fallback);
        assert_eq!(
            DevelopOptions {
                maker_note_iso: MakerNoteIso::Ignored,
                ..sixteen
            },
            DevelopOptions::for_process(ProcessVersion::V15)
        );
        for process in ProcessVersion::ALL {
            if process < ProcessVersion::V16 {
                assert_eq!(
                    DevelopOptions::for_process(process).maker_note_iso,
                    MakerNoteIso::Ignored
                );
            }
        }
    }

    #[test]
    fn process_nineteen_changes_only_the_camera_colour() {
        let nineteen = DevelopOptions::for_process(ProcessVersion::V19);
        assert_eq!(nineteen.camera_colour, CameraColour::DualIlluminant);
        assert_eq!(
            DevelopOptions {
                camera_colour: CameraColour::SingleMatrix,
                ..nineteen
            },
            DevelopOptions::for_process(ProcessVersion::V18)
        );
        for process in ProcessVersion::ALL {
            if process < ProcessVersion::V19 {
                assert_eq!(
                    DevelopOptions::for_process(process).camera_colour,
                    CameraColour::SingleMatrix
                );
            }
        }
    }

    #[test]
    fn profile_corrections_off_drops_only_the_chromatic_correction() {
        for process in ProcessVersion::ALL {
            assert_eq!(
                DevelopOptions::for_photo(process, true),
                DevelopOptions::for_process(process)
            );
            assert_eq!(
                DevelopOptions::for_photo(process, false),
                DevelopOptions {
                    chromatic: ChromaticCorrection::Off,
                    ..DevelopOptions::for_process(process)
                }
            );
        }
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
