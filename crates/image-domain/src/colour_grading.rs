//! Colour Grading (#267): split toning plus three-way grading of the
//! shadows, midtones and highlights, and a global tint.
//!
//! The stage works on the encoded display values (sRGB, `0..=1`) at the end
//! of the final pass's colour steps: after the Tone Curve (#248), before the
//! post-crop vignette's Paint style and before grain, so a grade sees the
//! photo's finished tones and a change only reruns the per-pixel final
//! pass. All saturations and luminances at 0 skip the stage, so default
//! output is bit-identical to the output before it existed.
//!
//! The maths is the project's own design from first principles, in OKLab,
//! a perceptual space where equal steps of `a` and `b` look like equal
//! steps of hue and chroma at any lightness:
//!
//! - **Where a pixel sits.** Its OKLab lightness `L` is remapped piecewise
//!   linearly to a tonal position `t ∈ [0, 1]` so that the balance pivot
//!   lands on `t = 0.5`. The pivot is the lightness of mid-grey sRGB
//!   ([`GRADE_PIVOT`]) moved by Balance (−100…+100) by up to
//!   [`GRADE_BALANCE_REACH`]: positive Balance lowers it, so more of the
//!   photo counts as highlights.
//! - **The range masks.** Shadows weigh `1 − smoothstep(0.5 − h, 0.5 + h,
//!   t)` and Highlights the rest, so the two always sum to 1; the half
//!   width `h` grows linearly with Blending (0…100) from
//!   [`GRADE_SPLIT_MIN`] to [`GRADE_SPLIT_MAX`]. Midtones weigh
//!   `1 − smoothstep(0, m, |t − 0.5|)`, a bell whose half width `m` also
//!   grows with Blending ([`GRADE_MIDTONE_MIN`] to [`GRADE_MIDTONE_MAX`]).
//!   Global weighs 1 everywhere.
//! - **Tint.** Each range's hue picks a direction in the `a`/`b` plane: the
//!   OKLab hue of the fully saturated sRGB colour at that HSV hue (0 red,
//!   120 green, 240 blue), so the wheel matches the hue track a slider
//!   shows. Its saturation scales the step, up to [`GRADE_CHROMA`] at 100.
//!   The weighted steps are summed and added to `a`/`b`, faded out towards
//!   black and white (`smoothstep(0, GRADE_DARK_FADE, L) ·
//!   smoothstep(0, GRADE_LIGHT_FADE, 1 − L)`) so they keep their ends.
//! - **Luminance.** Each range's Luminance (−100…+100), weighted the same
//!   way, plus Global's, moves `L` by up to [`GRADE_LIGHTNESS`] at 100,
//!   shaped by `4·L·(1 − L)` so black and white stay put.
//!
//! The pixel then goes back to linear sRGB, is clamped to `0..=1` and
//! re-encoded. Every step is smooth in the pixel and in every control.

use crate::range::oklab;

/// Floats in the stage's uniform ([`PreparedGrading::uniform`]): four
/// vec4s.
pub const GRADING_UNIFORM_LEN: usize = 16;
/// OKLab lightness of mid-grey (`0.5` encoded sRGB): the tonal pivot at a
/// Balance of 0.
pub const GRADE_PIVOT: f32 = 0.6;
/// How far Balance ±100 moves the pivot, in OKLab lightness.
pub const GRADE_BALANCE_REACH: f32 = 0.3;
/// The shadows/highlights crossfade's half width in tonal position at
/// Blending 0 and 100.
pub const GRADE_SPLIT_MIN: f32 = 0.05;
pub const GRADE_SPLIT_MAX: f32 = 0.5;
/// The midtones bell's half width in tonal position at Blending 0 and 100.
pub const GRADE_MIDTONE_MIN: f32 = 0.15;
pub const GRADE_MIDTONE_MAX: f32 = 0.5;
/// OKLab chroma a range adds at Saturation 100.
pub const GRADE_CHROMA: f32 = 0.08;
/// OKLab lightness a range moves mid-grey by at Luminance ±100.
pub const GRADE_LIGHTNESS: f32 = 0.12;
/// The lightness over which a tint fades in from black, and out towards
/// white.
pub const GRADE_DARK_FADE: f32 = 0.45;
pub const GRADE_LIGHT_FADE: f32 = 0.1;

