//! The processing version that defines how edit values are interpreted.

use std::fmt;

/// Which rendering semantics interpret a photo's edit values.
///
/// The process version is separate from any serialization schema version:
/// the schema says how settings are stored, the process says what the stored
/// numbers *mean* to the pipeline. A pipeline change that would alter the
/// rendered output of an existing edit must add a new variant rather than
/// change an existing one, so earlier edits keep rendering exactly as they
/// did until the user explicitly updates them.
///
/// The enum is intentionally not `#[non_exhaustive]`: pipeline code matches
/// on it without a wildcard arm so that adding a variant fails to compile
/// until every evaluation site has chosen its behavior for the new process.
///
/// Controls added after a process without changing what existing values
/// mean apply identically under every process, and their neutral values are
/// exact no-ops: white balance (#59, As Shot develops as before) and the
/// tone and colour controls (#56, [`crate::ToneAdjustments`], skipped while
/// neutral). Changing the math of such a control for non-neutral values
/// needs a new process like any other change.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ProcessVersion {
    /// Scene-linear `2^EV` exposure followed by the clipped linear-to-sRGB
    /// display transfer, over an as-shot development that leaves clipped
    /// channels unhandled (clipped highlights can turn pink).
    V1,
    /// [`Self::V1`]'s edit and display math over an as-shot development that
    /// reconstructs clipped highlights (`raw_loader::HighlightMode::Reconstruct`).
    V2,
    /// [`Self::V2`] with an edge-directed, residual-interpolation X-Trans
    /// demosaic (`raw_loader::XTransDemosaic::ResidualInterpolation`) in place
    /// of nearest-shell interpolation. Bayer development is unchanged.
    V3,
    /// [`Self::V3`]'s development with the default look (#55): after exposure,
    /// the final pass applies the base tone curve
    /// ([`crate::ToneCurve::BASE_V4`]: a mid-tone lift with contrast, a
    /// highlight shoulder and desaturation towards white) before the sRGB
    /// display encoding.
    V4,
    /// [`Self::V4`] with lens vignetting correction (#78): where the RAW file
    /// embeds a vignetting profile (Fujifilm RAF), the as-shot development
    /// applies its scene-linear radial gain
    /// (`raw_loader::VignettingCorrection::Embedded`). Files without one
    /// develop exactly as under [`Self::V4`].
    V5,
    /// [`Self::V5`] with the default detail (#55): a spatial stage before the
    /// final pass applies light luminance sharpening and edge-aware,
    /// ISO-scaled chroma noise reduction ([`crate::SpatialLook::BASE_V6`]),
    /// with kernels defined in developed-frame pixels and resampled to each
    /// pyramid level.
    V6,
    /// [`Self::V6`] with lens distortion correction (#92): where the RAW
    /// file embeds a distortion profile (Fujifilm RAF), framing warps the
    /// developed frame by it ([`crate::LensDistortion`], part of the same
    /// [`crate::Warp`] as perspective and manual distortion) while the
    /// photo's profile corrections are on. The develop itself is
    /// [`Self::V6`]'s, and files without a profile render exactly as under
    /// [`Self::V6`].
    V7,
    /// [`Self::V7`] with the as-shot dynamic range compensated (#174): where
    /// a Fujifilm RAF records DR 200 % or 400 % (the camera underexposed the
    /// RAW by one or two stops to protect highlights), the as-shot
    /// development applies that baseline exposure with a highlight roll-off
    /// (`raw_loader::DynamicRangeCompensation::AsShot`). DR 100 % files and
    /// files without the setting develop exactly as under [`Self::V7`].
    V8,
    /// [`Self::V8`] with the second Presence model (#172, #152,
    /// [`crate::SpatialLook::BASE_V9`]): Texture's band is gated by the
    /// local variance against the capture's noise (Texture ▸ Threshold),
    /// Clarity compares a locally adaptive (Lee) signal with a base whose
    /// scale is Clarity ▸ Size, and both read the coarse band's mean and
    /// second moment from a half-resolution plane. Without Texture and
    /// Clarity the develop is exactly [`Self::V8`]'s.
    V9,
    /// [`Self::V9`] with manual lens vignetting (#189,
    /// [`crate::LensVignetting`]): Lens ▸ Vignetting's scene-linear radial
    /// gain in the developed frame, before exposure and on top of any
    /// embedded profile's. At an amount of 0 it renders exactly as
    /// [`Self::V9`].
    V10,
    /// [`Self::V10`] with noise-aware default sharpening (#176,
    /// [`crate::SpatialLook::BASE_V11`]): above base ISO, sharpening is
    /// masked by the local contrast against the noise the ISO adds (the
    /// noise model of Texture's gate, per pyramid level), so flat noisy
    /// areas are not sharpened while edges keep it; Masking uses the same
    /// per-level model. At ISO 100 and below, and for files without an ISO,
    /// it renders exactly as [`Self::V10`].
    V11,
    /// [`Self::V11`] with lateral chromatic aberration corrected (#167):
    /// where the RAW file embeds a chromatic aberration profile (Fujifilm
    /// RAF), the as-shot development moves the red and blue mosaic samples
    /// radially onto green's geometry before demosaicing
    /// (`raw_loader::ChromaticCorrection::Embedded`) while the photo's
    /// profile corrections are on. Files without a profile, and photos with
    /// profile corrections off, render exactly as under [`Self::V11`].
    V12,
    /// [`Self::V12`] with hue-preserving highlight reconstruction (#213,
    /// `raw_loader::HighlightMode::ReconstructHue`): a clipped channel is
    /// raised only as far as the pixel's other channels require (never
    /// below both of them, and towards the brightest one only as they clip
    /// too), so a sky whose green clipped before its blue keeps its blue
    /// instead of turning cyan. Pixels with no channel near clipping
    /// develop exactly as under [`Self::V12`].
    V13,
    /// [`Self::V13`] with a LinearRaw DNG's own rendering (#284): where the
    /// file records a `ProfileGainTableMap` (Apple ProRAW), the as-shot
    /// development applies its local gains
    /// (`raw_loader::GainTableMapping::Embedded`), and where it records a
    /// `ProfileToneCurve`, its embedded profile renders the photo while no
    /// camera profile is chosen, its tone curve in place of the base curve.
    /// Every other file, and a JPEG XL compressed frame (decoded
    /// tone-mapped, see [`Self::V15`]), renders exactly as under
    /// [`Self::V13`].
    V14,
    /// [`Self::V14`] with a JPEG XL compressed LinearRaw DNG (Apple ProRAW
    /// from the iPhone 14 Pro on) decoded scene-linear (#290): its XYB
    /// samples are inverted to the frame's linear RGB, without the tone map
    /// to 255 nits the JPEG XL decoder applies for display
    /// (`raw_loader::JpegXlDecoding::Linear`), and the file's gain table map
    /// and embedded profile then apply as [`Self::V14`] applies them to
    /// other LinearRaw DNGs (a lossless JPEG XL frame with a linear header,
    /// whose samples are the same either way, gains only those). Every
    /// other file renders
    /// exactly as under [`Self::V14`].
    V15,
    /// [`Self::V15`] with a Canon CRW denoised by its ISO (#288): the CRW
    /// format records no EXIF, so the ISO its CIFF `ShotInfo` records (read
    /// for Info and the catalog since #287) scales the spatial stage's
    /// chroma noise reduction and noise-aware sharpening as an EXIF ISO
    /// does (`raw_loader::MakerNoteIso::Fallback`). Every other file, and a
    /// CRW at ISO 100 or without the record, renders exactly as under
    /// [`Self::V15`].
    V16,
    /// [`Self::V16`] with the Detail ▸ Noise Reduction controls (#321,
    /// [`crate::NoiseReductionControls`]): Luminance (with its Detail and
    /// Contrast), a joint bilateral pre-pass on log luminance driven by the
    /// ISO noise model, and Colour (with its Detail and Smoothness) setting
    /// the spatial stage's edge-aware chroma noise reduction. At the
    /// defaults (Luminance 0, Colour 25) it renders exactly as under
    /// [`Self::V16`]; earlier processes keep their automatic chroma noise
    /// reduction and ignore the controls.
    V17,
    /// [`Self::V17`] with Fujifilm's combined `RawExposureBias` (#342):
    /// calibrated bodies compensate high-ISO underexposure, DR and extended
    /// low ISO relative to their normal-ISO baseline. Other bodies retain DR.
    V18,
    /// [`Self::V18`] with the camera's colour following the white balance
    /// and colour that keeps its sign: a raw without a camera profile maps
    /// camera RGB to working RGB through both of its colour matrices
    /// (daylight and tungsten), blended for the white balance's temperature
    /// as the DNG specification does (for a DNG, its own matrices with its
    /// `AnalogBalance` and `CameraCalibration` folded in, and a DNG 1.6
    /// third calibration weighted in as the DNG SDK does); the film input,
    /// the tone controls, Calibration, the Colour Mixer and Black & White carry colours outside
    /// the working gamut instead of cutting their negative channels to 0;
    /// a camera profile's own tone curve keeps colours above its range and
    /// outside ProPhoto instead of clipping them
    /// ([`crate::ProfileStage::tone_signed`]); and a photo without film is brought into the output space by a soft
    /// gamut compression instead of a per-channel clip.
    V19,
}

