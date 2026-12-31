//! The base tone curve: the default look applied in the final pass (#55).
//!
//! The curve maps exposed scene-linear RGB (linear sRGB primaries, D65) to
//! display-linear RGB in `[0, 1)`, before the sRGB display encoding. It is
//! the project's own design, made of three parts:
//!
//! 1. **Lift and contrast** on one channel value `x ≥ 0`:
//!    `lift(x) = g·x·((x + k) / (m + k))^(c − 1)` with `g = pivot_output / m`.
//!    The pivot `m` (scene mid grey) maps to `pivot_output`, so mid tones
//!    brighten by `log2(g)` stops. The log-log slope rises smoothly from 1
//!    deep in the shadows (a gentle toe that keeps black at 0 and lifts
//!    shadows less than mid tones) to `c` above the knee `k`.
//! 2. **Shoulder:** `shoulder(y) = y / (1 + y³)^(1/3)`, a smooth p-norm soft
//!    clip (Reinhard's `y / (1 + y)` generalised to `p = 3`). It is the
//!    identity near black, rolls highlights towards white and reaches it
//!    only asymptotically, so nothing hard-clips. `tone = shoulder ∘ lift`
//!    is smooth, strictly increasing and maps `[0, ∞)` onto `[0, 1)`.
//! 3. **Colour:** the curve is applied to each pixel's largest and smallest
//!    channel, and the pixel's channels are mapped by the affine map between
//!    them. Hue is preserved exactly while saturation follows the curve's
//!    contrast (slightly richer mid tones, paler highlights). Near white the
//!    other channels then rise towards the largest one, weighted by
//!    `w = clamp((tone(Y) − d) / (1 − d), 0, 1)²` for the scene luminance `Y`
//!    (BT.709 weights), so very bright coloured light burns out to neutral
//!    white. Lifting towards the largest channel, rather than pulling
//!    towards luminance, keeps every output channel non-decreasing as
//!    exposure rises.
//!
//! The CPU evaluation here and the WGSL in `viewport-renderer` use the same
//! [`ToneCurve::uniform`] constants and the same operation order.

use crate::process::ProcessVersion;

/// BT.709 luminance weights of the linear sRGB working space.
pub const LUMINANCE: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// The largest input the curve distinguishes (the RGBA16F maximum). Larger
/// exposed values are clamped first, which keeps every intermediate finite.
pub const TONE_INPUT_MAX: f32 = 65_504.0;

/// A parametric base tone curve. See the module documentation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToneCurve {
    /// Scene-linear pivot `m` (mid grey).
    pub pivot: f32,
    /// Display-linear value of the pivot before the shoulder.
    pub pivot_output: f32,
    /// Log-log slope `c` above the knee.
    pub contrast: f32,
    /// Scene-linear knee `k` where the contrast fades in.
    pub knee: f32,
    /// Display-linear level `d` where highlights start to desaturate.
    pub desaturation_start: f32,
    /// Process 19: colour keeps its sign through the tone and colour
    /// controls and this curve, and the display encoding compresses it
    /// softly into the output gamut instead of clipping each channel
    /// ([`crate::compress_display_gamut`]). Pixels with no negative channel
    /// go through the curve exactly as before.
    pub signed: bool,
}

impl ToneCurve {
    /// The base curve of [`ProcessVersion::V4`]: mid grey `0.18` displays at
    /// about `0.336` (+0.9 stop, sRGB 157/255), deep shadows gain about
    /// +0.36 stop, raw clip (`1.0`) displays at about 0.98 and reconstructed
    /// highlights above it roll towards white.
    pub const BASE_V4: Self = Self {
        pivot: 0.18,
        pivot_output: 0.34,
        contrast: 1.2,
        knee: 0.03,
        desaturation_start: 0.8,
        signed: false,
    };

    /// The base curve of [`ProcessVersion::V19`]: [`Self::BASE_V4`] with
    /// signed colour ([`Self::signed`]).
    pub const BASE_V19: Self = Self {
        signed: true,
        ..Self::BASE_V4
    };