/// The inverse of `range::OKLAB_LAB` (rows): OKLab to the cube roots of
/// the cone responses.
const LAB_CONES: [[f32; 3]; 3] = [
    [1.0, 0.396_337_78, 0.215_803_76],
    [1.0, -0.105_561_346, -0.063_854_17],
    [1.0, -0.089_484_18, -1.291_485_5],
];
/// The inverse of `range::OKLAB_LMS` (rows): cone responses to linear sRGB.
const CONES_LINEAR: [[f32; 3]; 3] = [
    [4.076_741_7, -3.307_711_6, 0.230_969_94],
    [-1.268_438, 2.609_757_4, -0.341_319_4],
    [-0.004_196_086_3, -0.703_418_6, 1.707_614_7],
];

/// One range's controls: Hue in degrees (`0..=360`, 360 the same as 0),
/// Saturation in `0..=100` and Luminance in `-100..=100`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradeRange {
    pub hue: f32,
    pub saturation: f32,
    pub luminance: f32,
}

impl GradeRange {
    pub const NEUTRAL: Self = Self {
        hue: 0.0,
        saturation: 0.0,
        luminance: 0.0,
    };

    fn is_identity(&self) -> bool {
        self.saturation == 0.0 && self.luminance == 0.0
    }

    /// The range's tint step in the OKLab `a`/`b` plane.
    fn tint(&self) -> [f32; 2] {
        let [a, b] = hue_direction(self.hue);
        let step = GRADE_CHROMA * (self.saturation.clamp(0.0, 100.0) / 100.0);
        [a * step, b * step]
    }

    fn lightness(&self) -> f32 {
        GRADE_LIGHTNESS * (self.luminance.clamp(-100.0, 100.0) / 100.0)
    }
}

/// The Colour Grading controls (#267), in Lightroom's ranges.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColourGrading {
    pub shadows: GradeRange,
    pub midtones: GradeRange,
    pub highlights: GradeRange,
    pub global: GradeRange,
    /// How far the ranges overlap, `0..=100` (default 50).
    pub blending: f32,
    /// Shifts the shadows/highlights split, `-100..=100` (positive: more
    /// highlights).
    pub balance: f32,
}

impl ColourGrading {
    pub const NEUTRAL: Self = Self {
        shadows: GradeRange::NEUTRAL,
        midtones: GradeRange::NEUTRAL,
        highlights: GradeRange::NEUTRAL,
        global: GradeRange::NEUTRAL,
        blending: 50.0,
        balance: 0.0,
    };

    /// Whether the stage leaves every pixel as it is: no range has a
    /// saturation or a luminance (Hue, Blending and Balance alone change
    /// nothing).
    pub fn is_identity(&self) -> bool {
        self.ranges().iter().all(GradeRange::is_identity)
    }

    /// The grade, or `None` when it is the identity, so the stage is
    /// skipped.
    pub fn active(self) -> Option<Self> {
        (!self.is_identity()).then_some(self)
    }

    fn ranges(&self) -> [GradeRange; 4] {
        [self.shadows, self.midtones, self.highlights, self.global]
    }

    /// The per-render constants ([`PreparedGrading`]).
    pub fn prepare(&self) -> PreparedGrading {
        let blend = self.blending.clamp(0.0, 100.0) / 100.0;
        let balance = self.balance.clamp(-100.0, 100.0) / 100.0;
        let ranges = self.ranges();
        PreparedGrading {
            tints: ranges.map(|range| range.tint()),
            lightness: ranges.map(|range| range.lightness()),
            pivot: GRADE_PIVOT - GRADE_BALANCE_REACH * balance,
            split: GRADE_SPLIT_MIN + (GRADE_SPLIT_MAX - GRADE_SPLIT_MIN) * blend,
            midtone: GRADE_MIDTONE_MIN + (GRADE_MIDTONE_MAX - GRADE_MIDTONE_MIN) * blend,
        }
    }
}

