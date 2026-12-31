//! The Colour Mixer (eight-band hue, saturation and luminance) and
//! Calibration (red, green and blue primary hue and saturation, and the
//! shadows' tint) of the final pass (#249).
//!
//! Both act on exposed scene-linear RGB (linear sRGB primaries, D65, after
//! white balance and exposure) in the final pass, ahead of the tone
//! controls ([`crate::ToneAdjustments`]), the base tone curve and the
//! display encoding, so a change only reruns the per-pixel final pass. The
//! order is: Calibration, then black & white when it is on (the mixer is
//! then skipped: the black & white mix takes its place), otherwise the
//! Colour Mixer, then the tone controls. Every value is in `-100..=100`
//! with 0 neutral, and all-neutral values skip the stage, so default output
//! is bit-identical to the output before the stage existed.
//!
//! The maths is the project's own design from first principles.
//!
//! **Calibration** is a 3×3 matrix on the pixel. Each primary `eᵢ` (pure
//! red, green, blue) is split into its BT.709 luminance `Yᵢ` and a chroma
//! vector `cᵢ = eᵢ − Yᵢ·(1, 1, 1)`, which has zero luminance. Hue turns `cᵢ`
//! about the luminance axis (Rodrigues' rotation about `L / |L|`) by up to
//! [`CALIBRATION_HUE_DEGREES`]; positive turns red towards yellow, green
//! towards aqua and blue towards magenta. Saturation scales it by
//! `1 + s·`[`CALIBRATION_SATURATION`]. Neither changes the primary's
//! luminance. With the new primaries as the columns of `M`, the pixel's
//! chroma `x − Y·(1, 1, 1)` is mapped by `M` and its luminance `Y` kept:
//! the matrix is `M + (1 − M·1)·Lᵀ`, so neutrals map to themselves and no
//! pixel's luminance changes. A result outside the working gamut (a
//! channel below 0) moves towards grey at the same luminance until it is
//! inside, rather than clipping the channel, which would shift its hue.
//! Process 19 keeps such a colour outside the gamut, at that same OkLab hue
//! (`keep_hue_signed`).
//! Shadows Tint is a green gain of up to [`SHADOWS_TINT_STOPS`] (negative
//! values add green, positive ones magenta) weighted by the Shadows
//! control's tone-range mask ([`crate::SHADOWS`]), with the pixel's
//! luminance restored afterwards.
//!
//! **The Colour Mixer** works on the hexcone hue `h` of the linear pixel,
//! in sectors `[0, 6)`, with its eight bands at the black & white mix's
//! centres ([`crate::MIX_CENTRES`]: red, orange, yellow, green, aqua, blue,
//! purple, magenta). Between two neighbouring centres a pixel's weights are
//! the smoothstep `(1 − w, w)` of its fraction of the way, so the response
//! is C¹ in hue, each band fades to nothing at its neighbours' centres and
//! the weights always sum to one.
//!
//! - *Hue* moves each band's centre towards its neighbour, by up to
//!   [`MIXER_HUE_REACH`] of the gap (positive towards the next hue: red to
//!   orange, …, magenta to red). The centres' new positions define a
//!   monotone hue map: a cubic Hermite curve through them with Brodlie's
//!   weighted harmonic-mean tangents, which cannot fold; two neighbours
//!   moving towards each other are scaled back together so that at least
//!   [`MIXER_MIN_SEGMENT`] of their gap remains. Hues therefore never swap
//!   order or jump, gradients stay gradients, and a pixel only moves along
//!   the hue circle: its largest and smallest channels are kept, and its
//!   luminance is then restored (within a factor of
//!   [`HUE_RESTORE_LIMIT`]).
//! - *Saturation* scales the pixel's distance from its luminance by
//!   `1 + s` (−100 is grey), like the global Saturation control, but a
//!   boost rolls off smoothly at the working gamut's edge instead of
//!   clipping a channel, which would shift hue and luminance.
//! - *Luminance* is a pure gain of up to [`MIXER_LUMINANCE_STOPS`]: it
//!   keeps the pixel's chromaticity, so it never shifts hue. Its weight
//!   rises with the pixel's saturation `(max − min) / max` up to
//!   [`MIXER_LUMINANCE_CHROMA`] (smoothstep), so greys and near-whites
//!   (clouds, highlights) are left alone.
//!
//! Hue, saturation and luminance weights all use the pixel's original hue,
//! and the luminance weight its original saturation.
//!
//! The CPU evaluation here and `display.wgsl` in `viewport-renderer` use the
//! same [`ColourMixer::uniform`] and [`Calibration::uniform`] constants and
//! operation order.

use std::f32::consts::{PI, TAU};

use crate::black_white::{MIX_CENTRES, hue};
use crate::output_space::{oklab_of, rec709_of};
use crate::tone::{LUMINANCE, TONE_INPUT_MAX, stage_input};
use crate::tone_adjustments::{MID_GREY, SHADOWS};

/// The share of the gap to the neighbouring band that a band's centre moves
/// at Hue ±100.
pub const MIXER_HUE_REACH: f32 = 0.6;

/// The share of a gap between two band centres that always remains when
/// both move towards each other.
pub const MIXER_MIN_SEGMENT: f32 = 0.2;

/// Stops of gain at Luminance ±100.
pub const MIXER_LUMINANCE_STOPS: f32 = 1.5;

/// The saturation `(max − min) / max` from which Luminance acts fully.
pub const MIXER_LUMINANCE_CHROMA: f32 = 0.6;

/// The largest factor by which a hue shift's luminance is restored.
pub const HUE_RESTORE_LIMIT: f32 = 4.0;

/// Degrees a primary's chroma turns about the luminance axis at Hue ±100.
pub const CALIBRATION_HUE_DEGREES: f32 = 20.0;