    /// The tone curve a process applies in the final pass. Processes 1 to 3
    /// have none: exposed scene-linear values are clipped by the display
    /// encoding alone.
    #[deny(clippy::wildcard_enum_match_arm)]
    pub const fn for_process(process: ProcessVersion) -> Option<Self> {
        match process {
            ProcessVersion::V1 | ProcessVersion::V2 | ProcessVersion::V3 => None,
            ProcessVersion::V4
            | ProcessVersion::V5
            | ProcessVersion::V6
            | ProcessVersion::V7
            | ProcessVersion::V8
            | ProcessVersion::V9
            | ProcessVersion::V10
            | ProcessVersion::V11
            | ProcessVersion::V12
            | ProcessVersion::V13
            | ProcessVersion::V14
            | ProcessVersion::V15
            | ProcessVersion::V16
            | ProcessVersion::V17
            | ProcessVersion::V18 => Some(Self::BASE_V4),
            ProcessVersion::V19 => Some(Self::BASE_V19),
        }
    }

    /// The constants the shaders evaluate, as two `vec4<f32>`:
    /// `[g, c − 1, k, 1 / (m + k)]` and `[d, 1 / (1 − d), 1, s]` (the third
    /// value marks the curve as enabled, `s` is 1 for signed colour).
    pub fn uniform(self) -> [f32; 8] {
        [
            self.pivot_output / self.pivot,
            self.contrast - 1.0,
            self.knee,
            1.0 / (self.pivot + self.knee),
            self.desaturation_start,
            1.0 / (1.0 - self.desaturation_start),
            1.0,
            if self.signed { 1.0 } else { 0.0 },
        ]
    }

    /// Whether a final pass with `curve` carries signed colour
    /// ([`Self::signed`]); processes without a curve never do.
    pub fn is_signed(curve: Option<Self>) -> bool {
        curve.is_some_and(|curve| curve.signed)
    }

    /// The curve on one value, from exposed scene-linear to display-linear.
    pub fn tone(self, value: f32) -> f32 {
        tone_with(&self.uniform(), value.clamp(0.0, TONE_INPUT_MAX))
    }

    /// The whole curve on one exposed scene-linear pixel, giving
    /// display-linear RGB in `[0, 1)`.
    pub fn apply(self, rgb: [f32; 3]) -> [f32; 3] {
        let constants = self.uniform();
        if self.signed {
            let x = rgb.map(|value| value.clamp(-TONE_INPUT_MAX, TONE_INPUT_MAX));
            let low = x[0].min(x[1]).min(x[2]);
            if low < 0.0 {
                let luminance = x[0] * LUMINANCE[0] + x[1] * LUMINANCE[1] + x[2] * LUMINANCE[2];
                if luminance > 0.0 {
                    return signed_with(&constants, x, low, luminance);
                }
            }
        }
        let x = rgb.map(|value| value.clamp(0.0, TONE_INPUT_MAX));
        let high = x[0].max(x[1]).max(x[2]);
        let low = x[0].min(x[1]).min(x[2]);
        let tone_high = tone_with(&constants, high);
        let tone_low = tone_with(&constants, low);
        let mapped = if high > low {
            let slope = (tone_high - tone_low) / (high - low);
            x.map(|value| tone_low + (value - low) * slope)
        } else {
            [tone_high; 3]
        };
        // Luminance never exceeds the largest channel, so below the
        // desaturation start the weight is zero and tone(Y) is skipped.
        if tone_high <= constants[4] {
            return mapped;
        }
        let luminance = x[0] * LUMINANCE[0] + x[1] * LUMINANCE[1] + x[2] * LUMINANCE[2];
        let ramp =
            ((tone_with(&constants, luminance) - constants[4]) * constants[5]).clamp(0.0, 1.0);
        let weight = ramp * ramp;
        mapped.map(|value| value * (1.0 - weight) + tone_high * weight)
    }
}

