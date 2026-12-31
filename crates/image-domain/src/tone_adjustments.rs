//! The tone and colour controls of the final pass (#56): contrast,
//! highlights, shadows, whites, blacks, vibrance and saturation, and the
//! black & white conversion that precedes them (#130, [`crate::BlackWhite`]).
//!
//! They act on exposed scene-linear RGB (linear sRGB primaries, D65) after
//! exposure and before the process's base tone curve ([`crate::ToneCurve`])
//! and the display encoding, so a change only reruns the per-pixel final
//! pass. Every control is a value in `-100..=100` whose neutral value is 0;
//! at all-neutral values the pass is skipped, so default output is
//! byte-identical to the output before the controls existed.
//!
//! The maths is the project's own design, in three steps:
//!
//! 1. **Tonal gain.** A pixel's intensity is `n = (Y + max) / 2`, the mean
//!    of its BT.709 luminance and its largest channel (luminance alone
//!    would barely move saturated blues, the largest channel alone would
//!    move dark saturated colours like bright ones). In stops from scene
//!    mid grey, `s = log2(n / 0.18)`, four curves are composed:
//!    - contrast: `s + k·W·tanh(s / W)` with `k = 2^(contrast/100) − 1`
//!      and `W` = [`CONTRAST_RANGE`] stops. The slope at mid grey is
//!      `1 + k` (×2 at +100, ×½ at −100), fading to 1 far from mid grey,
//!      so mid grey stays put and the extremes never run away;
//!    - highlights, shadows and whites: `s + A·σ(±(s − centre) / width)`,
//!      a shift of up to `A` stops weighted by a logistic tone-range mask
//!      `σ(t) = 1 / (1 + e^(−t))` (see [`HIGHLIGHTS`], [`SHADOWS`],
//!      [`WHITES`]).
//!
//!    Each curve is strictly increasing (`|A| / (4·width) < 1` and
//!    `k > −1`), so their composition is too: no control can invert tones.
//!    The pixel is scaled by `2^(s' − s)`, which keeps its chromaticity.
//! 2. **Blacks** move the black end in scene-linear terms, with a reach of
//!    [`BLACKS_REACH`]: a positive value adds a neutral lift
//!    `½·b·R·e^(−n/R)` (black becomes `½·b·R`), a negative one maps the
//!    intensity to `max(0, n − |b|·R·e^(−n/R))`, crushing the darkest tones
//!    to black. Both are strictly increasing in `n`.
//! 3. **Saturation and vibrance** scale each pixel's distance from its
//!    luminance by `f = (1 + saturation/100)·(1 + vibrance/100·v)`, where
//!    the vibrance weight `v = (1 − S)²·(1 − ½·skin)` favours weakly
//!    saturated colours (`S = (max − min) / max`) and half-protects
//!    skin-like hues (red ≥ green ≥ blue with the green channel
//!    30–70 % of the way from blue to red). Negative results clamp to 0
//!    up to process 18. Process 19 keeps them, but a boost follows the line
//!    from luminance only up to the gamut's edge and then scales OkLab
//!    chroma, so a deep orange does not turn yellow as its blue goes below
//!    0 (`saturate_signed`).
//!
//! Highlights, shadows and whites are *global* tone-range adjustments: the
//! mask depends on the pixel alone, not on its neighbourhood. A local
//! version (a blurred-intensity mask, as a spatial stage) would keep local
//! contrast in large bright or dark areas; it is proposed as a follow-up.
//!
//! Calibration and the Colour Mixer (#249, [`crate::ColourMixer`]) come
//! first: Calibration, then black & white or (while it is off) the mixer.
//!
//! With black & white on, the pixel is first converted to grey
//! ([`crate::BlackWhite::apply`]), so the tonal steps shape the grey image
//! and saturation and vibrance have nothing left to act on.
//!
//! The CPU evaluation here and `display.wgsl` in `viewport-renderer` use the
//! same [`ToneAdjustments::uniform`] values, constants and operation order.

use crate::black_white::BlackWhite;
use crate::colour_mixer::{
    CALIBRATION_UNIFORM_LEN, COLOUR_MIXER_UNIFORM_LEN, COLOUR_UNIFORM_LEN, Calibration,
    ColourMixer, calibrate_with, colour_uniform, mix_with, saturate_signed,
};
use crate::tone::{LUMINANCE, TONE_INPUT_MAX, ToneCurve, stage_input};

/// Scene-linear mid grey, the contrast pivot.
pub const MID_GREY: f32 = 0.18;