impl ProcessVersion {
    /// The process applied to new photos and to a full reset.
    pub const LATEST: Self = Self::V19;
    /// Every supported process, oldest first.
    pub const ALL: [Self; 19] = [
        Self::V1,
        Self::V2,
        Self::V3,
        Self::V4,
        Self::V5,
        Self::V6,
        Self::V7,
        Self::V8,
        Self::V9,
        Self::V10,
        Self::V11,
        Self::V12,
        Self::V13,
        Self::V14,
        Self::V15,
        Self::V16,
        Self::V17,
        Self::V18,
        Self::V19,
    ];

    /// The stable persisted number for this process.
    pub const fn number(self) -> u32 {
        match self {
            Self::V1 => 1,
            Self::V2 => 2,
            Self::V3 => 3,
            Self::V4 => 4,
            Self::V5 => 5,
            Self::V6 => 6,
            Self::V7 => 7,
            Self::V8 => 8,
            Self::V9 => 9,
            Self::V10 => 10,
            Self::V11 => 11,
            Self::V12 => 12,
            Self::V13 => 13,
            Self::V14 => 14,
            Self::V15 => 15,
            Self::V16 => 16,
            Self::V17 => 17,
            Self::V18 => 18,
            Self::V19 => 19,
        }
    }

    /// Resolves a persisted number. Unknown numbers, including processes
    /// introduced by a newer build, are rejected rather than approximated.
    pub const fn from_number(number: u32) -> Option<Self> {
        match number {
            1 => Some(Self::V1),
            2 => Some(Self::V2),
            3 => Some(Self::V3),
            4 => Some(Self::V4),
            5 => Some(Self::V5),
            6 => Some(Self::V6),
            7 => Some(Self::V7),
            8 => Some(Self::V8),
            9 => Some(Self::V9),
            10 => Some(Self::V10),
            11 => Some(Self::V11),
            12 => Some(Self::V12),
            13 => Some(Self::V13),
            14 => Some(Self::V14),
            15 => Some(Self::V15),
            16 => Some(Self::V16),
            17 => Some(Self::V17),
            18 => Some(Self::V18),
            19 => Some(Self::V19),
            _ => None,
        }
    }