/// The change in a primary's chroma at Saturation ±100 (`1 ± 0.5`).
pub const CALIBRATION_SATURATION: f32 = 0.5;

/// Stops of green gain in the deepest shadows at Shadows Tint ∓100.
pub const SHADOWS_TINT_STOPS: f32 = 0.25;

/// Floats in [`ColourMixer::uniform`]: nine `vec4<f32>`.
pub const COLOUR_MIXER_UNIFORM_LEN: usize = 36;

/// Floats in [`Calibration::uniform`]: three `vec4<f32>`.
pub const CALIBRATION_UNIFORM_LEN: usize = 12;

/// Floats in [`colour_uniform`].
pub const COLOUR_UNIFORM_LEN: usize = COLOUR_MIXER_UNIFORM_LEN + CALIBRATION_UNIFORM_LEN;

const MIN: f32 = -100.0;
const MAX: f32 = 100.0;

/// A value as a fraction of its range: clamped, non-finite values neutral.
fn unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(MIN, MAX) / MAX
    } else {
        0.0
    }
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A saturation factor that keeps the pixel inside the working gamut: a
/// boost's chroma scale `f > 1` approaches the largest scale that keeps the
/// smallest channel at or above 0, `F = Y / (Y − low)`, along the smooth
/// knee `1 + (F − 1)·(1 − e^(−(f − 1)/(F − 1)))` (slope 1 at `f = 1`), so
/// no channel clips: hue and luminance stay put, and a colour already at
/// the gamut's edge is left as it is. A cut (`f ≤ 1`) is unchanged.
fn within_gamut(factor: f32, luminance: f32, low: f32) -> f32 {
    if factor <= 1.0 {
        return factor;
    }
    let room = low / (luminance - low).max(1e-12);
    if room <= 1e-6 {
        return 1.0;
    }
    1.0 + room * (1.0 - (-(factor - 1.0) / room).exp())
}

fn lowest(rgb: [f32; 3]) -> f32 {
    rgb[0].min(rgb[1]).min(rgb[2])
}

/// Process 19's saturation about `luminance` by `factor` for signed colour.
/// A straight line from grey in linear RGB bends in hue once a channel goes
/// below 0 (a deep orange turns yellow as its blue goes negative), so the
/// boost follows the line only up to the working gamut's edge (its smallest
/// channel at 0), or from the pixel itself if it is already beyond, and
/// from there scales the OkLab chroma of that point by the rest of the
/// factor, which keeps its lightness and hue. A result that stays inside the
/// gamut, and any cut, is the plain line, as under process 18.
pub(crate) fn saturate_signed(x: [f32; 3], luminance: f32, factor: f32) -> [f32; 3] {
    let line = |scale: f32| x.map(|value| luminance + (value - luminance) * scale);
    let saturated = line(factor);
    if factor <= 1.0 || luminance <= 0.0 || lowest(saturated) >= 0.0 {
        return saturated;
    }
    let low = lowest(x);
    let edge = if low >= 0.0 {
        luminance / (luminance - low).max(1e-12)
    } else {
        1.0
    };
    let edge = edge.clamp(1.0, factor);
    let lab = oklab_of(line(edge));
    let rest = factor / edge;
    rec709_of([lab[0], lab[1] * rest, lab[2] * rest])
}

/// The OkLab hue (radians) `rgb` has gained beyond the working gamut: its
/// hue less the hue where the line from its grey (same luminance) leaves
/// the gamut. 0 inside the gamut.
fn hue_beyond_gamut(rgb: [f32; 3], lab: [f32; 3]) -> f32 {
    let luminance = dot(rgb, LUMINANCE);
    let low = lowest(rgb);
    if low >= 0.0 || luminance <= 0.0 {
        return 0.0;
    }
    let scale = luminance / (luminance - low);
    let edge = oklab_of(rgb.map(|value| luminance + (value - luminance) * scale));
    let turn = lab[2].atan2(lab[1]) - edge[2].atan2(edge[1]);
    (turn + PI).rem_euclid(TAU) - PI
}

/// Process 19's Calibration result `after` for signed colour, turned back
/// in OkLab hue by the hue the matrix added beyond the working gamut, so a
/// colour pushed below 0 keeps the hue process 18's pull towards grey gives
/// it (at its own lightness and chroma). Hue the input `before` already had
/// beyond the gamut is kept, so neutral values change nothing. A result
/// inside the gamut is left alone.
pub(crate) fn keep_hue_signed(before: [f32; 3], after: [f32; 3]) -> [f32; 3] {
    if lowest(after) >= 0.0 {
        return after;
    }
    let lab = oklab_of(after);
    let gained = hue_beyond_gamut(after, lab);
    let had = hue_beyond_gamut(before, oklab_of(before));
    let turn = gained - had.clamp(gained.min(0.0), gained.max(0.0));
    if turn == 0.0 {
        return after;
    }
    let (sin, cos) = (-turn).sin_cos();
    rec709_of([
        lab[0],
        lab[1] * cos - lab[2] * sin,
        lab[1] * sin + lab[2] * cos,
    ])
}

/// NaN to 0 and the tone input range, like the other final-pass stages.
fn sanitise(rgb: [f32; 3]) -> [f32; 3] {
    stage_input(rgb, false)
}

/// The width of each band's segment, from its centre to the next one's.
fn gaps() -> [f32; 8] {
    std::array::from_fn(|index| {
        let end = if index == 7 {
            6.0
        } else {
            MIX_CENTRES[index + 1]
        };
        end - MIX_CENTRES[index]
    })
}