/// Stops from mid grey over which contrast acts (`W`).
pub const CONTRAST_RANGE: f32 = 2.5;

/// A logistic tone-range mask: the largest shift in stops at ±100, and the
/// mask's centre and width in stops from mid grey.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToneRange {
    pub amount: f32,
    pub centre: f32,
    pub width: f32,
}

/// Bright tones from about +0.5 stop above mid grey up; up to 1.5 stops.
pub const HIGHLIGHTS: ToneRange = ToneRange {
    amount: 1.5,
    centre: 1.25,
    width: 0.6,
};

/// Dark tones from about 1 stop below mid grey down; up to 1.5 stops. The
/// mask rises towards black.
pub const SHADOWS: ToneRange = ToneRange {
    amount: 1.5,
    centre: -2.0,
    width: 0.6,
};

/// The top end around raw clip (`1.0`, +2.47 stops); up to 1 stop.
pub const WHITES: ToneRange = ToneRange {
    amount: 1.0,
    centre: 2.5,
    width: 0.4,
};

/// The scene-linear reach `R` of the blacks control.
pub const BLACKS_REACH: f32 = 0.02;

/// The smallest intensity whose stops are evaluated; darker pixels share
/// its gain (they are black on any display).
const INTENSITY_FLOOR: f32 = 1e-10;

/// The tone and colour control values, each in `-100..=100`, 0 neutral,
/// and the black & white conversion applied before them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ToneAdjustments {
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub whites: f32,
    pub blacks: f32,
    pub vibrance: f32,
    pub saturation: f32,
    /// Black & white (#130), off by default.
    pub black_white: BlackWhite,
    /// The Colour Mixer (#249), skipped while black & white is on.
    pub colour_mixer: ColourMixer,
    /// Calibration (#249), before black & white and the mixer.
    pub calibration: Calibration,
}

impl ToneAdjustments {
    /// The control range, shared by every value.
    pub const MIN: f32 = -100.0;
    pub const MAX: f32 = 100.0;

    /// Every control neutral: the final pass skips the adjustments.
    pub const IDENTITY: Self = Self {
        contrast: 0.0,
        highlights: 0.0,
        shadows: 0.0,
        whites: 0.0,
        blacks: 0.0,
        vibrance: 0.0,
        saturation: 0.0,
        black_white: BlackWhite::OFF,
        colour_mixer: ColourMixer::NEUTRAL,
        calibration: Calibration::NEUTRAL,
    };

    /// Whether the adjustments change nothing: every control neutral,
    /// black & white off, and the Colour Mixer and Calibration neutral.
    pub fn is_identity(&self) -> bool {
        self.controls_are_neutral()
            && self.black_white.is_off()
            && self.colour_mixer.is_neutral()
            && self.calibration.is_neutral()
    }

    /// Whether every tone and colour control is neutral (black & white,
    /// the Colour Mixer and Calibration aside): the controls' part of the
    /// pass is then skipped.
    fn controls_are_neutral(&self) -> bool {
        Self {
            black_white: BlackWhite::OFF,
            colour_mixer: ColourMixer::NEUTRAL,
            calibration: Calibration::NEUTRAL,
            ..*self
        } == Self::IDENTITY
    }

    /// The Colour Mixer's and Calibration's constants for the shaders
    /// ([`crate::colour_uniform`]); the mixer is off while black & white
    /// is on.
    pub fn colour_uniform(&self) -> [f32; COLOUR_UNIFORM_LEN] {
        colour_uniform(
            &self.colour_mixer,
            &self.calibration,
            self.black_white.enabled,
        )
    }

    /// The constants the shaders evaluate for the tone and colour controls,
    /// as two `vec4<f32>`: `[k, highlights A, shadows A, whites A]` and
    /// `[blacks, saturation factor, vibrance, enabled]`, with each value
    /// clamped into range and non-finite values treated as neutral. The
    /// last value is 0 when every control is neutral. Black & white has its
    /// own ([`BlackWhite::uniform`]).
    pub fn uniform(&self) -> [f32; 8] {
        if self.controls_are_neutral() {
            return [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        }
        let unit = |value: f32| {
            if value.is_finite() {
                value.clamp(Self::MIN, Self::MAX) / Self::MAX
            } else {
                0.0
            }
        };
        [
            2_f32.powf(unit(self.contrast)) - 1.0,
            unit(self.highlights) * HIGHLIGHTS.amount,
            unit(self.shadows) * SHADOWS.amount,
            unit(self.whites) * WHITES.amount,
            unit(self.blacks),
            1.0 + unit(self.saturation),
            unit(self.vibrance),
            1.0,
        ]
    }

    /// The adjustments on one exposed scene-linear pixel: Calibration,
    /// black & white or else the Colour Mixer, then the tone and colour
    /// controls. For many pixels, [`Self::prepare`] once and apply that.
    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        self.prepare().apply(rgb)
    }

