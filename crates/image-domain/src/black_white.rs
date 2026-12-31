//! Black & white with a filtered (channel-mix) conversion (#130).
//!
//! The conversion turns exposed scene-linear RGB (linear sRGB primaries,
//! D65, after white balance and exposure) into one grey value per pixel, in
//! the final pass before the tone controls and the base tone curve, so those
//! shape the grey image like any other and white balance still steers which
//! colours read light or dark. It is the project's own design from first
//! principles:
//!
//! 1. **Split the pixel into a neutral and a chromatic part.** With
//!    `low = min(r, g, b)`, `x = low·(1, 1, 1) + (high − low)·u`, where the
//!    *pure hue* `u` has its largest channel 1 and its smallest 0. Its
//!    BT.709 luminance is `Y = low + (Y − low)`: `low` from the neutral part
//!    and `Y − low` from the chromatic one.
//! 2. **Scale only the chromatic part:** `grey = low + (Y − low)·gain(h)`.
//!    Neutral pixels (`Y = low`) keep their luminance whatever the mix, so
//!    grey cards, white and black stay put and the result is continuous as
//!    saturation falls to zero (where the hue is undefined, `Y − low` is 0).
//!    The grey is linear in the pixel, so it scales with exposure exactly
//!    and is never negative (`gain > 0`).
//! 3. **Eight hue sliders.** The hue `h` is the hexcone hue of the linear
//!    pixel, in sectors `[0, 6)` (red 0, yellow 1, green 2, aqua 3, blue 4,
//!    magenta 5). The sliders sit at red, orange, yellow, green, aqua, blue,
//!    purple and magenta ([`MIX_CENTRES`]): the six hexcone vertices, plus
//!    orange and purple at the linear position of sRGB's half-way colours
//!    (`#ff8000` and `#8000ff`, display-encoded 0.5 decoded to linear
//!    [`HALF_STEP`]). Slider value `s ∈ [−100, 100]` is a gain of
//!    `2^(4·s/100)` on its colour's chromatic luminance: ±100 is ±4 stops
//!    ([`MIX_RANGE_STOPS`]).
//! 4. **Tent windows, weighted by luminance.** Between two neighbouring
//!    centres `i` and `j`, at fraction `t` of the way, the gain is the
//!    average of their gains weighted by the tent `(1 − t, t)` times the
//!    luminance of their pure colours ([`MIX_LUMINANCE`]):
//!    `gain = ((1 − t)·Lᵢ·gᵢ + t·Lⱼ·gⱼ) / ((1 − t)·Lᵢ + t·Lⱼ)`.
//!    Each slider's influence fades continuously to nothing at its
//!    neighbours' centres, equal sliders give that gain everywhere, and all
//!    zero is plain BT.709 luminance. Because the pure hue `u(h)` is linear
//!    in `h` within a hexcone sector, this weighting reproduces *any* 3×3
//!    channel mix `grey = w·x` with `Σw = 1` exactly at every hue once the
//!    sliders hold `log2(w·uᵢ / L·uᵢ) / 4` (the filtered over the plain
//!    luminance of each centre's pure colour). Smoothstep (C¹) windows were
//!    tried and rejected: they miss a filter by up to 1.5 stops on
//!    saturated blues and flatten the response around each centre.
//!
//! The filter presets ([`BlackWhiteFilter`]) are such channel mixes: a
//! coloured filter over the lens passes each of the red, green and blue
//! bands by its own transmittance `T`, and exposure compensation keeps
//! neutrals unchanged, so `w = L∘T / (L·T)`. The `T` values are this
//! project's coarse three-band approximations of the classic filter
//! colours, not measured data; the preset slider values are derived from
//! them (rounded to whole slider steps), which the tests pin.
//!
//! The CPU evaluation here and `display.wgsl` in `viewport-renderer` use the
//! same [`BlackWhite::uniform`] gains, constants and operation order.

use crate::tone::{LUMINANCE, stage_input};

