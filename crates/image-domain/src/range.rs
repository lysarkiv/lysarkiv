//! Range masks (#198, step 6): a weight from the pixel's own colour rather
//! than its position, for a mask component that selects by luminance or by
//! colour.
//!
//! Both read the *exposed* scene-linear pixel: after the photo's Exposure
//! and the lens vignetting correction, before any local edit, so the
//! weight never depends on what the masks themselves do and the global
//! tone controls, the curve and the look do not move it. The weight is a
//! function of the one pixel, so tiles and regions of a level are exact;
//! a binned level evaluates it on its binned pixel.
//!
//! - **Luminance** is CIE L* (`0..=100`) of the pixel's luminance `Y`
//!   (Rec. 709 / linear sRGB), clamped to `0..=100`. The weight is 1 from
//!   `low` to `high` and falls to 0 over [`LuminanceRange::ramp`] L*
//!   units on each side (smoothsteps), so `low` 0 and `high` 100 take
//!   every pixel.
//! - **Colour** works on OKLab (Björn Ottosson's published matrices on
//!   linear sRGB, with a signed cube root). The chroma `(a, b)` divided by
//!   the lightness `L` is invariant to any gain on the pixel, so neither
//!   Exposure nor vignetting moves a colour selection. The weight is 1
//!   within `radius` of the reference and falls to 0 over `ramp` beyond
//!   it, and fades out between OKLab L [`COLOUR_DARK`] and
//!   [`COLOUR_LIGHT`], where noise makes the hue meaningless.
//!
//! `mask.wgsl`'s `range_weight` mirrors [`RangeField::weight`] operation
//! for operation.

use crate::mask::smoothstep;
use crate::tone::LUMINANCE;

/// The L* ramp at feather 0, so a smoothstep never divides by zero.
pub const LUMINANCE_RAMP_MIN: f32 = 0.5;

/// The L* ramp added at feather 1.
pub const LUMINANCE_RAMP_SPAN: f32 = 30.0;

/// The chroma-to-lightness ratio of saturation 1.
pub const COLOUR_SATURATION_SCALE: f32 = 0.5;

/// The radius (in chroma-to-lightness units) of range 1.
pub const COLOUR_RADIUS_SCALE: f32 = 0.3;

/// The colour ramp at feather 0, and the ramp added at feather 1.
pub const COLOUR_RAMP_MIN: f32 = 0.01;
pub const COLOUR_RAMP_SPAN: f32 = 0.15;

/// OKLab lightness below which a colour range selects nothing, and above
/// which it is no longer faded.
pub const COLOUR_DARK: f32 = 0.02;
pub const COLOUR_LIGHT: f32 = 0.12;

/// The smallest lightness a chroma is divided by.
const COLOUR_LIGHTNESS_FLOOR: f32 = 0.05;

/// Linear sRGB to OKLab's cone responses (rows), then their cube roots to
/// L, a and b.
const OKLAB_LMS: [[f32; 3]; 3] = [
    [0.412_221_46, 0.536_332_55, 0.051_445_995],
    [0.211_903_5, 0.680_699_5, 0.107_396_96],
    [0.088_302_46, 0.281_718_85, 0.629_978_7],
];
const OKLAB_LAB: [[f32; 3]; 3] = [
    [0.210_454_26, 0.793_617_8, -0.004_072_047],
    [1.977_998_5, -2.428_592_2, 0.450_593_7],
    [0.025_904_037, 0.782_771_77, -0.808_675_77],
];

/// CIE L* of `rgb`'s luminance, clamped to `0..=100`.
pub fn lightness(rgb: [f32; 3]) -> f32 {
    let y = LUMINANCE[0] * rgb[0] + LUMINANCE[1] * rgb[1] + LUMINANCE[2] * rgb[2];
    let star = if y > 216.0 / 24389.0 {
        116.0 * y.powf(1.0 / 3.0) - 16.0
    } else {
        y * (24389.0 / 27.0)
    };
    // NaN becomes 0, as `clamp` does on the GPU.
    if star >= 0.0 { star.min(100.0) } else { 0.0 }
}