/// The segment hue `h` lies in, and the fraction of the way along it.
fn segment(h: f32) -> (usize, f32) {
    let mut index = 7;
    while index > 0 && h < MIX_CENTRES[index] {
        index -= 1;
    }
    let gap = gaps()[index];
    (index, ((h - MIX_CENTRES[index]) / gap).clamp(0.0, 1.0))
}

/// The pure colour (largest channel 1, smallest 0) at hexcone hue `h`.
fn pure(h: f32) -> [f32; 3] {
    let h = h.rem_euclid(6.0);
    // `rem_euclid` can round up to 6 itself: that is red, the end of the
    // last sector.
    let sector = h.floor().min(5.0);
    let f = h - sector;
    match sector as u32 {
        0 => [1.0, f, 0.0],
        1 => [1.0 - f, 1.0, 0.0],
        2 => [0.0, 1.0, f],
        3 => [0.0, 1.0 - f, 1.0],
        4 => [f, 0.0, 1.0],
        _ => [1.0, 0.0, 1.0 - f],
    }
}

/// The eight-band hue, saturation and luminance mix.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ColourMixer {
    /// The bands' Hue, `-100..=100`, in [`crate::MIX_HUES`] order.
    pub hue: [f32; 8],
    /// The bands' Saturation.
    pub saturation: [f32; 8],
    /// The bands' Luminance.
    pub luminance: [f32; 8],
}

impl ColourMixer {
    pub const MIN: f32 = MIN;
    pub const MAX: f32 = MAX;

    pub const NEUTRAL: Self = Self {
        hue: [0.0; 8],
        saturation: [0.0; 8],
        luminance: [0.0; 8],
    };

    /// Whether every value is neutral: the mixer is then skipped.
    pub fn is_neutral(&self) -> bool {
        [self.hue, self.saturation, self.luminance]
            .iter()
            .flatten()
            .all(|value| unit(*value) == 0.0)
    }

    /// The hue map: each band centre's new position (in sectors, possibly
    /// outside `[0, 6)`) and the map's slope there.
    pub fn hue_map(&self) -> ([f32; 8], [f32; 8]) {
        let gaps = gaps();
        // Each centre moves one way only, so it narrows exactly one
        // segment; a segment narrowed from both ends is limited by scaling
        // both moves together.
        let mut moves: [f32; 8] = std::array::from_fn(|index| {
            let value = unit(self.hue[index]);
            let gap = if value >= 0.0 {
                gaps[index]
            } else {
                gaps[(index + 7) % 8]
            };
            value * MIXER_HUE_REACH * gap
        });
        for index in 0..8 {
            let next = (index + 1) % 8;
            let ahead = moves[index].max(0.0);
            let behind = (-moves[next]).max(0.0);
            let room = (1.0 - MIXER_MIN_SEGMENT) * gaps[index];
            if ahead + behind > room {
                let scale = room / (ahead + behind);
                if ahead > 0.0 {
                    moves[index] *= scale;
                }
                if behind > 0.0 {
                    moves[next] *= scale;
                }
            }
        }
        let targets: [f32; 8] = std::array::from_fn(|index| MIX_CENTRES[index] + moves[index]);
        let secants: [f32; 8] = std::array::from_fn(|index| {
            let end = if index == 7 {
                targets[0] + 6.0
            } else {
                targets[index + 1]
            };
            (end - targets[index]) / gaps[index]
        });
        let slopes = std::array::from_fn(|index| {
            let before = (index + 7) % 8;
            let (h0, h1) = (gaps[before], gaps[index]);
            let (d0, d1) = (secants[before], secants[index]);
            3.0 * (h0 + h1) / ((2.0 * h1 + h0) / d0 + (h1 + 2.0 * h0) / d1)
        });
        (targets, slopes)
    }

    /// The constants the shaders evaluate, as nine `vec4<f32>`: the hue
    /// map's eight centre positions and eight slopes, the eight saturation
    /// factors `1 + s/100`, the eight luminance gains in stops, then
    /// `[hue on, saturation on, luminance on, 0]`. Each part is off (and its
    /// constants neutral) while its values are all 0.
    pub fn uniform(&self) -> [f32; COLOUR_MIXER_UNIFORM_LEN] {
        let mut uniform = [0.0; COLOUR_MIXER_UNIFORM_LEN];
        uniform[..8].copy_from_slice(&MIX_CENTRES);
        uniform[8..16].fill(1.0);
        if self.hue.iter().any(|value| unit(*value) != 0.0) {
            let (targets, slopes) = self.hue_map();
            uniform[..8].copy_from_slice(&targets);
            uniform[8..16].copy_from_slice(&slopes);
            uniform[32] = 1.0;
        }
        for (factor, value) in uniform[16..24].iter_mut().zip(self.saturation) {
            *factor = 1.0 + unit(value);
        }
        if self.saturation.iter().any(|value| unit(*value) != 0.0) {
            uniform[33] = 1.0;
        }
        for (stops, value) in uniform[24..32].iter_mut().zip(self.luminance) {
            *stops = unit(value) * MIXER_LUMINANCE_STOPS;
        }
        if self.luminance.iter().any(|value| unit(*value) != 0.0) {
            uniform[34] = 1.0;
        }
        uniform
    }

    /// The mixer on one scene-linear pixel; the pixel itself while neutral.
    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        if self.is_neutral() {
            return rgb;
        }
        mix_with(&self.uniform(), rgb, false)
    }

    /// Each band's share of a pixel's adjustment (the target adjustment
    /// tool's weights): at most two neighbouring bands, summing to 1, or
    /// all 0 for a neutral pixel.
    pub fn band_weights(rgb: [f32; 3]) -> [f32; 8] {
        let x = sanitise(rgb);
        let high = x[0].max(x[1]).max(x[2]);
        let low = x[0].min(x[1]).min(x[2]);
        let mut weights = [0.0; 8];
        if high <= low {
            return weights;
        }
        let (index, t) = segment(hue(x, high, low));
        let w = smoothstep(t);
        weights[index] += 1.0 - w;
        weights[(index + 1) % 8] += w;
        weights
    }
}