/// Linear value of sRGB's display-encoded 0.5: where orange and purple sit
/// between red and yellow, and between blue and magenta.
pub const HALF_STEP: f32 = 0.214_041_14;

/// The slider hues' positions on the linear hexcone, in sectors: red,
/// orange, yellow, green, aqua, blue, purple, magenta.
pub const MIX_CENTRES: [f32; 8] = [0.0, HALF_STEP, 1.0, 2.0, 3.0, 4.0, 4.0 + HALF_STEP, 5.0];

/// The BT.709 luminance of each slider hue's pure colour (largest channel
/// 1, smallest 0).
pub const MIX_LUMINANCE: [f32; 8] = [
    LUMINANCE[0],
    LUMINANCE[0] + LUMINANCE[1] * HALF_STEP,
    LUMINANCE[0] + LUMINANCE[1],
    LUMINANCE[1],
    LUMINANCE[1] + LUMINANCE[2],
    LUMINANCE[2],
    LUMINANCE[2] + LUMINANCE[0] * HALF_STEP,
    LUMINANCE[0] + LUMINANCE[2],
];

/// The slider hues' names, in slider order.
pub const MIX_HUES: [&str; 8] = [
    "red", "orange", "yellow", "green", "aqua", "blue", "purple", "magenta",
];

/// Stops of gain on a colour's chromatic luminance at slider ±100.
pub const MIX_RANGE_STOPS: f32 = 4.0;

/// The black & white treatment and its per-hue luminance mix.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BlackWhite {
    /// Whether the photo is converted to black & white. While off, the mix
    /// is kept but does nothing.
    pub enabled: bool,
    /// The slider values, `-100..=100`, in [`MIX_HUES`] order.
    pub mix: [f32; 8],
}

impl BlackWhite {
    pub const MIN: f32 = -100.0;
    pub const MAX: f32 = 100.0;

    /// Colour: the conversion is skipped.
    pub const OFF: Self = Self {
        enabled: false,
        mix: [0.0; 8],
    };

    /// Black & white with the neutral (unfiltered) mix: BT.709 luminance.
    pub const NEUTRAL: Self = Self {
        enabled: true,
        mix: [0.0; 8],
    };

    pub const fn is_off(&self) -> bool {
        !self.enabled
    }

    /// The constants the shaders evaluate, as three `vec4<f32>`: the eight
    /// slider gains `2^(4·s/100)` in [`MIX_HUES`] order, then
    /// `[enabled, 0, 0, 0]`. Values are clamped into range and non-finite
    /// values treated as 0.
    pub fn uniform(&self) -> [f32; 12] {
        let mut uniform = [0.0; 12];
        for (gain, value) in uniform.iter_mut().zip(self.mix) {
            *gain = mix_gain(value);
        }
        uniform[8] = if self.enabled { 1.0 } else { 0.0 };
        uniform
    }

    /// The conversion on one exposed scene-linear pixel; the pixel itself
    /// while off.
    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        if self.is_off() {
            return rgb;
        }
        // Only the two sliders around the pixel's hue are evaluated, so a
        // CPU render does not recompute all eight gains per pixel.
        self.apply_with(rgb, false)
    }

    /// [`Self::apply`], reading a pixel's negative channels too when
    /// colour is `signed` (process 19). The grey itself is never negative.
    pub(crate) fn apply_with(&self, rgb: [f32; 3], signed: bool) -> [f32; 3] {
        if self.is_off() {
            return rgb;
        }
        [grey_with(|index| mix_gain(self.mix[index]), rgb, signed); 3]
    }
}

/// A slider value's gain on its colour's chromatic luminance.
fn mix_gain(value: f32) -> f32 {
    let value = if value.is_finite() {
        value.clamp(BlackWhite::MIN, BlackWhite::MAX)
    } else {
        0.0
    };
    (MIX_RANGE_STOPS * value / BlackWhite::MAX).exp2()
}

