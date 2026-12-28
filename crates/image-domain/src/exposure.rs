//! Exposure adjustment and the edit parameters applied to a frame.

use crate::colour_grading::ColourGrading;
use crate::curves::ToneCurves;
use crate::defringe::DefringeControls;
use crate::error::DomainError;
use crate::film::FilmEdit;
use crate::geometry::Geometry;
use crate::grain::Grain;
use crate::local::LocalMasks;
use crate::lut::LookLut;
use crate::noise_reduction::NoiseReductionControls;
use crate::process::ProcessVersion;
use crate::profile::ProfileChoice;
use crate::spatial::{PresenceControls, SharpeningControls};
use crate::spots::Spots;
use crate::tone_adjustments::ToneAdjustments;
use crate::vignette::{LensVignetting, PostCropVignette};
use crate::white_balance::WhiteBalance;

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

/// The validated edit parameters applied when rendering a frame.
///
/// This is deliberately small: it is the render-facing projection of the
/// persisted develop settings, extended as controls are introduced, without
/// image-domain depending on settings storage. `process` selects how the
/// pipeline interprets every other field except `geometry`, which is
/// framing (where the developed pixels land on screen), not development, and
/// does not depend on the process.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditParameters {
    pub process: ProcessVersion,
    pub exposure: ExposureEv,
    pub geometry: Geometry,
    /// Applied in the raw calibration before the camera matrix (#59), so a
    /// change re-develops tiles; [`WhiteBalance::AsShot`] is exactly the
    /// develop that predates it.
    pub white_balance: WhiteBalance,
    /// Contrast, highlights, shadows, whites, blacks, vibrance and
    /// saturation (#56), evaluated in the final pass after exposure.
    pub tone: ToneAdjustments,
    /// Detail ▸ Sharpening (#127), evaluated by the spatial stage of
    /// processes that have one (6 and later); the defaults are that
    /// stage's fixed default sharpening, so they are exact no-ops.
    pub sharpening: SharpeningControls,
    /// Detail ▸ Presence: Texture and Clarity (#128), evaluated by the same
    /// spatial stage; at the defaults (0) they are off, exact no-ops.
    pub presence: PresenceControls,
    /// Detail ▸ Noise Reduction (#321), evaluated by the spatial stage of
    /// process 17 and later; earlier processes keep their automatic chroma
    /// noise reduction. The defaults render exactly as process 16.
    pub noise: NoiseReductionControls,
    /// Spot removal (#131): healed and cloned spots in the stored frame,
    /// applied at the source, so every later stage sees the healed image.
    /// Like `geometry` it does not depend on the process.
    pub spots: Spots,
    /// A 3D LUT look (#81), the last step of the final pass; `None` (or a
    /// strength of 0) renders exactly as before LUTs existed, under every
    /// process.
    pub lut: Option<LookLut>,
    /// The Tone Curve (#248): parametric and point curves on the display
    /// values, after the LUT, under every process; the identity is skipped,
    /// an exact no-op.
    pub curves: ToneCurves,
    /// Colour Grading (#267) on the display values after the Tone Curve,
    /// under every process; the identity is skipped, an exact no-op.
    pub grading: ColourGrading,
    /// Lens ▸ Vignetting (#189): applied by process 10 and later only, so
    /// earlier processes ignore it; at an amount of 0 it is an exact no-op.
    pub lens_vignetting: LensVignetting,
    /// Lens ▸ Defringe (#173): a pre-pass of the spatial stage, so
    /// processes 6 and later only; at amounts of 0 it is off, an exact
    /// no-op.
    pub defringe: DefringeControls,
    /// Effects ▸ Vignette (#189, #197), the post-crop vignette, in the
    /// final pass under every process (like the LUT): a scene-linear
    /// exposure offset before the tone controls, or (Paint) the last step;
    /// off at an amount of 0.
    pub post_crop_vignette: PostCropVignette,
    /// Effects ▸ Grain (#265): a luminance offset on the display values
    /// after the Tone Curve and the painted vignette, under every process,
    /// seeded by the photo; off (an exact no-op) at an Amount of 0.
    pub grain: Grain,
    /// Masked local adjustments (#198), placed in the as-shot frame and
    /// evaluated in the final pass under every process; no masks (or none
    /// with an edit) is an exact no-op.
    pub masks: LocalMasks,
    /// The camera profile (#254) the photo's settings choose; resolved for
    /// the photo's camera and bound to its camera matrix and white balance
    /// where the final pass is planned
    /// (`develop_pyramid::StageParams::with_profile`). `None` renders
    /// exactly as before profiles existed, under every process.
    pub profile: Option<ProfileChoice>,
    /// Whether, with no `profile`, the profile a LinearRaw DNG embeds
    /// renders (process 14 and later, #284). `false` is the explicit
    /// *None* (#293): Lysarkiv's own colour. Only the embedded profile is
    /// dropped; the file's `ProfileGainTableMap` still applies, so this is
    /// not process 13's render.
    pub embedded_profile: bool,
    /// The film look (#479), rendered after the tone and colour controls in
    /// place of the base curve and the profile's look table and tone
    /// curve, under every process; `None` renders exactly as before film
    /// existed.
    pub film: Option<FilmEdit>,
}