/// The mixer from its uniform (see [`ColourMixer::uniform`]).
///
/// With `signed` colour (process 19) a pixel keeps its negative channels:
/// a boost leaves an out-of-gamut colour's saturation as it is, nothing is
/// clipped to 0, and the luminance weight reads the chroma against the
/// largest channel or the chroma, whichever is larger.
pub(crate) fn mix_with(
    uniform: &[f32; COLOUR_MIXER_UNIFORM_LEN],
    rgb: [f32; 3],
    signed: bool,
) -> [f32; 3] {
    let x = stage_input(rgb, signed);
    let high = x[0].max(x[1]).max(x[2]);
    let low = x[0].min(x[1]).min(x[2]);
    if high <= low {
        return x;
    }
    let h = hue(x, high, low);
    let (index, t) = segment(h);
    let next = (index + 1) % 8;
    let w = smoothstep(t);
    let mut y = x;
    if uniform[32] != 0.0 {
        let gap = gaps()[index];
        let start = uniform[index];
        let end = if next == 0 {
            uniform[0] + 6.0
        } else {
            uniform[next]
        };
        let (t2, t3) = (t * t, t * t * t);
        let shifted = (2.0 * t3 - 3.0 * t2 + 1.0) * start
            + (t3 - 2.0 * t2 + t) * gap * uniform[8 + index]
            + (-2.0 * t3 + 3.0 * t2) * end
            + (t3 - t2) * gap * uniform[8 + next];
        let colour = pure(shifted);
        y = colour.map(|value| low + (high - low) * value);
        let before = dot(x, LUMINANCE);
        let after = dot(y, LUMINANCE);
        if after > 0.0 {
            let ratio = (before / after).clamp(1.0 / HUE_RESTORE_LIMIT, HUE_RESTORE_LIMIT);
            y = y.map(|value| value * ratio);
        }
    }
    if uniform[33] != 0.0 {
        let factor = uniform[16 + index] * (1.0 - w) + uniform[16 + next] * w;
        let luminance = dot(y, LUMINANCE);
        let low = y[0].min(y[1]).min(y[2]);
        let factor = within_gamut(factor, luminance, low);
        y = y.map(|value| luminance + (value - luminance) * factor);
        if !signed {
            y = y.map(|value| value.max(0.0));
        }
    }
    if uniform[34] != 0.0 {
        let stops = uniform[24 + index] * (1.0 - w) + uniform[24 + next] * w;
        let chroma = high - low;
        let weight = smoothstep(chroma / high.max(chroma) / MIXER_LUMINANCE_CHROMA);
        let gain = (stops * weight).exp2();
        y = y.map(|value| value * gain);
    }
    y.map(|value| {
        if signed {
            value.clamp(-TONE_INPUT_MAX, TONE_INPUT_MAX)
        } else {
            value.min(TONE_INPUT_MAX)
        }
    })
}

/// The camera calibration: each primary's hue and saturation, and the
/// shadows' tint.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Calibration {
    pub red_hue: f32,
    pub red_saturation: f32,
    pub green_hue: f32,
    pub green_saturation: f32,
    pub blue_hue: f32,
    pub blue_saturation: f32,
    /// Positive adds magenta, negative green, in the shadows.
    pub shadows_tint: f32,
}

impl Calibration {
    pub const MIN: f32 = MIN;
    pub const MAX: f32 = MAX;

    pub const NEUTRAL: Self = Self {
        red_hue: 0.0,
        red_saturation: 0.0,
        green_hue: 0.0,
        green_saturation: 0.0,
        blue_hue: 0.0,
        blue_saturation: 0.0,
        shadows_tint: 0.0,
    };

    /// Whether every value is neutral: the calibration is then skipped.
    pub fn is_neutral(&self) -> bool {
        self.primaries_are_neutral() && unit(self.shadows_tint) == 0.0
    }

    fn primaries_are_neutral(&self) -> bool {
        [
            self.red_hue,
            self.red_saturation,
            self.green_hue,
            self.green_saturation,
            self.blue_hue,
            self.blue_saturation,
        ]
        .into_iter()
        .all(|value| unit(value) == 0.0)
    }

    /// The primaries' matrix (rows), keeping every pixel's luminance; the
    /// identity while the primaries are neutral.
    pub fn matrix(&self) -> [[f32; 3]; 3] {
        let identity = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        if self.primaries_are_neutral() {
            return identity;
        }
        let luminance = LUMINANCE.map(f64::from);
        let length = luminance
            .iter()
            .map(|value| value * value)
            .sum::<f64>()
            .sqrt();
        let axis = luminance.map(|value| value / length);
        let settings = [
            (self.red_hue, self.red_saturation),
            (self.green_hue, self.green_saturation),
            (self.blue_hue, self.blue_saturation),
        ];
        // Columns: the new primaries.
        let mut columns = [[0.0_f64; 3]; 3];
        for (primary, (hue, saturation)) in settings.into_iter().enumerate() {
            let y = luminance[primary];
            let c: [f64; 3] =
                std::array::from_fn(|channel| f64::from(u8::from(channel == primary)) - y);
            let angle = (f64::from(unit(hue)) * f64::from(CALIBRATION_HUE_DEGREES)).to_radians();
            let cross = [
                axis[1] * c[2] - axis[2] * c[1],
                axis[2] * c[0] - axis[0] * c[2],
                axis[0] * c[1] - axis[1] * c[0],
            ];
            let scale = 1.0 + f64::from(unit(saturation)) * f64::from(CALIBRATION_SATURATION);
            columns[primary] = std::array::from_fn(|channel| {
                y + scale * (c[channel] * angle.cos() + cross[channel] * angle.sin())
            });
        }
        // M + (1 − M·1)·Lᵀ: acts on the pixel's chroma `x − Y·(1, 1, 1)`
        // through M and keeps its luminance, so neutrals stay put.
        std::array::from_fn(|row| {
            let sum: f64 = columns.iter().map(|column| column[row]).sum();
            std::array::from_fn(|column| {
                (columns[column][row] + (1.0 - sum) * luminance[column]) as f32
            })
        })
    }