/// The hexcone hue of a pixel with `high > low`, in sectors `[0, 6)`.
pub(crate) fn hue(x: [f32; 3], high: f32, low: f32) -> f32 {
    let chroma = high - low;
    if x[0] >= high {
        let h = (x[1] - x[2]) / chroma;
        if h < 0.0 { h + 6.0 } else { h }
    } else if x[1] >= high {
        2.0 + (x[2] - x[0]) / chroma
    } else {
        4.0 + (x[0] - x[1]) / chroma
    }
}

/// The mix's gain at hue `h`: the tent- and luminance-weighted average of
/// the two neighbouring sliders' gains.
fn gain_at(gains: impl Fn(usize) -> f32, h: f32) -> f32 {
    let mut index = 7;
    while index > 0 && h < MIX_CENTRES[index] {
        index -= 1;
    }
    let next = (index + 1) % 8;
    let end = if next == 0 { 6.0 } else { MIX_CENTRES[next] };
    let t = ((h - MIX_CENTRES[index]) / (end - MIX_CENTRES[index])).clamp(0.0, 1.0);
    let a = (1.0 - t) * MIX_LUMINANCE[index];
    let b = t * MIX_LUMINANCE[next];
    (a * gains(index) + b * gains(next)) / (a + b)
}

fn grey_with(gains: impl Fn(usize) -> f32, rgb: [f32; 3], signed: bool) -> f32 {
    // NaN maps to 0, like the GPU's clamp in practice.
    let x = stage_input(rgb, signed);
    let high = x[0].max(x[1]).max(x[2]);
    let low = x[0].min(x[1]).min(x[2]);
    let luminance = x[0] * LUMINANCE[0] + x[1] * LUMINANCE[1] + x[2] * LUMINANCE[2];
    if high <= low {
        return if signed {
            luminance.max(0.0)
        } else {
            luminance
        };
    }
    let gain = gain_at(gains, hue(x, high, low));
    (low + (luminance - low) * gain).max(0.0)
}

/// A black & white filter preset: a classic coloured lens filter simulated
/// as a channel mix (see the module documentation). A preset only sets the
/// mix sliders; it is not stored, and a mix shows as a preset exactly when
/// its sliders hold that preset's values.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum BlackWhiteFilter {
    /// No filter: plain BT.709 luminance.
    Neutral,
    /// Deep red (in the spirit of a Wratten 25): dark, dramatic skies,
    /// light skin and foliage darkened.
    Red,
    /// Orange (Wratten 21-like): darker skies, smoother skin.
    Orange,
    /// Yellow (Wratten 8-like): a gentle darkening of blue skies.
    Yellow,
    /// Yellow-green (Wratten 11-like): lighter foliage, darker reds and skin.
    Green,
    /// Blue (Wratten 47-like): light skies, dark reds and skin.
    Blue,
}