fn signed_cbrt(value: f32) -> f32 {
    let root = value.abs().powf(1.0 / 3.0);
    if value < 0.0 { -root } else { root }
}

/// OKLab `[L, a, b]` of linear sRGB `rgb`.
pub fn oklab(rgb: [f32; 3]) -> [f32; 3] {
    let dot = |row: [f32; 3], v: [f32; 3]| row[0] * v[0] + row[1] * v[1] + row[2] * v[2];
    let cones = OKLAB_LMS.map(|row| signed_cbrt(dot(row, rgb)));
    OKLAB_LAB.map(|row| dot(row, cones))
}

/// A colour as a colour range reads it: OKLab chroma over lightness
/// (`[a/L, b/L]`), with the lightness floored, and the lightness.
pub fn chroma_ratio(rgb: [f32; 3]) -> ([f32; 2], f32) {
    let [l, a, b] = oklab(rgb);
    let floor = l.max(COLOUR_LIGHTNESS_FLOOR);
    ([a / floor, b / floor], l)
}

/// The hue (degrees, `0..360`) and saturation (`0..=1`) of `rgb` as a
/// colour range's reference: what the eyedropper picks.
pub fn hue_saturation(rgb: [f32; 3]) -> (f32, f32) {
    let ([u, v], _) = chroma_ratio(rgb);
    let hue = v.atan2(u).to_degrees().rem_euclid(360.0);
    let saturation = ((u * u + v * v).sqrt() / COLOUR_SATURATION_SCALE).clamp(0.0, 1.0);
    if hue.is_finite() && saturation.is_finite() {
        (hue, saturation)
    } else {
        (0.0, 0.0)
    }
}

/// A luminance range: L* `low..=high`, each edge softened over `ramp`
/// L* units, read on the pixel times `gain` (1 in the final pass; the
/// photo's exposure scale in the spatial stage, which reads the plane
/// before exposure).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LuminanceRange {
    pub low: f32,
    pub high: f32,
    pub ramp: f32,
    pub gain: f32,
}

impl LuminanceRange {
    /// The range of `low..=high` (L*, swapped if need be) and `feather`
    /// (`0..=1`); non-finite values take the defaults.
    pub fn new(low: f32, high: f32, feather: f32) -> Self {
        let finite = |value: f32, fallback: f32| {
            if value.is_finite() { value } else { fallback }
        };
        let low = finite(low, 0.0).clamp(0.0, 100.0);
        let high = finite(high, 100.0).clamp(0.0, 100.0);
        let feather = finite(feather, 0.5).clamp(0.0, 1.0);
        Self {
            low: low.min(high),
            high: low.max(high),
            ramp: LUMINANCE_RAMP_MIN + feather * LUMINANCE_RAMP_SPAN,
            gain: 1.0,
        }
    }

    pub fn weight(&self, rgb: [f32; 3]) -> f32 {
        let star = lightness(rgb.map(|channel| channel * self.gain));
        smoothstep(self.low - self.ramp, self.low, star)
            * (1.0 - smoothstep(self.high, self.high + self.ramp, star))
    }
}

/// A colour range: chroma-to-lightness within `radius` of `reference`,
/// softened over `ramp`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColourRange {
    pub reference: [f32; 2],
    pub radius: f32,
    pub ramp: f32,
}