/// The curve on a pixel with a negative channel and positive luminance:
/// the pixel is moved towards grey at the same luminance until its smallest
/// channel is 0, that point goes through the curve as usual, and the part
/// beyond it follows with the same slope, so the sign is kept.
fn signed_with(constants: &[f32; 8], x: [f32; 3], low: f32, luminance: f32) -> [f32; 3] {
    let scale = luminance / (luminance - low);
    let inside = x.map(|value| luminance + (value - luminance) * scale);
    let high = inside[0].max(inside[1]).max(inside[2]);
    let tone_high = tone_with(constants, high);
    let slope = tone_high / high;
    let mapped = x.map(|value| value * slope);
    if tone_high <= constants[4] {
        return mapped;
    }
    let ramp = ((tone_with(constants, luminance) - constants[4]) * constants[5]).clamp(0.0, 1.0);
    let weight = ramp * ramp;
    mapped.map(|value| value * (1.0 - weight) + tone_high * weight)
}

/// A final-pass stage's input: NaN to 0, then the tone input range, down
/// to 0 or, for signed colour ([`ToneCurve::signed`]), to its negative.
pub(crate) fn stage_input(rgb: [f32; 3], signed: bool) -> [f32; 3] {
    let floor = if signed { -TONE_INPUT_MAX } else { 0.0 };
    rgb.map(|value| {
        if value.is_nan() {
            0.0
        } else {
            value.clamp(floor, TONE_INPUT_MAX)
        }
    })
}