impl EditParameters {
    /// Parameters interpreted by [`ProcessVersion::LATEST`].
    pub const fn new(exposure: ExposureEv) -> Self {
        Self::with_process(ProcessVersion::LATEST, exposure)
    }

    /// Parameters with the as-shot framing.
    pub const fn with_process(process: ProcessVersion, exposure: ExposureEv) -> Self {
        Self {
            process,
            exposure,
            geometry: Geometry::AS_SHOT,
            white_balance: WhiteBalance::AsShot,
            tone: ToneAdjustments::IDENTITY,
            sharpening: SharpeningControls::DEFAULT,
            presence: PresenceControls::DEFAULT,
            noise: NoiseReductionControls::DEFAULT,
            spots: Spots::NONE,
            lut: None,
            curves: ToneCurves::IDENTITY,
            grading: ColourGrading::NEUTRAL,
            lens_vignetting: LensVignetting::OFF,
            defringe: DefringeControls::OFF,
            post_crop_vignette: PostCropVignette::OFF,
            grain: Grain::OFF,
            masks: LocalMasks::NONE,
            profile: None,
            embedded_profile: true,
            film: None,
        }
    }

    pub const fn with_film(mut self, film: Option<FilmEdit>) -> Self {
        self.film = film;
        self
    }

    /// The same parameters with `geometry` as the framing.
    pub const fn with_geometry(mut self, geometry: Geometry) -> Self {
        self.geometry = geometry;
        self
    }

    pub const fn with_white_balance(mut self, white_balance: WhiteBalance) -> Self {
        self.white_balance = white_balance;
        self
    }

    pub const fn with_tone(mut self, tone: ToneAdjustments) -> Self {
        self.tone = tone;
        self
    }

    pub const fn with_sharpening(mut self, sharpening: SharpeningControls) -> Self {
        self.sharpening = sharpening;
        self
    }

    pub const fn with_presence(mut self, presence: PresenceControls) -> Self {
        self.presence = presence;
        self
    }

    pub const fn with_noise(mut self, noise: NoiseReductionControls) -> Self {
        self.noise = noise;
        self
    }

    pub const fn with_spots(mut self, spots: Spots) -> Self {
        self.spots = spots;
        self
    }

    pub const fn with_lut(mut self, lut: Option<LookLut>) -> Self {
        self.lut = lut;
        self
    }

    pub const fn with_profile(mut self, profile: Option<ProfileChoice>) -> Self {
        self.profile = profile;
        self
    }

    pub const fn with_embedded_profile(mut self, embedded_profile: bool) -> Self {
        self.embedded_profile = embedded_profile;
        self
    }

    pub const fn with_curves(mut self, curves: ToneCurves) -> Self {
        self.curves = curves;
        self
    }

    pub const fn with_grading(mut self, grading: ColourGrading) -> Self {
        self.grading = grading;
        self
    }

    pub const fn with_lens_vignetting(mut self, lens_vignetting: LensVignetting) -> Self {
        self.lens_vignetting = lens_vignetting;
        self
    }

    pub const fn with_defringe(mut self, defringe: DefringeControls) -> Self {
        self.defringe = defringe;
        self
    }

    pub const fn with_post_crop_vignette(mut self, vignette: PostCropVignette) -> Self {
        self.post_crop_vignette = vignette;
        self
    }

    pub const fn with_grain(mut self, grain: Grain) -> Self {
        self.grain = grain;
        self
    }

    pub const fn with_masks(mut self, masks: LocalMasks) -> Self {
        self.masks = masks;
        self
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