impl ColourRange {
    /// The range about `hue` (degrees) and `saturation`, `range` and
    /// `feather` (each `0..=1`); non-finite values take neutral defaults.
    pub fn new(hue: f32, saturation: f32, range: f32, feather: f32) -> Self {
        let finite = |value: f32, fallback: f32| {
            if value.is_finite() { value } else { fallback }
        };
        let (sin, cos) = finite(hue, 0.0).to_radians().sin_cos();
        let chroma = finite(saturation, 0.0).clamp(0.0, 1.0) * COLOUR_SATURATION_SCALE;
        let range = finite(range, 0.25).clamp(0.0, 1.0);
        let feather = finite(feather, 0.5).clamp(0.0, 1.0);
        Self {
            reference: [chroma * cos, chroma * sin],
            radius: range * COLOUR_RADIUS_SCALE,
            ramp: COLOUR_RAMP_MIN + feather * COLOUR_RAMP_SPAN,
        }
    }

    pub fn weight(&self, rgb: [f32; 3]) -> f32 {
        let ([u, v], lightness) = chroma_ratio(rgb);
        let (du, dv) = (u - self.reference[0], v - self.reference[1]);
        let distance = (du * du + dv * dv).sqrt();
        let weight = (1.0 - smoothstep(self.radius, self.radius + self.ramp, distance))
            * smoothstep(COLOUR_DARK, COLOUR_LIGHT, lightness);
        // NaN (a non-finite pixel) selects nothing.
        if weight > 0.0 { weight } else { 0.0 }
    }
}

/// A range component resolved for the renderer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RangeField {
    Luminance(LuminanceRange),
    Colour(ColourRange),
}

impl RangeField {
    /// `local_mask`'s kind code for a luminance range (`b.w`).
    pub const LUMINANCE_KIND: f32 = 4.0;
    /// `local_mask`'s kind code for a colour range.
    pub const COLOUR_KIND: f32 = 5.0;

    /// The weight at an exposed scene-linear pixel.
    pub fn weight(&self, rgb: [f32; 3]) -> f32 {
        match self {
            Self::Luminance(range) => range.weight(rgb),
            Self::Colour(range) => range.weight(rgb),
        }
    }

    /// `local_mask`'s three vec4s: the parameters (`[low, high, ramp,
    /// gain]` or `[u, v, radius, ramp]`), `[0, 0, 0, kind]` and `[0, 0,
    /// invert, 0]` (never bounded).
    pub fn uniform(&self, invert: bool) -> [f32; 12] {
        let (parameters, kind) = match self {
            Self::Luminance(range) => (
                [range.low, range.high, range.ramp, range.gain],
                Self::LUMINANCE_KIND,
            ),
            Self::Colour(range) => (
                [
                    range.reference[0],
                    range.reference[1],
                    range.radius,
                    range.ramp,
                ],
                Self::COLOUR_KIND,
            ),
        };
        let invert = if invert { 1.0 } else { 0.0 };
        let [p0, p1, p2, p3] = parameters;
        [p0, p1, p2, p3, 0.0, 0.0, 0.0, kind, 0.0, 0.0, invert, 0.0]
    }