fn tone_with(constants: &[f32; 8], value: f32) -> f32 {
    let lifted = constants[0] * value * ((value + constants[2]) * constants[3]).powf(constants[1]);
    let cubed = lifted * lifted * lifted;
    lifted * (1.0 + cubed).powf(-1.0 / 3.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CURVE: ToneCurve = ToneCurve::BASE_V4;

    fn stops(value: f32) -> f32 {
        value.log2()
    }

    #[test]
    fn processes_four_and_later_have_the_base_curve() {
        for process in ProcessVersion::ALL {
            let expected = match process {
                _ if process < ProcessVersion::V4 => None,
                ProcessVersion::V19 => Some(ToneCurve::BASE_V19),
                _ => Some(ToneCurve::BASE_V4),
            };
            assert_eq!(
                ToneCurve::is_signed(ToneCurve::for_process(process)),
                process.has_signed_colour()
            );
            assert_eq!(ToneCurve::for_process(process), expected, "{process}");
        }
    }

    #[test]
    fn black_stays_black_and_white_is_approached_but_never_reached() {
        assert_eq!(CURVE.tone(0.0), 0.0);
        assert_eq!(CURVE.tone(-3.0), 0.0);
        assert_eq!(CURVE.apply([-1.0, 0.0, -0.5]), [0.0; 3]);
        for value in [1.0, 4.0, 1_000.0, TONE_INPUT_MAX, f32::MAX, f32::INFINITY] {
            let toned = CURVE.tone(value);
            assert!(toned.is_finite() && toned <= 1.0, "{value} -> {toned}");
        }
        assert!(CURVE.tone(4.0) > 0.998);
    }

    #[test]
    fn the_curve_is_smooth_and_strictly_increasing() {
        // -14 to +4 stops around mid grey (f32 resolves the output there),
        // in 1/200-stop steps.
        let inputs: Vec<f32> = (0..=3_600)
            .map(|step| 0.18 * 2_f32.powf(-14.0 + step as f32 * 0.005))
            .collect();
        let outputs: Vec<f32> = inputs.iter().map(|value| CURVE.tone(*value)).collect();
        let slopes: Vec<f32> = inputs
            .windows(2)
            .zip(outputs.windows(2))
            .map(|(x, y)| {
                assert!(y[1] > y[0], "not increasing at {}", x[1]);
                (stops(y[1]) - stops(y[0])) / (stops(x[1]) - stops(x[0]))
            })
            .collect();
        for (pair, input) in slopes.windows(2).zip(&inputs[1..]) {
            assert!(
                (pair[1] - pair[0]).abs() < 0.01,
                "slope jumps at {input}: {pair:?}"
            );
        }
    }

    #[test]
    fn mid_tones_lift_with_contrast_and_highlights_roll_off() {
        let mid = CURVE.tone(0.18);
        assert!((stops(mid / 0.18) - 0.9).abs() < 0.05, "mid grey {mid}");
        // Deep shadows lift less than mid tones: contrast rather than gain.
        let shadow_lift = stops(CURVE.tone(0.0005) / 0.0005);
        assert!(
            (0.2..0.5).contains(&shadow_lift),
            "shadow lift {shadow_lift}"
        );
        // Raw clip lands just under white; one stop under it keeps detail.
        assert!((0.97..0.99).contains(&CURVE.tone(1.0)));
        assert!((0.8..0.9).contains(&CURVE.tone(0.5)));
    }

    #[test]
    fn neutral_pixels_stay_neutral_and_hue_is_preserved() {
        let grey = CURVE.apply([0.2, 0.2, 0.2]);
        assert_eq!(grey, [CURVE.tone(0.2); 3]);
        // A mid-tone orange keeps the relative position of its middle
        // channel, so its hue does not drift towards yellow or red.
        let input = [0.30, 0.15, 0.05];
        let output = CURVE.apply(input);
        let position = |rgb: [f32; 3]| (rgb[1] - rgb[2]) / (rgb[0] - rgb[2]);
        assert!((position(output) - position(input)).abs() < 1e-5);
        assert!(output[0] > output[1] && output[1] > output[2]);
    }

    #[test]
    fn bright_coloured_light_ends_neutral() {
        // A warm lamp two stops above raw clip.
        let lamp = CURVE.apply([4.4, 4.0, 2.5]);
        let chroma = lamp.iter().copied().fold(0.0_f32, f32::max)
            - lamp.iter().copied().fold(1.0_f32, f32::min);
        assert!(chroma < 0.002, "lamp {lamp:?}");
        // A saturated mid tone is untouched by the desaturation.
        let red = CURVE.apply([0.25, 0.04, 0.03]);
        let toned = [0.25, 0.04, 0.03].map(|value| CURVE.tone(value));
        assert!((red[0] - toned[0]).abs() < 1e-6 && (red[2] - toned[2]).abs() < 1e-6);
    }

    #[test]
    fn more_exposure_never_darkens_a_channel() {
        let pixels = [
            [1.0, 0.05, 0.02],
            [0.02, 0.3, 1.0],
            [4.4, 4.0, 2.5],
            [0.6, 0.6, 0.1],
            [0.18, 0.18, 0.18],
            [2.0, 0.0, 0.0],
        ];
        for pixel in pixels {
            let mut previous = [0.0_f32; 3];
            for step in -40..=40 {
                let scale = 2.0_f32.powf(step as f32 / 8.0);
                let output = CURVE.apply(pixel.map(|value| value * scale));
                for channel in 0..3 {
                    assert!(
                        output[channel] >= previous[channel] - 1e-6,
                        "{pixel:?} at {scale}: {output:?} after {previous:?}"
                    );
                }
                previous = output;
            }
        }
    }

    #[test]
    fn the_signed_curve_matches_the_old_one_without_negative_channels() {
        let signed = ToneCurve::BASE_V19;
        for rgb in [
            [0.18; 3],
            [0.5, 0.2, 0.0],
            [3.0, 1.0, 0.4],
            [0.01, 0.02, 0.0],
            [0.0; 3],
        ] {
            assert_eq!(signed.apply(rgb), CURVE.apply(rgb), "{rgb:?}");
        }
    }

    #[test]
    fn the_signed_curve_keeps_the_sign_and_the_hue_direction() {
        let signed = ToneCurve::BASE_V19;
        let rgb = [0.4, 0.1, -0.05];
        let out = signed.apply(rgb);
        assert!(out[2] < 0.0, "{out:?}");
        // The old curve clips the negative channel, which moves the hue.
        assert_eq!(CURVE.apply(rgb), CURVE.apply([0.4, 0.1, 0.0]));
        // A pixel just inside the gamut and one just outside meet.
        let inside = signed.apply([0.4, 0.1, 1e-6]);
        let outside = signed.apply([0.4, 0.1, -1e-6]);
        for i in 0..3 {
            assert!(
                (inside[i] - outside[i]).abs() < 1e-4,
                "{inside:?} {outside:?}"
            );
        }
        // Negative luminance falls back to the clip.
        assert_eq!(
            signed.apply([-0.5, 0.05, 0.0]),
            CURVE.apply([-0.5, 0.05, 0.0])
        );
    }
}