    /// Whether framing corrects the lens's own distortion from the profile
    /// the RAW file records (#92).
    #[deny(clippy::wildcard_enum_match_arm)]
    pub const fn corrects_lens_distortion(self) -> bool {
        match self {
            Self::V1 | Self::V2 | Self::V3 | Self::V4 | Self::V5 | Self::V6 => false,
            Self::V7
            | Self::V8
            | Self::V9
            | Self::V10
            | Self::V11
            | Self::V12
            | Self::V13
            | Self::V14
            | Self::V15
            | Self::V16
            | Self::V17
            | Self::V18
            | Self::V19 => true,
        }
    }

    /// Whether the as-shot development applies the baseline exposure of the
    /// camera's dynamic range setting (#174).
    #[deny(clippy::wildcard_enum_match_arm)]
    pub const fn compensates_dynamic_range(self) -> bool {
        match self {
            Self::V1 | Self::V2 | Self::V3 | Self::V4 | Self::V5 | Self::V6 | Self::V7 => false,
            Self::V8
            | Self::V9
            | Self::V10
            | Self::V11
            | Self::V12
            | Self::V13
            | Self::V14
            | Self::V15
            | Self::V16
            | Self::V17
            | Self::V18
            | Self::V19 => true,
        }
    }

    /// Whether Presence is the second model (#172): Texture ▸ Threshold
    /// and Clarity ▸ Size apply.
    #[deny(clippy::wildcard_enum_match_arm)]
    pub const fn has_presence_controls(self) -> bool {
        match self {
            Self::V1
            | Self::V2
            | Self::V3
            | Self::V4
            | Self::V5
            | Self::V6
            | Self::V7
            | Self::V8 => false,
            Self::V9
            | Self::V10
            | Self::V11
            | Self::V12
            | Self::V13
            | Self::V14
            | Self::V15
            | Self::V16
            | Self::V17
            | Self::V18
            | Self::V19 => true,
        }
    }

    /// Whether Lens ▸ Vignetting applies (#189).
    #[deny(clippy::wildcard_enum_match_arm)]
    pub const fn has_lens_vignetting(self) -> bool {
        match self {
            Self::V1
            | Self::V2
            | Self::V3
            | Self::V4
            | Self::V5
            | Self::V6
            | Self::V7
            | Self::V8
            | Self::V9 => false,
            Self::V10
            | Self::V11
            | Self::V12
            | Self::V13
            | Self::V14
            | Self::V15
            | Self::V16
            | Self::V17
            | Self::V18
            | Self::V19 => true,
        }
    }