impl Default for ColourGrading {
    fn default() -> Self {
        Self::NEUTRAL
    }
}

/// The unit OKLab `a`/`b` direction of the fully saturated sRGB colour at
/// HSV hue `degrees`.
fn hue_direction(degrees: f32) -> [f32; 2] {
    let sector = degrees.rem_euclid(360.0) / 60.0;
    let fraction = sector - sector.floor();
    let encoded = match sector as u32 {
        0 => [1.0, fraction, 0.0],
        1 => [1.0 - fraction, 1.0, 0.0],
        2 => [0.0, 1.0, fraction],
        3 => [0.0, 1.0 - fraction, 1.0],
        4 => [fraction, 0.0, 1.0],
        _ => [1.0, 0.0, 1.0 - fraction],
    };
    let [_, a, b] = oklab(encoded.map(srgb_to_linear));
    let length = a.hypot(b);
    [a / length, b / length]
}

/// [`ColourGrading`]'s per-render constants, in the form the GPU's uniform
/// takes them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreparedGrading {
    /// Shadows, midtones, highlights and global: each range's `a`/`b` step
    /// at full weight.
    tints: [[f32; 2]; 4],
    /// The same ranges' lightness moves at mid-grey.
    lightness: [f32; 4],
    /// The OKLab lightness that maps to tonal position 0.5.
    pivot: f32,
    /// The shadows/highlights crossfade's half width.
    split: f32,
    /// The midtones bell's half width.
    midtone: f32,
}

impl PreparedGrading {
    /// `[shadows a, b, midtones a, b]`, `[highlights a, b, global a, b]`,
    /// the four lightness moves, then `[pivot, split, midtone, 1]`, the 1
    /// saying the stage is on: what `grade` in `tiled.wgsl` reads.
    pub fn uniform(&self) -> [f32; GRADING_UNIFORM_LEN] {
        let [s, m, h, g] = self.tints;
        let [ls, lm, lh, lg] = self.lightness;
        [
            s[0],
            s[1],
            m[0],
            m[1],
            h[0],
            h[1],
            g[0],
            g[1],
            ls,
            lm,
            lh,
            lg,
            self.pivot,
            self.split,
            self.midtone,
            1.0,
        ]
    }

    /// The range weights `[shadows, midtones, highlights]` at OKLab
    /// lightness `l`.
    pub fn weights(&self, l: f32) -> [f32; 3] {
        let l = l.clamp(0.0, 1.0);
        let t = if l < self.pivot {
            0.5 * l / self.pivot
        } else {
            0.5 + 0.5 * (l - self.pivot) / (1.0 - self.pivot)
        };
        let highlights = smoothstep(0.5 - self.split, 0.5 + self.split, t);
        let midtones = 1.0 - smoothstep(0.0, self.midtone, (t - 0.5).abs());
        [1.0 - highlights, midtones, highlights]
    }

    /// The grade on one encoded display pixel (`0..=1` per channel). The
    /// CPU twin of `grade` in `tiled.wgsl`.
    pub fn apply(&self, encoded: [f32; 3]) -> [f32; 3] {
        let [l, a, b] = oklab(encoded.map(srgb_to_linear));
        let [ws, wm, wh] = self.weights(l);
        let weights = [ws, wm, wh, 1.0];
        let mut step = [0.0_f32; 2];
        let mut lift = 0.0_f32;
        for ((tint, lightness), weight) in self.tints.iter().zip(self.lightness).zip(weights) {
            step[0] += tint[0] * weight;
            step[1] += tint[1] * weight;
            lift += lightness * weight;
        }
        let lc = l.clamp(0.0, 1.0);
        let fade =
            smoothstep(0.0, GRADE_DARK_FADE, lc) * smoothstep(0.0, GRADE_LIGHT_FADE, 1.0 - lc);
        let lab = [
            l + lift * 4.0 * lc * (1.0 - lc),
            a + step[0] * fade,
            b + step[1] * fade,
        ];
        let dot = |row: [f32; 3], v: [f32; 3]| row[0] * v[0] + row[1] * v[1] + row[2] * v[2];
        let cones = LAB_CONES.map(|row| {
            let root = dot(row, lab);
            root * root * root
        });
        CONES_LINEAR.map(|row| linear_to_srgb(dot(row, cones)))
    }
}