    /// The adjustments with their constants worked out once (Calibration's
    /// matrix, the Colour Mixer's hue map, the controls'), for a CPU pass
    /// over many pixels.
    pub fn prepare(&self) -> PreparedTone {
        PreparedTone {
            adjustments: *self,
            signed: false,
            calibration: (!self.calibration.is_neutral()).then(|| self.calibration.uniform()),
            mixer: (!self.black_white.enabled && !self.colour_mixer.is_neutral())
                .then(|| self.colour_mixer.uniform()),
            controls: (!self.controls_are_neutral()).then(|| self.uniform()),
        }
    }

    /// [`Self::prepare`] for a final pass with the process's tone `curve`,
    /// which says whether colour is signed ([`ToneCurve::is_signed`]).
    pub fn prepare_for(&self, curve: Option<ToneCurve>) -> PreparedTone {
        PreparedTone {
            signed: ToneCurve::is_signed(curve),
            ..self.prepare()
        }
    }
}

/// [`ToneAdjustments`] prepared for a CPU final pass ([`ToneAdjustments::prepare`]):
/// [`Self::apply`] gives exactly [`ToneAdjustments::apply`]'s values without
/// rebuilding the constants per pixel.
#[derive(Clone, Copy, Debug)]
pub struct PreparedTone {
    adjustments: ToneAdjustments,
    signed: bool,
    calibration: Option<[f32; CALIBRATION_UNIFORM_LEN]>,
    mixer: Option<[f32; COLOUR_MIXER_UNIFORM_LEN]>,
    controls: Option<[f32; 8]>,
}

impl PreparedTone {
    /// The adjustments it was prepared from.
    pub fn adjustments(&self) -> &ToneAdjustments {
        &self.adjustments
    }

    /// Whether colour keeps its sign through these stages (process 19,
    /// [`ToneCurve::signed`]).
    pub fn is_signed(&self) -> bool {
        self.signed
    }

    /// The adjustments on one exposed scene-linear pixel (see
    /// [`ToneAdjustments::apply`]).
    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let rgb = match &self.calibration {
            Some(uniform) => calibrate_with(uniform, rgb, self.signed),
            None => rgb,
        };
        let rgb = if self.adjustments.black_white.enabled {
            self.adjustments.black_white.apply_with(rgb, self.signed)
        } else {
            match &self.mixer {
                Some(uniform) => mix_with(uniform, rgb, self.signed),
                None => rgb,
            }
        };
        match &self.controls {
            Some(constants) => adjust_with(constants, rgb, self.signed),
            None => rgb,
        }
    }

    /// These adjustments with `tone`'s controls: a local mask's (#198),
    /// which adds to the controls only, so the colour constants carry over
    /// and only the controls' are worked out again.
    pub fn with_controls(&self, tone: &ToneAdjustments) -> Self {
        debug_assert!(
            tone.black_white == self.adjustments.black_white
                && tone.colour_mixer == self.adjustments.colour_mixer
                && tone.calibration == self.adjustments.calibration,
            "only the tone controls differ"
        );
        if *tone == self.adjustments {
            return *self;
        }
        Self {
            adjustments: *tone,
            controls: (!tone.controls_are_neutral()).then(|| tone.uniform()),
            ..*self
        }
    }
}