impl BlackWhiteFilter {
    /// Every preset, in menu order.
    pub const ALL: [Self; 6] = [
        Self::Neutral,
        Self::Red,
        Self::Orange,
        Self::Yellow,
        Self::Green,
        Self::Blue,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Neutral => "neutral",
            Self::Red => "red",
            Self::Orange => "orange",
            Self::Yellow => "yellow",
            Self::Green => "green",
            Self::Blue => "blue",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Neutral => "Neutral",
            Self::Red => "Red Filter",
            Self::Orange => "Orange Filter",
            Self::Yellow => "Yellow Filter",
            Self::Green => "Green Filter",
            Self::Blue => "Blue Filter",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|filter| filter.id() == id)
    }

    /// The filter's red, green and blue band transmittances (this
    /// project's three-band approximation; neutral is clear glass).
    pub const fn transmittance(self) -> [f64; 3] {
        match self {
            Self::Neutral => [1.0, 1.0, 1.0],
            Self::Red => [1.0, 0.08, 0.02],
            Self::Orange => [1.0, 0.35, 0.03],
            Self::Yellow => [1.0, 0.85, 0.15],
            Self::Green => [0.3, 1.0, 0.25],
            Self::Blue => [0.05, 0.25, 1.0],
        }
    }

    /// The mix sliders the preset sets, derived from
    /// [`Self::transmittance`] (pinned by the tests).
    pub const fn mix(self) -> [f32; 8] {
        match self {
            Self::Neutral => [0.0; 8],
            Self::Red => [47.0, 30.0, 3.0, -44.0, -47.0, -94.0, 14.0, 37.0],
            Self::Orange => [28.0, 16.0, 3.0, -10.0, -13.0, -99.0, -5.0, 17.0],
            Self::Yellow => [7.0, 4.0, 2.0, 1.0, -2.0, -62.0, -20.0, -2.0],
            Self::Green => [-35.0, -11.0, 2.0, 8.0, 6.0, -42.0, -39.0, -37.0],
            Self::Blue => [-60.0, -24.0, -9.0, -2.0, 7.0, 48.0, 32.0, 4.0],
        }
    }

    /// The preset whose sliders `mix` holds exactly, if any.
    pub fn matching(mix: &[f32; 8]) -> Option<Self> {
        Self::ALL.into_iter().find(|filter| filter.mix() == *mix)
    }

    /// The black & white treatment with this preset's mix.
    pub const fn black_white(self) -> BlackWhite {
        BlackWhite {
            enabled: true,
            mix: self.mix(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tone::TONE_INPUT_MAX;

    fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }

    fn decode(value: f64) -> f64 {
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    }

    /// The linear pure colour at display (sRGB-encoded) hexcone hue
    /// `degrees`: largest channel 1, smallest 0.
    fn pure(degrees: f64) -> [f64; 3] {
        let h = degrees.rem_euclid(360.0) / 60.0;
        let sector = h.floor() as usize;
        let up = decode(h - h.floor());
        let down = decode(1.0 - (h - h.floor()));
        match sector {
            0 => [1.0, up, 0.0],
            1 => [down, 1.0, 0.0],
            2 => [0.0, 1.0, up],
            3 => [0.0, down, 1.0],
            4 => [up, 0.0, 1.0],
            _ => [1.0, 0.0, down],
        }
    }

    const DISPLAY_HUES: [f64; 8] = [0.0, 30.0, 60.0, 120.0, 180.0, 240.0, 270.0, 300.0];

    fn as_f32(rgb: [f64; 3]) -> [f32; 3] {
        rgb.map(|value| value as f32)
    }

    fn luminance64(rgb: [f64; 3]) -> f64 {
        LUMINANCE
            .iter()
            .zip(rgb)
            .map(|(weight, value)| f64::from(*weight) * value)
            .sum()
    }

    /// The exposure-compensated channel mix of `filter`.
    fn filter_weights(filter: BlackWhiteFilter) -> [f64; 3] {
        let transmittance = filter.transmittance();
        let weighted: [f64; 3] =
            std::array::from_fn(|channel| f64::from(LUMINANCE[channel]) * transmittance[channel]);
        let total: f64 = weighted.iter().sum();
        weighted.map(|weight| weight / total)
    }

    #[test]
    fn the_centres_and_their_luminances_are_the_named_colours() {
        assert!((f64::from(HALF_STEP) - decode(0.5)).abs() < 1e-7);
        for (index, degrees) in DISPLAY_HUES.into_iter().enumerate() {
            let colour = as_f32(pure(degrees));
            let high = colour[0].max(colour[1]).max(colour[2]);
            let low = colour[0].min(colour[1]).min(colour[2]);
            assert!(
                (hue(colour, high, low) - MIX_CENTRES[index]).abs() < 1e-6,
                "{}",
                MIX_HUES[index]
            );
            assert!((dot(colour, LUMINANCE) - MIX_LUMINANCE[index]).abs() < 1e-6);
        }
    }

    #[test]
    fn off_is_exactly_the_identity_and_on_is_grey() {
        for pixel in [[0.0, 0.0, 0.0], [0.3, 0.1, 0.05], [7.0, 2.0, 0.0001]] {
            assert_eq!(BlackWhite::OFF.apply(pixel), pixel);
            let mixed = BlackWhite {
                enabled: false,
                mix: [100.0; 8],
            };
            assert_eq!(
                mixed.apply(pixel),
                pixel,
                "a stored mix does nothing while off"
            );
            let grey = BlackWhiteFilter::Red.black_white().apply(pixel);
            assert!(grey[0] == grey[1] && grey[1] == grey[2], "{grey:?}");
        }
        assert_eq!(BlackWhite::default(), BlackWhite::OFF);
        assert_eq!(BlackWhite::OFF.uniform()[8], 0.0);
        assert_eq!(BlackWhite::NEUTRAL.uniform(), {
            let mut expected = [1.0; 12];
            expected[9..].fill(0.0);
            expected
        });
    }

    #[test]
    fn the_neutral_mix_is_luminance_and_neutrals_ignore_the_mix() {
        for degrees in (0..360).map(f64::from) {
            for saturation in [0.1, 0.5, 1.0] {
                let colour =
                    as_f32(pure(degrees).map(|value| 0.4 * (1.0 - saturation * (1.0 - value))));
                let grey = BlackWhite::NEUTRAL.apply(colour)[0];
                let luminance = dot(colour, LUMINANCE);
                assert!(
                    (grey - luminance).abs() <= 1e-6,
                    "{degrees}: {grey} vs {luminance}"
                );
            }
        }
        for filter in BlackWhiteFilter::ALL {
            for level in [0.0, 0.01, 0.18, 1.0, 40.0] {
                let grey = filter.black_white().apply([level; 3])[0];
                assert!((grey - level).abs() <= level * 1e-6, "{filter:?} {level}");
            }
        }
    }

    #[test]
    fn equal_sliders_scale_every_colours_chromatic_luminance_alike() {
        let lifted = BlackWhite {
            enabled: true,
            mix: [25.0; 8],
        };
        for degrees in (0..360).step_by(7).map(f64::from) {
            let colour = as_f32(pure(degrees).map(|value| 0.1 + 0.3 * value));
            let low = colour[0].min(colour[1]).min(colour[2]);
            let chromatic = dot(colour, LUMINANCE) - low;
            let grey = lifted.apply(colour)[0];
            assert!(
                ((grey - low) / chromatic - 2.0).abs() < 1e-4,
                "{degrees}: +25 is one stop"
            );
        }
    }

    /// The presets' sliders are their filters' channel mixes, derived as the
    /// module documentation says and rounded to whole steps.
    #[test]
    fn the_presets_are_derived_from_their_filters() {
        for filter in BlackWhiteFilter::ALL {
            let weights = filter_weights(filter);
            let derived: [f32; 8] = std::array::from_fn(|index| {
                let colour = pure(DISPLAY_HUES[index]);
                let filtered: f64 = weights.iter().zip(colour).map(|(w, c)| w * c).sum();
                let stops = (filtered / luminance64(colour)).log2();
                (100.0 * stops / f64::from(MIX_RANGE_STOPS))
                    .round()
                    .clamp(-100.0, 100.0) as f32
            });
            assert_eq!(filter.mix(), derived, "{filter:?}");
            assert_eq!(BlackWhiteFilter::matching(&derived), Some(filter));
            assert_eq!(BlackWhiteFilter::from_id(filter.id()), Some(filter));
        }
        assert_eq!(BlackWhiteFilter::matching(&[1.0; 8]), None);
    }

    /// Tent windows weighted by luminance reproduce each filter's channel
    /// mix at every hue and saturation, to within the presets' rounding.
    #[test]
    fn every_preset_reproduces_its_filter_at_every_hue() {
        for filter in BlackWhiteFilter::ALL {
            let weights = filter_weights(filter);
            let mut worst = 0.0_f64;
            for step in 0..3600 {
                let degrees = f64::from(step) / 10.0;
                for saturation in [0.3, 1.0] {
                    let colour = pure(degrees).map(|value| 1.0 - saturation * (1.0 - value));
                    let expected: f64 = weights.iter().zip(colour).map(|(w, c)| w * c).sum();
                    let grey = f64::from(filter.black_white().apply(as_f32(colour))[0]);
                    worst = worst.max((grey / expected).log2().abs());
                }
            }
            assert!(
                worst < 0.03,
                "{filter:?} misses its filter by {worst} stops"
            );
        }
    }

    #[test]
    fn a_slider_moves_its_own_hue_most_and_fades_to_its_neighbours() {
        let shift = |index: usize, degrees: f64| {
            let mut mix = [0.0; 8];
            mix[index] = 100.0;
            let colour = as_f32(pure(degrees).map(|value| 0.05 + 0.4 * value));
            let plain = BlackWhite::NEUTRAL.apply(colour)[0];
            (BlackWhite { enabled: true, mix }.apply(colour)[0] / plain).log2()
        };
        // Green at its own hue, half-way to aqua and at aqua's centre.
        let green = 3;
        assert!(shift(green, 120.0) > 2.0);
        assert!(shift(green, 150.0) > 0.5 && shift(green, 150.0) < shift(green, 120.0));
        assert!(shift(green, 180.0).abs() < 1e-5);
        assert!(shift(green, 60.0).abs() < 1e-5);
        // Continuous in hue: no jumps between hues 0.01° apart, even at
        // the steepest (a +100 slider next to a narrow orange or purple
        // window).
        for (index, hue) in MIX_HUES.iter().enumerate() {
            let mut previous = shift(index, 0.0);
            for step in 1..=36_000 {
                let next = shift(index, f64::from(step) / 100.0);
                assert!((next - previous).abs() < 0.03, "{hue} at {step}");
                previous = next;
            }
        }
    }

    #[test]
    fn the_red_filter_darkens_skies_and_lightens_reds() {
        let red = BlackWhiteFilter::Red.black_white();
        let sky = [0.05, 0.1, 0.4];
        let brick = [0.4, 0.12, 0.06];
        let plain = |rgb| BlackWhite::NEUTRAL.apply(rgb)[0];
        assert!(red.apply(sky)[0] < 0.6 * plain(sky));
        assert!(red.apply(brick)[0] > 1.3 * plain(brick));
        let blue = BlackWhiteFilter::Blue.black_white();
        assert!(blue.apply(sky)[0] > plain(sky));
        assert!(blue.apply(brick)[0] < plain(brick));
    }

    #[test]
    fn grey_is_linear_in_exposure_and_stays_finite() {
        let mix = BlackWhite {
            enabled: true,
            mix: [100.0, -100.0, 50.0, -50.0, 100.0, -100.0, 30.0, -30.0],
        };
        let pixel = [0.3, 0.12, 0.2];
        let base = mix.apply(pixel)[0];
        for scale in [0.25, 2.0, 16.0] {
            let scaled = mix.apply(pixel.map(|value| value * scale))[0];
            assert!((scaled / (base * scale) - 1.0).abs() < 1e-5);
        }
        for pixel in [
            [f32::MAX, 0.0, f32::INFINITY],
            [-1.0, f32::NAN, 0.5],
            [TONE_INPUT_MAX; 3],
            [1e-30, 0.0, 0.0],
        ] {
            let grey = mix.apply(pixel)[0];
            assert!(grey.is_finite() && grey >= 0.0, "{pixel:?} -> {grey}");
        }
        let wild = BlackWhite {
            enabled: true,
            mix: [f32::NAN, f32::INFINITY, 400.0, -400.0, 0.0, 0.0, 0.0, 0.0],
        };
        let uniform = wild.uniform();
        assert_eq!(uniform[0], 1.0);
        assert_eq!(uniform[1], 1.0);
        assert_eq!(uniform[2], 16.0);
        assert_eq!(uniform[3], 1.0 / 16.0);
    }
}