    /// Whether the as-shot development corrects lateral chromatic
    /// aberration from the profile the RAW file records (#167).
    #[deny(clippy::wildcard_enum_match_arm)]
    pub const fn corrects_lateral_chromatic_aberration(self) -> bool {
        match self {
            Self::V1
            | Self::V2
            | Self::V3
            | Self::V4
            | Self::V5
            | Self::V6
            | Self::V7
            | Self::V8
            | Self::V9
            | Self::V10
            | Self::V11 => false,
            Self::V12
            | Self::V13
            | Self::V14
            | Self::V15
            | Self::V16
            | Self::V17
            | Self::V18
            | Self::V19 => true,
        }
    }

    /// Whether a LinearRaw DNG renders with its own `ProfileGainTableMap`
    /// and embedded profile (#284).
    #[deny(clippy::wildcard_enum_match_arm)]
    pub const fn applies_dng_rendering(self) -> bool {
        match self {
            Self::V1
            | Self::V2
            | Self::V3
            | Self::V4
            | Self::V5
            | Self::V6
            | Self::V7
            | Self::V8
            | Self::V9
            | Self::V10
            | Self::V11
            | Self::V12
            | Self::V13 => false,
            Self::V14 | Self::V15 | Self::V16 | Self::V17 | Self::V18 | Self::V19 => true,
        }
    }

    /// Whether a JPEG XL compressed LinearRaw DNG is decoded scene-linear
    /// (#290) rather than tone-mapped for display, and so also renders with
    /// its gain table map and embedded profile.
    #[deny(clippy::wildcard_enum_match_arm)]
    pub const fn decodes_jpeg_xl_linear(self) -> bool {
        match self {
            Self::V1
            | Self::V2
            | Self::V3
            | Self::V4
            | Self::V5
            | Self::V6
            | Self::V7
            | Self::V8
            | Self::V9
            | Self::V10
            | Self::V11
            | Self::V12
            | Self::V13
            | Self::V14 => false,
            Self::V15 | Self::V16 | Self::V17 | Self::V18 | Self::V19 => true,
        }
    }

    /// Whether a file whose EXIF records no ISO (a Canon CRW) is denoised
    /// by the ISO its maker's own records give (#288).
    #[deny(clippy::wildcard_enum_match_arm)]
    pub const fn denoises_by_maker_note_iso(self) -> bool {
        match self {
            Self::V1
            | Self::V2
            | Self::V3
            | Self::V4
            | Self::V5
            | Self::V6
            | Self::V7
            | Self::V8
            | Self::V9
            | Self::V10
            | Self::V11
            | Self::V12
            | Self::V13
            | Self::V14
            | Self::V15 => false,
            Self::V16 | Self::V17 | Self::V18 | Self::V19 => true,
        }
    }

    /// Whether Detail ▸ Noise Reduction's controls (#321) apply. Earlier
    /// processes keep the automatic chroma noise reduction and ignore them.
    pub const fn has_noise_reduction_controls(self) -> bool {
        self.number() >= 17
    }

    /// Whether a raw without a camera profile takes its colour from both of
    /// its camera's colour matrices, blended for the white balance (the
    /// DNG specification's two-illuminant model), and whether colour keeps
    /// its sign through the film input, the tone and colour controls, and a
    /// soft gamut compression at the output of a photo without film.
    #[deny(clippy::wildcard_enum_match_arm)]
    pub const fn has_signed_colour(self) -> bool {
        match self {
            Self::V1
            | Self::V2
            | Self::V3
            | Self::V4
            | Self::V5
            | Self::V6
            | Self::V7
            | Self::V8
            | Self::V9
            | Self::V10
            | Self::V11
            | Self::V12
            | Self::V13
            | Self::V14
            | Self::V15
            | Self::V16
            | Self::V17
            | Self::V18 => false,
            Self::V19 => true,
        }
    }
}

impl fmt::Display for ProcessVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "process-{}", self.number())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_process_round_trips_through_its_persisted_number() {
        for process in ProcessVersion::ALL {
            assert_eq!(ProcessVersion::from_number(process.number()), Some(process));
        }
        assert_eq!(ProcessVersion::from_number(0), None);
        assert_eq!(ProcessVersion::from_number(20), None);
    }

    #[test]
    fn latest_is_the_newest_supported_process() {
        assert_eq!(ProcessVersion::ALL.last(), Some(&ProcessVersion::LATEST));
    }
}