/// The logistic mask, its argument bounded so that no GPU overflows.
fn mask(t: f32) -> f32 {
    1.0 / (1.0 + (-t.clamp(-30.0, 30.0)).exp())
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// With `signed` colour (process 19) a pixel's negative channels are kept:
/// the gain and the saturation act on them as on the others, and nothing
/// is clipped to 0. A saturation boost past the gamut's edge keeps the
/// OkLab hue of the edge ([`saturate_signed`]).
fn adjust_with(constants: &[f32; 8], rgb: [f32; 3], signed: bool) -> [f32; 3] {
    // NaN maps to 0, like the GPU's clamp in practice.
    let x = stage_input(rgb, signed);
    let high = x[0].max(x[1]).max(x[2]);
    let intensity = 0.5 * (dot(x, LUMINANCE) + high);

    // 1. Tonal gain in stops from mid grey.
    let stops = (intensity.max(INTENSITY_FLOOR) / MID_GREY).log2();
    let pivot = (stops / CONTRAST_RANGE).clamp(-10.0, 10.0);
    let mut toned = stops + constants[0] * CONTRAST_RANGE * pivot.tanh();
    toned += constants[1] * mask((toned - HIGHLIGHTS.centre) / HIGHLIGHTS.width);
    toned += constants[2] * mask((SHADOWS.centre - toned) / SHADOWS.width);
    toned += constants[3] * mask((toned - WHITES.centre) / WHITES.width);
    let gain = (toned - stops).exp2();
    let mut y = x.map(|value| {
        if signed {
            (value * gain).clamp(-TONE_INPUT_MAX, TONE_INPUT_MAX)
        } else {
            (value * gain).min(TONE_INPUT_MAX)
        }
    });
    let level = intensity * gain;

    // 2. Blacks.
    let blacks = constants[4];
    let reach = BLACKS_REACH * (-level.max(0.0) / BLACKS_REACH).exp();
    if blacks > 0.0 {
        let lift = 0.5 * blacks * reach;
        y = y.map(|value| value + lift);
    } else if blacks < 0.0 && level > 0.0 {
        let crushed = (level + blacks * reach).max(0.0);
        y = y.map(|value| value * (crushed / level));
    }

    // 3. Saturation and vibrance about luminance.
    let high = y[0].max(y[1]).max(y[2]);
    if high <= 0.0 {
        return y;
    }
    let low = y[0].min(y[1]).min(y[2]);
    let saturation = if signed {
        ((high - low) / high).min(1.0)
    } else {
        (high - low) / high
    };
    let mut skin = 0.0;
    if y[0] >= y[1] && y[1] >= y[2] && y[0] > y[2] {
        let hue = (y[1] - y[2]) / (y[0] - y[2]);
        skin = (1.0 - (hue - 0.5).abs() / 0.2).clamp(0.0, 1.0);
    }
    let weight = (1.0 - saturation) * (1.0 - saturation) * (1.0 - 0.5 * skin);
    let factor = constants[5] * (1.0 + constants[6] * weight);
    let luminance = dot(y, LUMINANCE);
    if signed {
        return saturate_signed(y, luminance, factor);
    }
    y.map(|value| (luminance + (value - luminance) * factor).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(edit: impl FnOnce(&mut ToneAdjustments)) -> ToneAdjustments {
        let mut adjustments = ToneAdjustments::IDENTITY;
        edit(&mut adjustments);
        adjustments
    }

    fn grey(adjustments: &ToneAdjustments, value: f32) -> f32 {
        let out = adjustments.apply([value; 3]);
        assert!(
            (out[0] - out[1]).abs() <= out[1] * 1e-5 && (out[1] - out[2]).abs() <= out[1] * 1e-5,
            "grey stays grey: {out:?}"
        );
        out[1]
    }

    /// A grey ramp over -14..+5 stops around mid grey.
    fn ramp() -> Vec<f32> {
        (0..=760)
            .map(|step| MID_GREY * 2_f32.powf(-14.0 + step as f32 * 0.025))
            .collect()
    }

    fn all_extremes() -> Vec<ToneAdjustments> {
        let mut cases = Vec::new();
        for value in [-100.0, -50.0, 50.0, 100.0] {
            cases.push(with(|a| a.contrast = value));
            cases.push(with(|a| a.highlights = value));
            cases.push(with(|a| a.shadows = value));
            cases.push(with(|a| a.whites = value));
            cases.push(with(|a| a.blacks = value));
            cases.push(ToneAdjustments {
                contrast: value,
                highlights: value,
                shadows: value,
                whites: value,
                blacks: value,
                vibrance: 0.0,
                saturation: 0.0,
                black_white: BlackWhite::OFF,
                ..ToneAdjustments::IDENTITY
            });
            cases.push(ToneAdjustments {
                contrast: value,
                highlights: -value,
                shadows: value,
                whites: -value,
                blacks: value,
                vibrance: 0.0,
                saturation: 0.0,
                black_white: BlackWhite::OFF,
                ..ToneAdjustments::IDENTITY
            });
        }
        cases
    }

    #[test]
    fn neutral_values_are_exactly_the_identity() {
        let identity = ToneAdjustments::default();
        assert!(identity.is_identity());
        for pixel in [[0.0, 0.0, 0.0], [0.3, 0.1, 0.05], [7.0, 2.0, 0.0001]] {
            assert_eq!(identity.apply(pixel), pixel);
        }
        assert_eq!(identity.uniform()[7], 0.0);
        assert_eq!(with(|a| a.contrast = 1.0).uniform()[7], 1.0);
    }

    #[test]
    fn every_tone_control_is_strictly_increasing_and_keeps_black() {
        for adjustments in all_extremes() {
            let mut previous = grey(&adjustments, 0.0);
            assert!(previous >= 0.0);
            if adjustments.blacks <= 0.0 {
                assert_eq!(previous, 0.0, "{adjustments:?} keeps black");
            }
            for value in ramp() {
                let out = grey(&adjustments, value);
                assert!(out.is_finite());
                // Crushed blacks are flat at 0; elsewhere strictly rising.
                assert!(
                    out > previous || (out == 0.0 && previous == 0.0),
                    "{adjustments:?} not increasing at {value}: {out} after {previous}"
                );
                previous = out;
            }
        }
    }

    #[test]
    fn contrast_pivots_on_mid_grey() {
        for contrast in [-100.0, 100.0] {
            let adjustments = with(|a| a.contrast = contrast);
            assert!((grey(&adjustments, MID_GREY) / MID_GREY - 1.0).abs() < 1e-5);
            let bright = grey(&adjustments, 0.72) / 0.72;
            let dark = grey(&adjustments, 0.045) / 0.045;
            if contrast > 0.0 {
                assert!(bright > 1.0 && dark < 1.0, "{contrast}: {bright} {dark}");
            } else {
                assert!(bright < 1.0 && dark > 1.0, "{contrast}: {bright} {dark}");
            }
        }
    }

    #[test]
    fn tone_ranges_move_their_own_tones_most() {
        let effect =
            |adjustments: &ToneAdjustments, value: f32| (grey(adjustments, value) / value).log2();
        let (deep, mid, bright, clip) = (0.01, MID_GREY, 0.6, 1.0);
        for sign in [-1.0, 1.0] {
            let highlights = with(|a| a.highlights = 100.0 * sign);
            assert!(effect(&highlights, bright) * sign > 0.5);
            assert!(effect(&highlights, deep).abs() < 0.02);
            assert!(effect(&highlights, bright).abs() > effect(&highlights, mid).abs());

            let shadows = with(|a| a.shadows = 100.0 * sign);
            assert!(effect(&shadows, deep) * sign > 1.0);
            assert!(effect(&shadows, bright).abs() < 0.02);
            assert!(effect(&shadows, deep).abs() > effect(&shadows, mid).abs());

            let whites = with(|a| a.whites = 100.0 * sign);
            assert!(effect(&whites, clip) * sign > 0.3);
            assert!(effect(&whites, mid).abs() < 0.02);
            assert!(effect(&whites, clip).abs() > effect(&whites, bright).abs());
        }
    }

    #[test]
    fn blacks_move_the_black_end_only() {
        let lifted = with(|a| a.blacks = 100.0);
        assert!((grey(&lifted, 0.0) - 0.5 * BLACKS_REACH).abs() < 1e-6);
        assert!((grey(&lifted, MID_GREY) / MID_GREY - 1.0).abs() < 1e-3);
        let crushed = with(|a| a.blacks = -100.0);
        assert_eq!(grey(&crushed, 0.005), 0.0);
        assert!(grey(&crushed, 0.03) < 0.03);
        assert!((grey(&crushed, MID_GREY) / MID_GREY - 1.0).abs() < 1e-3);
    }

    #[test]
    fn tonal_controls_keep_chromaticity() {
        let pixel = [0.30, 0.15, 0.05];
        for adjustments in all_extremes() {
            if adjustments.blacks > 0.0 {
                continue;
            }
            let out = adjustments.apply(pixel);
            let ratios = |rgb: [f32; 3]| [rgb[1] / rgb[0], rgb[2] / rgb[0]];
            let (a, b) = (ratios(out), ratios(pixel));
            assert!(
                (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4,
                "{adjustments:?}: {out:?}"
            );
        }
    }

    fn chroma(rgb: [f32; 3]) -> f32 {
        let high = rgb[0].max(rgb[1]).max(rgb[2]);
        let low = rgb[0].min(rgb[1]).min(rgb[2]);
        (high - low) / high
    }

    #[test]
    fn saturation_scales_colourfulness_and_keeps_luminance() {
        let pixel = [0.30, 0.22, 0.15];
        let luminance = dot(pixel, LUMINANCE);
        let mut previous = -1.0;
        for saturation in [-100.0, -50.0, 0.0, 50.0, 100.0] {
            let out = with(|a| a.saturation = saturation).apply(pixel);
            assert!((dot(out, LUMINANCE) - luminance).abs() < 1e-6);
            let colour = chroma(out);
            assert!(colour > previous, "{saturation}");
            previous = colour;
        }
        let grey = with(|a| a.saturation = -100.0).apply(pixel);
        assert!(chroma(grey) < 1e-5);
    }

    #[test]
    fn vibrance_favours_muted_colours_and_protects_skin() {
        let vibrance = with(|a| a.vibrance = 100.0);
        let boost = |pixel: [f32; 3]| chroma(vibrance.apply(pixel)) / chroma(pixel);
        let muted = [0.20, 0.22, 0.26];
        let vivid = [0.05, 0.10, 0.40];
        assert!(boost(muted) > 1.3);
        assert!(boost(vivid) < 1.1);
        assert!(boost(muted) > boost(vivid));
        // A skin tone (orange, green halfway) gains less than a muted
        // green-cyan of the same colourfulness.
        let skin = [0.40, 0.31, 0.22];
        let foliage = [0.22, 0.40, 0.31];
        assert!((chroma(skin) - chroma(foliage)).abs() < 1e-6);
        assert!(boost(skin) < boost(foliage));
        // Negative vibrance mutes muted colours first.
        let less = with(|a| a.vibrance = -100.0);
        assert!(chroma(less.apply(muted)) < 0.5 * chroma(muted));
        assert!(chroma(less.apply(vivid)) > 0.9 * chroma(vivid));
    }

    /// Black & white (#130) runs first: the tone controls shape its grey,
    /// and saturation and vibrance then change nothing.
    #[test]
    fn black_white_precedes_the_tone_controls() {
        use crate::BlackWhiteFilter;

        let pixel = [0.30, 0.15, 0.05];
        let red = BlackWhiteFilter::Red.black_white();
        let converted = with(|a| a.black_white = red);
        assert!(!converted.is_identity());
        assert_eq!(converted.uniform(), ToneAdjustments::IDENTITY.uniform());
        assert_eq!(converted.apply(pixel), red.apply(pixel));
        let contrasty = with(|a| {
            a.black_white = red;
            a.contrast = 60.0;
        });
        let grey = red.apply(pixel);
        assert_eq!(
            contrasty.apply(pixel),
            with(|a| a.contrast = 60.0).apply(grey)
        );
        let saturated = with(|a| {
            a.black_white = red;
            a.contrast = 60.0;
            a.saturation = 80.0;
            a.vibrance = -50.0;
        });
        let out = saturated.apply(pixel);
        assert!(
            (out[0] - out[1]).abs() < 1e-6 && (out[1] - out[2]).abs() < 1e-6,
            "{out:?}"
        );
        assert!((out[0] - contrasty.apply(pixel)[0]).abs() < 1e-6);
        // A mix kept while black & white is off is the identity.
        let kept = with(|a| {
            a.black_white = crate::BlackWhite {
                enabled: false,
                ..red
            };
        });
        assert!(kept.is_identity());
        assert_eq!(kept.apply(pixel), pixel);
    }

    #[test]
    fn extreme_inputs_stay_finite() {
        let wild = ToneAdjustments {
            contrast: 100.0,
            highlights: 100.0,
            shadows: 100.0,
            whites: 100.0,
            blacks: 100.0,
            vibrance: 100.0,
            saturation: 100.0,
            black_white: BlackWhite::OFF,
            colour_mixer: crate::ColourMixer {
                hue: [100.0; 8],
                saturation: [100.0; 8],
                luminance: [100.0; 8],
            },
            calibration: crate::Calibration {
                red_hue: 100.0,
                red_saturation: 100.0,
                green_hue: -100.0,
                green_saturation: 100.0,
                blue_hue: 100.0,
                blue_saturation: -100.0,
                shadows_tint: 100.0,
            },
        };
        for pixel in [
            [f32::MAX, 0.0, f32::INFINITY],
            [-1.0, f32::NAN, 0.5],
            [TONE_INPUT_MAX; 3],
            [1e-30, 0.0, 0.0],
        ] {
            let out = wild.apply(pixel);
            assert!(
                out.iter().all(|value| value.is_finite() && *value >= 0.0),
                "{pixel:?} -> {out:?}"
            );
        }
        let nan = with(|a| a.contrast = f32::NAN);
        assert_eq!(nan.uniform()[0], 0.0);
    }

    /// The prepared pass (#249 review) gives exactly the stage-by-stage
    /// values, and a mask's controls carry over the prepared colour.
    #[test]
    fn the_prepared_pass_is_bit_identical_to_the_stages() {
        let mixer = crate::ColourMixer {
            hue: [-30.0, 10.0, 0.0, 45.0, -20.0, 60.0, 0.0, -80.0],
            saturation: [20.0, -40.0, 15.0, 0.0, 70.0, -100.0, 30.0, 5.0],
            luminance: [-10.0, 25.0, 0.0, -60.0, 40.0, 0.0, -5.0, 90.0],
        };
        let calibration = crate::Calibration {
            red_hue: 12.0,
            red_saturation: 25.0,
            green_hue: -18.0,
            green_saturation: 10.0,
            blue_hue: -40.0,
            blue_saturation: 35.0,
            shadows_tint: -7.0,
        };
        let black_white = BlackWhite {
            enabled: true,
            mix: [10.0, -20.0, 30.0, 0.0, -40.0, 50.0, 0.0, 20.0],
        };
        let controls = |a: &mut ToneAdjustments| {
            a.contrast = 9.0;
            a.highlights = -41.0;
            a.shadows = 40.0;
            a.saturation = 5.0;
        };
        let settings = [
            ToneAdjustments::IDENTITY,
            with(controls),
            with(|a| a.colour_mixer = mixer),
            with(|a| a.calibration = calibration),
            with(|a| {
                controls(a);
                a.colour_mixer = mixer;
                a.calibration = calibration;
            }),
            with(|a| {
                a.colour_mixer = mixer;
                a.calibration = calibration;
                a.black_white = black_white;
            }),
        ];
        let pixels: Vec<[f32; 3]> = (0..=24)
            .flat_map(|step| {
                let t = step as f32 / 24.0;
                [
                    [t, 0.3, 1.0 - t],
                    [0.9 * t, 0.6, 0.2],
                    [0.02, t * 0.05, 0.01],
                    [t; 3],
                ]
            })
            .collect();
        let bits = |rgb: [f32; 3]| rgb.map(f32::to_bits);
        for tone in settings {
            let prepared = tone.prepare();
            assert_eq!(*prepared.adjustments(), tone);
            for &pixel in &pixels {
                let calibrated = tone.calibration.apply(pixel);
                let mixed = if tone.black_white.enabled {
                    tone.black_white.apply(calibrated)
                } else {
                    tone.colour_mixer.apply(calibrated)
                };
                let expected = if tone.controls_are_neutral() {
                    mixed
                } else {
                    adjust_with(&tone.uniform(), mixed, false)
                };
                assert_eq!(
                    bits(prepared.apply(pixel)),
                    bits(expected),
                    "{tone:?} {pixel:?}"
                );
                assert_eq!(bits(tone.apply(pixel)), bits(expected));

                let local = ToneAdjustments {
                    shadows: tone.shadows + 30.0,
                    saturation: tone.saturation - 20.0,
                    ..tone
                };
                assert_eq!(
                    bits(prepared.with_controls(&local).apply(pixel)),
                    bits(local.prepare().apply(pixel))
                );
                assert_eq!(
                    bits(prepared.with_controls(&tone).apply(pixel)),
                    bits(expected)
                );
            }
        }
    }

    #[test]
    fn signed_colour_changes_nothing_without_negative_channels() {
        // A Saturation or Vibrance boost can push a colour out of the gamut,
        // which signed colour keeps; a cut cannot.
        let mut tone = with(|t| {
            t.contrast = 40.0;
            t.highlights = -30.0;
            t.shadows = 25.0;
            t.blacks = -20.0;
            t.saturation = -35.0;
            t.colour_mixer.hue[0] = 30.0;
            t.colour_mixer.saturation[4] = 60.0;
            t.colour_mixer.luminance[2] = -40.0;
        });
        let pixels = [
            [0.18; 3],
            [0.6, 0.2, 0.05],
            [0.02, 0.3, 0.9],
            [4.0, 2.0, 0.0],
            [0.0; 3],
        ];
        for black_white in [false, true] {
            tone.black_white.enabled = black_white;
            let (old, new) = (tone.prepare(), tone.prepare_for(Some(ToneCurve::BASE_V19)));
            assert!(new.is_signed() && !old.is_signed());
            for rgb in pixels {
                assert_eq!(old.apply(rgb), new.apply(rgb), "{rgb:?}");
            }
        }
    }

    #[test]
    fn signed_colour_keeps_a_negative_channel_through_the_controls() {
        let tone = with(|t| {
            t.contrast = 40.0;
            t.blacks = 30.0;
            t.saturation = 30.0;
            t.colour_mixer.luminance[5] = 40.0;
        });
        let rgb = [0.05, 0.15, 0.6].map(|v| v - 0.08);
        let old = tone.prepare().apply(rgb);
        let new = tone.prepare_for(Some(ToneCurve::BASE_V19)).apply(rgb);
        assert!(old.iter().all(|v| *v >= 0.0), "{old:?}");
        assert!(new[0] < 0.0, "{new:?}");
        assert!(new[2] > new[1] && new[1] > new[0], "{new:?}");
    }

    /// OkLab hue in degrees.
    fn oklab_hue(rgb: [f32; 3]) -> f32 {
        let lab = crate::output_space::oklab_of(rgb);
        lab[2].atan2(lab[1]).to_degrees()
    }

    fn hue_turn(a: f32, b: f32) -> f32 {
        (a - b + 180.0).rem_euclid(360.0) - 180.0
    }

    /// Strong colours at 36 hues, three strengths and three brightnesses.
    fn hue_sweep() -> Vec<[f32; 3]> {
        let mut pixels = Vec::new();
        for step in 0..36 {
            let h = step as f32 / 6.0;
            let pure = [0.0, 4.0, 2.0].map(|offset: f32| {
                let d = (h + offset).rem_euclid(6.0);
                ((d - 3.0).abs() - 1.0).clamp(0.0, 1.0)
            });
            for strength in [1.0, 0.7, 0.4] {
                for bright in [0.1, 0.35, 0.8] {
                    pixels.push(pure.map(|v| bright * (1.0 - strength + strength * v)));
                }
            }
        }
        pixels
    }

    #[test]
    fn signed_saturation_keeps_hue_beyond_the_gamut() {
        // A deep orange poppy: Saturation +50 pushes its blue below 0, and
        // the line from grey then bends towards yellow in hue.
        let poppy = [0.43, 0.13, 0.0];
        let boost = with(|t| t.saturation = 50.0).prepare_for(Some(ToneCurve::BASE_V19));
        let out = boost.apply(poppy);
        assert!(out[2] < 0.0, "{out:?}");
        let turn = hue_turn(oklab_hue(out), oklab_hue(poppy));
        assert!(turn.abs() < 0.1, "poppy turned {turn} degrees: {out:?}");

        let settings = [
            (50.0, 0.0),
            (100.0, 0.0),
            (0.0, 50.0),
            (0.0, 100.0),
            (50.0, 50.0),
        ];
        for (saturation, vibrance) in settings {
            let tone = with(|t| {
                t.saturation = saturation;
                t.vibrance = vibrance;
            });
            let (old, new) = (tone.prepare(), tone.prepare_for(Some(ToneCurve::BASE_V19)));
            for rgb in hue_sweep() {
                let out = new.apply(rgb);
                if out.iter().all(|v| *v >= 0.0) {
                    assert_eq!(out, old.apply(rgb), "{rgb:?} {saturation} {vibrance}");
                    continue;
                }
                // Inside the gamut the boost turns hue a little, as in
                // process 18; beyond the gamut's edge it turns no further.
                // The edge is the last step of a gentler boost that stays
                // inside.
                let edge = (0..=400)
                    .map(|step| {
                        let k = step as f32 / 400.0;
                        with(|t| {
                            t.saturation = saturation * k;
                            t.vibrance = vibrance * k;
                        })
                        .prepare_for(Some(ToneCurve::BASE_V19))
                        .apply(rgb)
                    })
                    .take_while(|step| step.iter().all(|v| *v >= 0.0))
                    .last()
                    .unwrap();
                let turn = hue_turn(oklab_hue(out), oklab_hue(edge));
                assert!(
                    turn.abs() < 0.5,
                    "{rgb:?} turned {turn} degrees past the edge at {saturation} {vibrance}: {out:?}"
                );
            }
        }
    }

    #[test]
    fn signed_saturation_is_continuous_across_the_gamut_edge() {
        for rgb in hue_sweep()
            .into_iter()
            .chain([[0.43, 0.13, 0.0], [0.2, 0.1, -0.02]])
        {
            let mut last = rgb;
            for step in 1..=200 {
                let tone = with(|t| t.saturation = step as f32 * 0.5);
                let out = tone.prepare_for(Some(ToneCurve::BASE_V19)).apply(rgb);
                let (a, b) = (
                    crate::output_space::oklab_of(out),
                    crate::output_space::oklab_of(last),
                );
                let jump = (0..3).map(|i| (a[i] - b[i]).abs()).fold(0.0, f32::max);
                assert!(
                    jump < 0.02,
                    "{rgb:?} jumps {jump} at saturation {}",
                    step as f32 * 0.5
                );
                last = out;
            }
        }
    }
}