    /// The constants the shaders evaluate, as three `vec4<f32>`: the
    /// matrix's rows in `xyz`; the first row's `w` is 1 while the primaries
    /// are not neutral, the second's the Shadows Tint's green gain in stops
    /// at full shadow (0 while neutral).
    pub fn uniform(&self) -> [f32; CALIBRATION_UNIFORM_LEN] {
        let matrix = self.matrix();
        let mut uniform = [0.0; CALIBRATION_UNIFORM_LEN];
        for (row, values) in matrix.iter().enumerate() {
            uniform[row * 4..row * 4 + 3].copy_from_slice(values);
        }
        uniform[3] = if self.primaries_are_neutral() {
            0.0
        } else {
            1.0
        };
        uniform[7] = -unit(self.shadows_tint) * SHADOWS_TINT_STOPS;
        uniform
    }

    /// The calibration on one scene-linear pixel; the pixel itself while
    /// neutral.
    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        if self.is_neutral() {
            return rgb;
        }
        calibrate_with(&self.uniform(), rgb, false)
    }
}

/// The calibration from its uniform (see [`Calibration::uniform`]).
///
/// With `signed` colour (process 19) the matrix's negative channels are
/// kept instead of being pulled towards grey, at the hue the pull would
/// give ([`keep_hue_signed`]).
pub(crate) fn calibrate_with(
    uniform: &[f32; CALIBRATION_UNIFORM_LEN],
    rgb: [f32; 3],
    signed: bool,
) -> [f32; 3] {
    let mut y = stage_input(rgb, signed);
    if uniform[3] != 0.0 {
        let x = y;
        y = std::array::from_fn(|row| {
            dot(
                [uniform[row * 4], uniform[row * 4 + 1], uniform[row * 4 + 2]],
                x,
            )
        });
        // Out of gamut (a channel below 0): towards grey at the same
        // luminance until it is in, which keeps hue and luminance where
        // clipping the channel would change both. Signed colour keeps the
        // negative channel and only takes that hue.
        let luminance = dot(y, LUMINANCE).max(0.0);
        let low = y[0].min(y[1]).min(y[2]);
        if signed {
            y = keep_hue_signed(x, y);
        } else if low < 0.0 {
            let scale = luminance / (luminance - low);
            y = y.map(|value| (luminance + (value - luminance) * scale).max(0.0));
        }
    }
    let tint = uniform[7];
    if tint != 0.0 {
        let luminance = dot(y, LUMINANCE);
        let high = y[0].max(y[1]).max(y[2]);
        let intensity = 0.5 * (luminance + high);
        let stops = (intensity.max(1e-10) / MID_GREY).log2();
        let t = ((SHADOWS.centre - stops) / SHADOWS.width).clamp(-30.0, 30.0);
        let weight = 1.0 / (1.0 + (-t).exp());
        let tinted = [y[0], y[1] * (tint * weight).exp2(), y[2]];
        let after = dot(tinted, LUMINANCE);
        if after > 0.0 {
            let ratio = luminance / after;
            y = tinted.map(|value| value * ratio);
        }
    }
    y.map(|value| {
        if signed {
            value.clamp(-TONE_INPUT_MAX, TONE_INPUT_MAX)
        } else {
            value.min(TONE_INPUT_MAX)
        }
    })
}