    /// The field read on the pixel times `gain` (the spatial stage's
    /// plane is before exposure); a colour range is gain-invariant.
    pub fn with_gain(self, gain: f32) -> Self {
        match self {
            Self::Luminance(range) => Self::Luminance(LuminanceRange { gain, ..range }),
            colour @ Self::Colour(_) => colour,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lightness_is_cie_l_star() {
        assert_eq!(lightness([0.0; 3]), 0.0);
        assert!((lightness([1.0; 3]) - 100.0).abs() < 1e-3);
        // Mid grey (18 %) is about L* 49.5.
        assert!((lightness([0.18; 3]) - 49.5).abs() < 0.1);
        assert_eq!(lightness([4.0; 3]), 100.0);
        assert_eq!(lightness([-1.0; 3]), 0.0);
        assert_eq!(lightness([f32::NAN; 3]), 0.0);
    }

    #[test]
    fn oklab_matches_the_published_reference_values() {
        // Ottosson's table: white is L 1, a and b 0; sRGB red is about
        // (0.628, 0.225, 0.126).
        let [l, a, b] = oklab([1.0, 1.0, 1.0]);
        assert!((l - 1.0).abs() < 1e-3 && a.abs() < 1e-3 && b.abs() < 1e-3);
        let [l, a, b] = oklab([1.0, 0.0, 0.0]);
        assert!((l - 0.628).abs() < 2e-3, "{l}");
        assert!((a - 0.225).abs() < 2e-3, "{a}");
        assert!((b - 0.126).abs() < 2e-3, "{b}");
    }

    #[test]
    fn a_luminance_range_is_one_inside_and_softened_at_its_edges() {
        let range = LuminanceRange::new(40.0, 70.0, 0.0);
        let grey = |star: f32| {
            // Y of an L* in the cube-root branch.
            let y = ((star + 16.0) / 116.0).powi(3);
            [y; 3]
        };
        assert_eq!(range.weight(grey(55.0)), 1.0);
        assert_eq!(range.weight(grey(30.0)), 0.0);
        assert_eq!(range.weight(grey(80.0)), 0.0);
        let soft = LuminanceRange::new(40.0, 70.0, 0.5);
        let edge = soft.weight(grey(32.0));
        assert!(edge > 0.0 && edge < 1.0, "{edge}");
        // The full range takes every pixel, however bright.
        let all = LuminanceRange::new(0.0, 100.0, 1.0);
        for rgb in [[0.0; 3], [0.001; 3], [0.5; 3], [30.0; 3]] {
            assert_eq!(all.weight(rgb), 1.0);
        }
        // Swapped edges are sorted; a gain moves what the range sees.
        assert_eq!(LuminanceRange::new(70.0, 40.0, 0.0), range);
        let dark = grey(30.0);
        let doubled = LuminanceRange { gain: 2.0, ..range };
        assert_eq!(doubled.weight(dark), 1.0);
    }

    #[test]
    fn a_colour_range_selects_by_hue_and_saturation_at_any_exposure() {
        let sky = [0.2, 0.35, 0.7];
        let (hue, saturation) = hue_saturation(sky);
        assert!((200.0..300.0).contains(&hue), "{hue}");
        let range = ColourRange::new(hue, saturation, 0.2, 0.2);
        for gain in [0.25_f32, 1.0, 4.0] {
            let weight = range.weight(sky.map(|c| c * gain));
            assert!((weight - 1.0).abs() < 1e-4, "{gain}: {weight}");
        }
        assert_eq!(range.weight([0.6, 0.3, 0.1]), 0.0, "orange");
        assert_eq!(range.weight([0.3, 0.3, 0.3]), 0.0, "grey");
        // Too dark to have a hue.
        assert_eq!(range.weight(sky.map(|c| c * 1e-6)), 0.0);
        assert_eq!(range.weight([f32::NAN; 3]), 0.0);
        // A neutral reference with a small range takes the greys.
        let greys = ColourRange::new(0.0, 0.0, 0.05, 0.0);
        assert_eq!(greys.weight([0.3, 0.3, 0.3]), 1.0);
        assert_eq!(greys.weight(sky), 0.0);
    }

    #[test]
    fn the_uniform_names_the_kind_and_the_invert() {
        let luminance = RangeField::Luminance(LuminanceRange::new(50.0, 100.0, 0.5));
        let values = luminance.uniform(true);
        assert_eq!(values[7], RangeField::LUMINANCE_KIND);
        assert_eq!(values[10], 1.0);
        assert_eq!(values[11], 0.0, "never bounded");
        assert_eq!(values[3], 1.0, "gain");
        assert_eq!(luminance.with_gain(2.0).uniform(false)[3], 2.0);
        let colour = RangeField::Colour(ColourRange::new(90.0, 0.5, 0.2, 0.0));
        assert_eq!(colour.with_gain(2.0), colour);
        let values = colour.uniform(false);
        assert_eq!(values[7], RangeField::COLOUR_KIND);
        assert!(values[0].abs() < 1e-6 && (values[1] - 0.25).abs() < 1e-6);
    }
}