/// WGSL's `smoothstep` for `low < high`.
fn smoothstep(low: f32, high: f32, x: f32) -> f32 {
    let t = ((x - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn srgb_to_linear(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    if value <= 0.040_45 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tinted(range: fn(&mut ColourGrading) -> &mut GradeRange, hue: f32) -> ColourGrading {
        let mut grading = ColourGrading::NEUTRAL;
        let target = range(&mut grading);
        target.hue = hue;
        target.saturation = 60.0;
        grading
    }

    fn lab(encoded: [f32; 3]) -> [f32; 3] {
        oklab(encoded.map(srgb_to_linear))
    }

    #[test]
    fn neutral_is_the_identity_and_skipped() {
        assert!(ColourGrading::NEUTRAL.is_identity());
        assert_eq!(ColourGrading::NEUTRAL.active(), None);
        let mut hues_only = ColourGrading::NEUTRAL;
        hues_only.shadows.hue = 200.0;
        hues_only.global.hue = 40.0;
        hues_only.blending = 10.0;
        hues_only.balance = -60.0;
        assert_eq!(hues_only.active(), None);
        let mut lifted = ColourGrading::NEUTRAL;
        lifted.midtones.luminance = 10.0;
        assert!(lifted.active().is_some());
    }

    #[test]
    fn zero_strength_grades_change_nothing_but_rounding() {
        // A prepared grade with every step at 0 is a round trip through
        // OKLab: within float error of the input.
        let prepared = ColourGrading::NEUTRAL.prepare();
        for encoded in [
            [0.0, 0.0, 0.0],
            [0.2, 0.5, 0.9],
            [1.0, 1.0, 1.0],
            [0.7, 0.1, 0.3],
        ] {
            let out = prepared.apply(encoded);
            for channel in 0..3 {
                assert!(
                    (out[channel] - encoded[channel]).abs() < 1e-4,
                    "{encoded:?} {out:?}"
                );
            }
        }
    }

    #[test]
    fn hue_directions_follow_the_wheel() {
        // 0 red: +a; 120 green: −a; 240 blue: −b; 60 yellow: +b.
        let red = hue_direction(0.0);
        let yellow = hue_direction(60.0);
        let green = hue_direction(120.0);
        let blue = hue_direction(240.0);
        assert!(red[0] > 0.8);
        assert!(yellow[1] > 0.9);
        assert!(green[0] < -0.7);
        assert!(blue[1] < -0.9);
        assert_eq!(hue_direction(360.0), hue_direction(0.0));
        assert_eq!(hue_direction(-90.0), hue_direction(270.0));
        for degrees in [0.0, 37.0, 181.0, 359.9] {
            let [a, b] = hue_direction(degrees);
            assert!((a.hypot(b) - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn each_range_tints_its_own_tones() {
        let shadows = tinted(|g| &mut g.shadows, 240.0).prepare();
        let highlights = tinted(|g| &mut g.highlights, 60.0).prepare();
        let dark = [0.15, 0.15, 0.15];
        let light = [0.85, 0.85, 0.85];
        // Shadows blue: the dark grey turns blue, the light one barely.
        let b_dark = lab(shadows.apply(dark))[2];
        let b_light = lab(shadows.apply(light))[2];
        assert!(b_dark < -0.03, "{b_dark}");
        assert!(b_light.abs() < 0.01, "{b_light}");
        // Highlights yellow: the reverse.
        assert!(lab(highlights.apply(light))[2] > 0.03);
        assert!(lab(highlights.apply(dark))[2].abs() < 0.01);
        // Midtones: mid-grey most.
        let mids = tinted(|g| &mut g.midtones, 0.0).prepare();
        let a_mid = lab(mids.apply([0.5, 0.5, 0.5]))[1];
        assert!(a_mid > 0.04, "{a_mid}");
        assert!(lab(mids.apply([0.05, 0.05, 0.05]))[1] < a_mid / 3.0);
        // Global: everywhere between the ends.
        let global = tinted(|g| &mut g.global, 120.0).prepare();
        for grey in [0.2, 0.5, 0.8] {
            assert!(lab(global.apply([grey; 3]))[1] < -0.03);
        }
    }

    #[test]
    fn black_and_white_keep_their_ends() {
        let mut grading = tinted(|g| &mut g.shadows, 240.0);
        grading.highlights = GradeRange {
            hue: 60.0,
            saturation: 100.0,
            luminance: 100.0,
        };
        grading.global = GradeRange {
            hue: 0.0,
            saturation: 100.0,
            luminance: -100.0,
        };
        let prepared = grading.prepare();
        let black = prepared.apply([0.0; 3]);
        let white = prepared.apply([1.0; 3]);
        assert!(black.iter().all(|&c| c < 1e-3), "{black:?}");
        assert!(white.iter().all(|&c| c > 1.0 - 1e-3), "{white:?}");
    }

    #[test]
    fn shadows_and_highlights_sum_to_one_and_balance_moves_the_split() {
        let neutral = ColourGrading::NEUTRAL.prepare();
        for step in 0..=20 {
            let [s, _, h] = neutral.weights(step as f32 / 20.0);
            assert!((s + h - 1.0).abs() < 1e-6);
        }
        assert!((neutral.weights(GRADE_PIVOT)[0] - 0.5).abs() < 1e-6);
        let mut brighter = ColourGrading::NEUTRAL;
        brighter.balance = 100.0;
        // Positive balance: mid-grey counts as highlights.
        assert!(brighter.prepare().weights(GRADE_PIVOT)[2] > 0.8);
        // Blending widens the crossfade.
        let mut hard = ColourGrading::NEUTRAL;
        hard.blending = 0.0;
        let soft = ColourGrading {
            blending: 100.0,
            ..ColourGrading::NEUTRAL
        };
        let dark = 0.35;
        assert!(hard.prepare().weights(dark)[2] < 1e-6);
        assert!(soft.prepare().weights(dark)[2] > 0.1);
    }

    #[test]
    fn luminance_lifts_and_lowers() {
        let mut lifted = ColourGrading::NEUTRAL;
        lifted.shadows.luminance = 100.0;
        let mut lowered = ColourGrading::NEUTRAL;
        lowered.highlights.luminance = -100.0;
        let grey = [0.25; 3];
        let up = lifted.prepare().apply(grey);
        assert!(up[0] > 0.3, "{up:?}");
        assert!(
            (up[0] - up[2]).abs() < 1e-3,
            "neutral stays neutral: {up:?}"
        );
        let down = lowered.prepare().apply([0.8; 3]);
        assert!(down[0] < 0.75, "{down:?}");
    }

    #[test]
    fn the_grade_is_smooth_in_the_pixel() {
        let mut grading = tinted(|g| &mut g.shadows, 200.0);
        grading.highlights = GradeRange {
            hue: 40.0,
            saturation: 80.0,
            luminance: 30.0,
        };
        grading.midtones.luminance = -40.0;
        let prepared = grading.prepare();
        let mut previous = prepared.apply([0.0; 3]);
        for step in 1..=255 {
            let value = step as f32 / 255.0;
            let out = prepared.apply([value; 3]);
            for channel in 0..3 {
                assert!(
                    (out[channel] - previous[channel]).abs() < 0.02,
                    "{value}: {out:?}"
                );
            }
            previous = out;
        }
    }
}