/// The stage's constants as the shaders read them: the mixer's nine
/// `vec4<f32>` (off while black & white is on) and the calibration's
/// three.
pub fn colour_uniform(
    mixer: &ColourMixer,
    calibration: &Calibration,
    black_white: bool,
) -> [f32; COLOUR_UNIFORM_LEN] {
    let mut uniform = [0.0; COLOUR_UNIFORM_LEN];
    let mut mix = if black_white {
        ColourMixer::NEUTRAL.uniform()
    } else {
        mixer.uniform()
    };
    if black_white {
        mix[32..].fill(0.0);
    }
    uniform[..COLOUR_MIXER_UNIFORM_LEN].copy_from_slice(&mix);
    uniform[COLOUR_MIXER_UNIFORM_LEN..].copy_from_slice(&calibration.uniform());
    uniform
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::black_white::MIX_HUES;

    fn band(name: &str) -> usize {
        MIX_HUES.iter().position(|hue| *hue == name).unwrap()
    }

    fn hue_of(rgb: [f32; 3]) -> f32 {
        let high = rgb[0].max(rgb[1]).max(rgb[2]);
        let low = rgb[0].min(rgb[1]).min(rgb[2]);
        hue(rgb, high, low)
    }

    /// Hue difference on the circle, in sectors.
    fn hue_distance(a: f32, b: f32) -> f32 {
        let d = (a - b).rem_euclid(6.0);
        d.min(6.0 - d)
    }

    /// A ring of colours at every hue: chroma 0.6 over a 0.1 floor.
    fn ring(steps: usize) -> Vec<[f32; 3]> {
        (0..steps)
            .map(|step| {
                let h = 6.0 * step as f32 / steps as f32;
                pure(h).map(|value| 0.1 + 0.6 * value)
            })
            .collect()
    }

    fn moderate_mixer() -> ColourMixer {
        ColourMixer {
            hue: [8.0, -3.0, -6.0, 4.0, 0.0, 10.0, -12.0, 6.0],
            saturation: [-8.0, 4.0, 0.0, -12.0, 6.0, 0.0, 10.0, -20.0],
            luminance: [-15.0, -6.0, -10.0, 5.0, -8.0, -12.0, 4.0, -18.0],
        }
    }

    #[test]
    fn neutral_values_pass_pixels_through_bit_identically() {
        for pixel in ring(97).into_iter().chain([
            [0.0, 0.0, 0.0],
            [0.18, 0.18, 0.18],
            [-0.5, 2.0, f32::NAN],
            [70_000.0, 1.0, 0.5],
        ]) {
            let mixed = ColourMixer::NEUTRAL.apply(pixel);
            let calibrated = Calibration::NEUTRAL.apply(pixel);
            for (out, input) in mixed
                .into_iter()
                .chain(calibrated)
                .zip(pixel.into_iter().cycle())
            {
                assert_eq!(out.to_bits(), input.to_bits(), "{pixel:?}");
            }
        }
        let neutral = colour_uniform(&ColourMixer::NEUTRAL, &Calibration::NEUTRAL, false);
        assert_eq!(&neutral[32..36], &[0.0; 4]);
        assert_eq!(neutral[36 + 3], 0.0);
        assert_eq!(neutral[36 + 7], 0.0);
    }

    #[test]
    fn neutral_detection_ignores_signed_zero_and_non_finite_values() {
        let mut mixer = ColourMixer::NEUTRAL;
        mixer.hue[3] = -0.0;
        mixer.luminance[2] = f32::NAN;
        assert!(mixer.is_neutral());
        mixer.saturation[1] = 1.0;
        assert!(!mixer.is_neutral());
    }

    #[test]
    fn the_hue_map_is_strictly_increasing_whatever_the_sliders() {
        let cases: Vec<[f32; 8]> = vec![
            [100.0; 8],
            [-100.0; 8],
            [100.0, -100.0, 100.0, -100.0, 100.0, -100.0, 100.0, -100.0],
            [-100.0, 100.0, -100.0, 100.0, -100.0, 100.0, -100.0, 100.0],
            [8.0, -3.0, -6.0, 4.0, 0.0, 10.0, -12.0, 6.0],
            [100.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, -100.0],
        ];
        for hue in cases {
            let mixer = ColourMixer {
                hue,
                ..ColourMixer::NEUTRAL
            };
            let (targets, slopes) = mixer.hue_map();
            for index in 0..8 {
                let end = if index == 7 {
                    targets[0] + 6.0
                } else {
                    targets[index + 1]
                };
                let width = end - targets[index];
                assert!(
                    width >= MIXER_MIN_SEGMENT * gaps()[index] * 0.999,
                    "{hue:?} segment {index} width {width}"
                );
                assert!(slopes[index] > 0.0, "{hue:?} slope {index}");
            }
            // Dense sampling of the map itself: increasing, no jumps.
            let uniform = mixer.uniform();
            let mut previous = None;
            for step in 0..=6000 {
                let h = 6.0 * step as f32 / 6000.0;
                let (index, t) = segment(h.min(5.9999));
                let next = (index + 1) % 8;
                let gap = gaps()[index];
                let end = if next == 0 {
                    uniform[0] + 6.0
                } else {
                    uniform[next]
                };
                let (t2, t3) = (t * t, t * t * t);
                let mapped = (2.0 * t3 - 3.0 * t2 + 1.0) * uniform[index]
                    + (t3 - 2.0 * t2 + t) * gap * uniform[8 + index]
                    + (-2.0 * t3 + 3.0 * t2) * end
                    + (t3 - t2) * gap * uniform[8 + next];
                if let Some(previous) = previous {
                    assert!(mapped >= previous - 1e-5, "{hue:?} folds at {h}");
                    assert!(mapped - previous < 0.02, "{hue:?} jumps at {h}");
                }
                previous = Some(mapped);
            }
        }
    }

    #[test]
    fn positive_hue_moves_a_band_towards_the_next_hue() {
        for (name, towards) in [
            ("red", "orange"),
            ("orange", "yellow"),
            ("green", "aqua"),
            ("blue", "purple"),
            ("magenta", "red"),
        ] {
            let index = band(name);
            let mut mixer = ColourMixer::NEUTRAL;
            mixer.hue[index] = 100.0;
            let centre = MIX_CENTRES[index];
            let pixel = pure(centre).map(|value| 0.05 + 0.5 * value);
            let moved = hue_of(mixer.apply(pixel));
            let goal = MIX_CENTRES[band(towards)];
            assert!(
                hue_distance(moved, goal) < hue_distance(centre, goal),
                "{name} +100 moved to {moved}"
            );
            mixer.hue[index] = -100.0;
            let back = hue_of(mixer.apply(pixel));
            assert!(
                hue_distance(back, goal) > hue_distance(centre, goal),
                "{name} −100 moved to {back}"
            );
        }
    }

    #[test]
    fn a_hue_ramp_stays_continuous_under_a_moderate_mixer_and_extremes() {
        let mixers = [
            moderate_mixer(),
            ColourMixer {
                hue: [100.0, -100.0, 100.0, -100.0, 100.0, -100.0, 100.0, -100.0],
                saturation: [100.0, -100.0, 100.0, -100.0, 100.0, -100.0, 100.0, -100.0],
                luminance: [-100.0, 100.0, -100.0, 100.0, -100.0, 100.0, -100.0, 100.0],
            },
        ];
        // A jump would not shrink with the step; a steep but continuous
        // response shrinks in proportion.
        let largest_step = |mixer: &ColourMixer, steps: usize| {
            let out: Vec<[f32; 3]> = ring(steps)
                .iter()
                .map(|pixel| mixer.apply(*pixel))
                .collect();
            out.windows(2)
                .map(|pair| {
                    (0..3)
                        .map(|channel| (pair[0][channel] - pair[1][channel]).abs())
                        .fold(0.0, f32::max)
                })
                .fold(0.0, f32::max)
        };
        for mixer in mixers {
            let coarse = largest_step(&mixer, 3_600);
            let fine = largest_step(&mixer, 36_000);
            assert!(coarse < 0.03, "{mixer:?}: {coarse}");
            assert!(fine < coarse * 0.15, "{mixer:?}: {coarse} then {fine}");
        }
    }

    #[test]
    fn luminance_scales_the_pixel_without_shifting_its_hue() {
        for index in 0..8 {
            let mut mixer = ColourMixer::NEUTRAL;
            mixer.luminance[index] = -100.0;
            for pixel in ring(240) {
                let out = mixer.apply(pixel);
                let ratios = [0, 1, 2].map(|channel| out[channel] / pixel[channel]);
                assert!(
                    (ratios[0] - ratios[1]).abs() < 1e-5 && (ratios[1] - ratios[2]).abs() < 1e-5,
                    "{pixel:?} -> {out:?}"
                );
            }
        }
        // At the band's own centre, a saturated colour gets the full gain.
        let mut mixer = ColourMixer::NEUTRAL;
        mixer.luminance[band("blue")] = -100.0;
        let blue = [0.02, 0.08, 0.6];
        let out = mixer.apply(blue);
        assert!(out[2] / blue[2] < 0.5_f32.powf(MIXER_LUMINANCE_STOPS * 0.9));
    }

    #[test]
    fn greys_and_near_whites_are_left_alone() {
        let mixer = ColourMixer {
            hue: [100.0; 8],
            saturation: [100.0; 8],
            luminance: [-100.0; 8],
        };
        for level in [0.0, 0.01, 0.18, 1.0, 8.0] {
            assert_eq!(mixer.apply([level; 3]), [level; 3]);
        }
        let cloud = [0.80, 0.81, 0.83];
        let out = mixer.apply(cloud);
        let lum = |rgb: [f32; 3]| dot(rgb, LUMINANCE);
        assert!((lum(out) / lum(cloud) - 1.0).abs() < 0.02, "{out:?}");
    }

    #[test]
    fn hue_shifts_keep_luminance_and_saturation_minus_100_is_grey() {
        let mut mixer = ColourMixer::NEUTRAL;
        mixer.hue[band("blue")] = 100.0;
        let sky = [0.1, 0.25, 0.7];
        let out = mixer.apply(sky);
        let lum = |rgb: [f32; 3]| dot(rgb, LUMINANCE);
        assert!((lum(out) - lum(sky)).abs() < 1e-5);
        assert!(hue_of(out) > hue_of(sky));

        let mut mixer = ColourMixer::NEUTRAL;
        mixer.saturation[band("green")] = -100.0;
        let leaf = pure(MIX_CENTRES[band("green")]).map(|value| 0.05 + 0.3 * value);
        let out = mixer.apply(leaf);
        assert!((out[0] - out[1]).abs() < 1e-6 && (out[1] - out[2]).abs() < 1e-6);
        assert!((lum(out) - lum(leaf)).abs() < 1e-6);
    }

    #[test]
    fn band_weights_sum_to_one_and_peak_at_the_centre() {
        for (index, centre) in MIX_CENTRES.iter().enumerate() {
            let weights = ColourMixer::band_weights(pure(*centre).map(|v| 0.1 + 0.5 * v));
            assert!((weights[index] - 1.0).abs() < 1e-5, "{index}: {weights:?}");
        }
        for pixel in ring(100) {
            let weights = ColourMixer::band_weights(pixel);
            assert!((weights.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        }
        assert_eq!(ColourMixer::band_weights([0.3; 3]), [0.0; 8]);
    }

    #[test]
    fn calibration_keeps_neutrals_and_turns_primaries_the_documented_way() {
        let calibration = Calibration {
            red_hue: 100.0,
            green_hue: 100.0,
            blue_hue: 100.0,
            red_saturation: 50.0,
            green_saturation: -50.0,
            blue_saturation: 20.0,
            shadows_tint: 0.0,
        };
        for level in [0.0, 0.05, 0.18, 1.0, 4.0] {
            let out = calibration.apply([level; 3]);
            for value in out {
                assert!(
                    (value - level).abs() <= level * 1e-5 + 1e-7,
                    "{level}: {out:?}"
                );
            }
        }
        let red = hue_of(calibration.apply([0.6, 0.1, 0.1]));
        assert!(red > 0.0 && red < 1.0, "red turned to {red}");
        let green = hue_of(calibration.apply([0.1, 0.6, 0.1]));
        assert!(green > 2.0 && green < 3.0, "green turned to {green}");
        let blue = hue_of(calibration.apply([0.1, 0.1, 0.6]));
        assert!(blue > 4.0 && blue < 5.0, "blue turned to {blue}");
    }

    #[test]
    fn primary_saturation_scales_that_primary_s_colours() {
        let chroma = |rgb: [f32; 3]| {
            let lum = dot(rgb, LUMINANCE);
            rgb.iter().map(|value| (value - lum).abs()).sum::<f32>()
        };
        let red = [0.5, 0.1, 0.08];
        let more = Calibration {
            red_saturation: 100.0,
            ..Calibration::NEUTRAL
        };
        let less = Calibration {
            red_saturation: -100.0,
            ..Calibration::NEUTRAL
        };
        assert!(chroma(more.apply(red)) > chroma(red) * 1.2);
        assert!(chroma(less.apply(red)) < chroma(red) * 0.8);
    }

    #[test]
    fn shadows_tint_moves_shadows_only_and_keeps_luminance() {
        let magenta = Calibration {
            shadows_tint: 100.0,
            ..Calibration::NEUTRAL
        };
        let lum = |rgb: [f32; 3]| dot(rgb, LUMINANCE);
        let dark = [0.01; 3];
        let out = magenta.apply(dark);
        assert!(out[1] < out[0] && out[1] < out[2], "{out:?}");
        assert!((lum(out) - lum(dark)).abs() < 1e-7);
        let bright = [0.8; 3];
        let out = magenta.apply(bright);
        assert!((out[1] - out[0]).abs() < 1e-3, "{out:?}");
        let green = Calibration {
            shadows_tint: -100.0,
            ..Calibration::NEUTRAL
        };
        let out = green.apply(dark);
        assert!(out[1] > out[0], "{out:?}");
    }

    #[test]
    fn black_white_turns_the_mixer_off() {
        let mixer = moderate_mixer();
        let uniform = colour_uniform(&mixer, &Calibration::NEUTRAL, true);
        assert_eq!(&uniform[32..36], &[0.0; 4]);
        let uniform = colour_uniform(&mixer, &Calibration::NEUTRAL, false);
        assert_eq!(&uniform[32..35], &[1.0; 3]);
    }

    #[test]
    fn a_saturation_boost_stays_in_gamut_and_keeps_hue_and_luminance() {
        let more = ColourMixer {
            saturation: [100.0; 8],
            ..ColourMixer::NEUTRAL
        };
        for rgb in ring(96)
            .into_iter()
            .chain([[0.9, 0.3, 0.0], [0.2, 0.6, 0.01]])
        {
            let out = more.apply(rgb);
            assert!(out.iter().all(|value| *value >= 0.0), "{rgb:?} -> {out:?}");
            assert!(
                hue_distance(hue_of(out), hue_of(rgb)) < 1e-3,
                "{rgb:?} -> {out:?}"
            );
            assert!((dot(out, LUMINANCE) - dot(rgb, LUMINANCE)).abs() < 1e-5);
        }
        // Monotone in the slider: more never gives less chroma.
        let rgb = [0.5, 0.25, 0.1];
        let mut last = 0.0;
        for step in 0..=20 {
            let mixer = ColourMixer {
                saturation: [5.0 * step as f32; 8],
                ..ColourMixer::NEUTRAL
            };
            let out = mixer.apply(rgb);
            let spread = out[0] - out[2];
            assert!(spread >= last - 1e-6, "step {step}: {spread} < {last}");
            last = spread;
        }
    }

    #[test]
    fn calibration_out_of_gamut_moves_towards_grey_at_the_same_luminance() {
        let calibration = Calibration {
            blue_saturation: 100.0,
            blue_hue: 100.0,
            ..Calibration::NEUTRAL
        };
        for rgb in ring(96) {
            let raw = calibration.matrix();
            let unclipped: [f32; 3] = std::array::from_fn(|row| dot(raw[row], rgb));
            let out = calibration.apply(rgb);
            assert!(out.iter().all(|value| *value >= 0.0), "{rgb:?} -> {out:?}");
            let lum = dot(unclipped, LUMINANCE);
            assert!((dot(out, LUMINANCE) - lum).abs() < 1e-5, "{rgb:?}");
            assert!(
                hue_distance(hue_of(out), hue_of(unclipped)) < 1e-3,
                "{rgb:?} -> {out:?} vs {unclipped:?}"
            );
        }
        assert!(
            ring(96)
                .iter()
                .any(|rgb| (0..3).any(|row| dot(calibration.matrix()[row], *rgb) < 0.0)),
            "the test should reach outside the gamut"
        );
    }

    #[test]
    fn signed_calibration_keeps_the_hue_of_the_pull_towards_grey() {
        let oklab_hue = |rgb: [f32; 3]| {
            let lab = oklab_of(rgb);
            lab[2].atan2(lab[1]).to_degrees()
        };
        let calibrations = [
            Calibration {
                red_saturation: 100.0,
                green_saturation: 100.0,
                blue_saturation: 100.0,
                ..Calibration::NEUTRAL
            },
            Calibration {
                blue_saturation: 100.0,
                blue_hue: 100.0,
                ..Calibration::NEUTRAL
            },
            Calibration {
                red_hue: 100.0,
                red_saturation: 60.0,
                ..Calibration::NEUTRAL
            },
        ];
        let pixels: Vec<[f32; 3]> = ring(96)
            .into_iter()
            .chain((0..48).map(|step| pure(step as f32 / 8.0).map(|v| 0.05 + 0.5 * v)))
            .collect();
        let mut beyond = 0;
        for calibration in calibrations {
            let uniform = calibration.uniform();
            for rgb in &pixels {
                let old = calibrate_with(&uniform, *rgb, false);
                let new = calibrate_with(&uniform, *rgb, true);
                if new.iter().all(|value| *value >= 0.0) {
                    assert_eq!(old, new, "{rgb:?}");
                    continue;
                }
                beyond += 1;
                let turn = (oklab_hue(new) - oklab_hue(old) + 180.0).rem_euclid(360.0) - 180.0;
                assert!(
                    turn.abs() < 0.05,
                    "{rgb:?} turned {turn} degrees: {new:?} vs {old:?}"
                );
            }
        }
        assert!(
            beyond > 20,
            "the test should reach outside the gamut ({beyond})"
        );
    }
}
