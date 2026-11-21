//! Lens ▸ Defringe (#173): removes the purple and green fringes that
//! axial (longitudinal) chromatic aberration leaves along high-contrast
//! edges, mostly from fast lenses wide open. Lateral chromatic aberration
//! is corrected at the source from the lens profile (#167); what remains
//! is colour that sits in a narrow band next to an edge and does not move
//! with a channel shift.
//!
//! The operator is a pre-pass of the spatial stage, on scene-linear
//! working RGB, defined in developed-frame pixels by [`DefringeControls`]
//! and evaluated on one level by a [`DefringeKernel`] resampled to that
//! level's scale. Per pixel, with `Y` the BT.709 luminance, `d = rgb − Y`
//! its chroma and `ℓ = log2(Y⁺ + floor)`:
//!
//! - **Membership** `m ∈ [0, 1]` in a hue range: the hexcone hue (red 0°,
//!   yellow 60°, green 120°, cyan 180°, blue 240°, magenta 300°) inside the
//!   range, feathered by [`HUE_FEATHER`] degrees beyond its ends, times a
//!   saturation gate (neutral pixels have no hue).
//! - **Edge gate** `e`: the smoothstep of the window's luminance range
//!   `max ℓ − min ℓ` in stops. Fringes only live next to strong edges, so
//!   a flat purple or green surface is left alone.
//! - **Object protection** `p`: one less the smoothstep of the window's
//!   (weighted) fraction of in-range pixels. A fringe is a thin band; a
//!   window mostly in range is an object of that colour.
//! - **Target**: the weighted mean relative chroma `c = d / (Y⁺ + floor)`
//!   of the window's out-of-range pixels, shrunk towards neutral where
//!   there are few, and limited to the pixel's own relative chroma. The
//!   pixel's chroma is moved towards `c_t · Y⁺` by
//!   `a = min(1, s_purple · m_purple + s_green · m_green) · e · p`.
//!
//! Each chroma has zero luminance, so luminance is kept exactly; the
//! target never has more chroma than the pixel, so saturation is never
//! added; and the blend is convex, so a non-negative pixel stays
//! non-negative. The window is square, its maximum, minimum and weighted
//! sums separable into a row and a column pass, mirrored operation for
//! operation by `viewport-renderer`'s `defringe.wgsl`. Taps outside the
//! plane are dropped. At amounts of 0 the kernel is inactive and nothing
//! runs, so the stage is exactly what it was before Defringe.
//!
//! The design is this project's own.

use crate::mask::smoothstep;
use crate::spatial::par_map;
use crate::tone::LUMINANCE;

/// The widest window a defringe kernel reads, in level pixels per axis
/// (its band at Amount 20 on a 1:1 level).
pub const MAX_DEFRINGE_RADIUS: u32 = 6;
/// Weights `w[0..=MAX_DEFRINGE_RADIUS]` of the window, by distance.
pub const DEFRINGE_TAPS: usize = MAX_DEFRINGE_RADIUS as usize + 1;
/// Floats in [`DefringeKernel::uniform`].
pub const DEFRINGE_UNIFORM_LEN: usize = 24;
/// Degrees beyond each end of a hue range over which membership fades.
pub const HUE_FEATHER: f32 = 10.0;
/// The saturation (`(max − min) / max`) gate on membership.
pub const SATURATION_GATE: (f32, f32) = (0.03, 0.1);
/// The edge gate: the window's luminance range in stops.
pub const EDGE_GATE: (f32, f32) = (1.0, 2.5);
/// The object protection: the window's fraction of in-range pixels.
pub const OBJECT_GATE: (f32, f32) = (0.7, 0.95);
/// The floor of `ℓ = log2(Y⁺ + floor)` and of the relative chroma.
pub const DEFRINGE_FLOOR: f32 = 0.01;
/// How strongly the target shrinks towards neutral where the window has
/// few out-of-range pixels: their weight against this share of the window.
pub const NEUTRAL_PULL: f32 = 0.05;

/// The Lens ▸ Defringe controls (#173), in slider units. Amounts are
/// `0..=20`; at 0 (the default) a colour is off. Hues are degrees
/// `0..=360` of the hexcone hue; a range whose maximum is below its
/// minimum wraps through 0° (330° to 20° takes in magenta and red), and
/// one whose ends are equal is empty.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DefringeControls {
    pub purple_amount: f32,
    pub purple_hue_min: f32,
    pub purple_hue_max: f32,
    pub green_amount: f32,
    pub green_hue_min: f32,
    pub green_hue_max: f32,
}

impl DefringeControls {
    pub const OFF: Self = Self {
        purple_amount: 0.0,
        purple_hue_min: 250.0,
        purple_hue_max: 320.0,
        green_amount: 0.0,
        green_hue_min: 90.0,
        green_hue_max: 150.0,
    };
    pub const AMOUNT_MAX: f32 = 20.0;
    pub const HUE_MAX: f32 = 360.0;

    pub fn is_default(&self) -> bool {
        *self == Self::OFF
    }

    /// Whether either colour removes anything.
    pub fn is_active(&self) -> bool {
        (self.purple_amount > 0.0 && self.purple_hue_max != self.purple_hue_min)
            || (self.green_amount > 0.0 && self.green_hue_max != self.green_hue_min)
    }

    /// The exact bits that identify the controls (stage keys).
    pub fn key_bits(&self) -> [u32; 6] {
        [
            self.purple_amount,
            self.purple_hue_min,
            self.purple_hue_max,
            self.green_amount,
            self.green_hue_min,
            self.green_hue_max,
        ]
        .map(f32::to_bits)
    }

    /// The strength of one colour at `amount`: full from Amount 4, where
    /// higher amounts only widen the band.
    pub fn strength(amount: f32) -> f32 {
        (amount / 4.0).clamp(0.0, 1.0)
    }

    /// The band's radius in developed pixels: `0.5 + A / 4` for the larger
    /// amount, so 0.75 at 1 and 5.5 at 20.
    pub fn radius(&self) -> f32 {
        0.5 + self
            .purple_amount
            .max(self.green_amount)
            .clamp(0.0, Self::AMOUNT_MAX)
            / 4.0
    }

    /// The kernel for one level: `level_scale` level pixels per developed
    /// pixel. Inactive controls give [`DefringeKernel::OFF`].
    pub fn kernel(&self, level_scale: f64) -> DefringeKernel {
        if !self.is_active() {
            return DefringeKernel::OFF;
        }
        let colour = |amount: f32, min: f32, max: f32| {
            if amount > 0.0 && max != min {
                [Self::strength(amount), min, max]
            } else {
                [0.0, 0.0, 0.0]
            }
        };
        // A tapered box: full weight to `R`, the next ring weighted by the
        // fraction past it, so the band widens continuously with Amount.
        // At least one ring, so a coarse level still sees its edges.
        let reach = (f64::from(self.radius()) * level_scale.max(0.0))
            .min(f64::from(MAX_DEFRINGE_RADIUS)) as f32;
        let radius = (reach.ceil() as u32).clamp(1, MAX_DEFRINGE_RADIUS);
        let mut taps = [0.0; DEFRINGE_TAPS];
        taps[0] = 1.0;
        for (t, tap) in taps.iter_mut().enumerate().skip(1) {
            if t as u32 <= radius {
                *tap = (reach + 1.0 - t as f32).clamp(0.0, 1.0).max(1.0 / 64.0);
            }
        }
        DefringeKernel {
            taps,
            radius,
            purple: colour(self.purple_amount, self.purple_hue_min, self.purple_hue_max),
            green: colour(self.green_amount, self.green_hue_min, self.green_hue_max),
        }
    }
}

impl Default for DefringeControls {
    fn default() -> Self {
        Self::OFF
    }
}

/// [`DefringeControls`] resampled to one level, ready to evaluate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DefringeKernel {
    /// The window's weights by distance; `taps[0]` is 1.
    pub taps: [f32; DEFRINGE_TAPS],
    /// Level pixels the window reaches per axis; 0 while inactive.
    pub radius: u32,
    /// Strength, minimum and maximum hue of each colour; strength 0 is off.
    pub purple: [f32; 3],
    pub green: [f32; 3],
}

/// One plane row after [`DefringeKernel::row`], the row pass.
#[derive(Clone, Debug)]
pub struct DefringeRow {
    pixels: Vec<[f32; 3]>,
    /// Per pixel, along the row: `max ℓ`, `min ℓ`, `Σw`, `Σw·M`, and
    /// `Σw(1 − M)·c`, `Σw(1 − M)`.
    sums: Vec<[f32; 8]>,
}

impl DefringeRow {
    /// The row's input pixels.
    pub fn pixels(&self) -> &[[f32; 3]] {
        &self.pixels
    }
}

/// What the row pass needs of one pixel.
#[derive(Clone, Copy, Debug)]
struct Prepared {
    log: f32,
    /// Membership in either active range.
    member: f32,
    /// Relative chroma.
    chroma: [f32; 3],
}

impl DefringeKernel {
    pub const OFF: Self = Self {
        taps: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        radius: 0,
        purple: [0.0; 3],
        green: [0.0; 3],
    };

    /// Whether the kernel changes anything; an inactive one is not run.
    pub const fn is_active(&self) -> bool {
        self.radius > 0 && (self.purple[0] > 0.0 || self.green[0] > 0.0)
    }

    /// Level pixels the kernel reads beyond each output pixel, per axis.
    pub const fn reach(&self) -> u32 {
        if self.is_active() { self.radius } else { 0 }
    }

    /// `defringe.wgsl`'s uniform: the taps and radius, each colour's
    /// strength and range, the gates and the constants.
    pub fn uniform(&self) -> [f32; DEFRINGE_UNIFORM_LEN] {
        let mut values = [0.0; DEFRINGE_UNIFORM_LEN];
        values[..DEFRINGE_TAPS].copy_from_slice(&self.taps);
        values[7] = self.radius as f32;
        values[8..11].copy_from_slice(&self.purple);
        values[11] = NEUTRAL_PULL;
        values[12..15].copy_from_slice(&self.green);
        values[15] = DEFRINGE_FLOOR;
        values[16..20].copy_from_slice(&[EDGE_GATE.0, EDGE_GATE.1, OBJECT_GATE.0, OBJECT_GATE.1]);
        values[20..24].copy_from_slice(&[HUE_FEATHER, SATURATION_GATE.0, SATURATION_GATE.1, 0.0]);
        values
    }

    /// Membership of a pixel in each colour's range, `(purple, green)`.
    pub fn membership(&self, rgb: [f32; 3]) -> (f32, f32) {
        let high = rgb[0].max(rgb[1]).max(rgb[2]);
        let low = rgb[0].min(rgb[1]).min(rgb[2]);
        let delta = high - low;
        if high <= 0.0 || delta <= 0.0 {
            return (0.0, 0.0);
        }
        let saturation = smoothstep(SATURATION_GATE.0, SATURATION_GATE.1, delta / high);
        if saturation <= 0.0 {
            return (0.0, 0.0);
        }
        let hue = hue(rgb, high, delta);
        (
            in_range(hue, self.purple) * saturation,
            in_range(hue, self.green) * saturation,
        )
    }

    fn prepare(&self, rgb: [f32; 3]) -> Prepared {
        let luma = luminance(rgb).max(0.0);
        let (purple, green) = self.membership(rgb);
        let scale = 1.0 / (luma + DEFRINGE_FLOOR);
        let luma_signed = luminance(rgb);
        Prepared {
            log: (luma + DEFRINGE_FLOOR).log2(),
            member: purple.max(green),
            chroma: rgb.map(|value| (value - luma_signed) * scale),
        }
    }

    /// The row pass over one plane row of scene-linear RGB. Rows are
    /// independent; [`Self::finish_row`] combines them.
    pub fn row(&self, pixels: Vec<[f32; 3]>) -> DefringeRow {
        let prepared: Vec<Prepared> = pixels.iter().map(|rgb| self.prepare(*rgb)).collect();
        let width = pixels.len() as isize;
        let radius = self.radius as isize;
        let sums = (0..width)
            .map(|x| {
                let mut sums = [
                    f32::NEG_INFINITY,
                    f32::INFINITY,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                ];
                for t in -radius..=radius {
                    let q = x + t;
                    if q < 0 || q >= width {
                        continue;
                    }
                    let p = prepared[q as usize];
                    let w = self.taps[t.unsigned_abs()];
                    let out = w * (1.0 - p.member);
                    sums[0] = sums[0].max(p.log);
                    sums[1] = sums[1].min(p.log);
                    sums[2] += w;
                    sums[3] += w * p.member;
                    sums[4] += out * p.chroma[0];
                    sums[5] += out * p.chroma[1];
                    sums[6] += out * p.chroma[2];
                    sums[7] += out;
                }
                sums
            })
            .collect();
        DefringeRow { pixels, sums }
    }

    /// The column pass for one plane row: `window` holds the row passes of
    /// the plane rows within [`Self::reach`] of it (fewer at the plane's
    /// edges), the row itself at `centre`.
    pub fn finish_row(&self, window: &[&DefringeRow], centre: usize) -> Vec<[f32; 3]> {
        let row = window[centre];
        (0..row.pixels.len())
            .map(|x| {
                let mut sums = [
                    f32::NEG_INFINITY,
                    f32::INFINITY,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                ];
                for (q, other) in window.iter().enumerate() {
                    let w = self.taps[q.abs_diff(centre)];
                    let s = other.sums[x];
                    sums[0] = sums[0].max(s[0]);
                    sums[1] = sums[1].min(s[1]);
                    for k in 2..8 {
                        sums[k] += w * s[k];
                    }
                }
                self.pixel(row.pixels[x], &sums)
            })
            .collect()
    }

    /// One output pixel from its input and the window's sums.
    fn pixel(&self, rgb: [f32; 3], sums: &[f32; 8]) -> [f32; 3] {
        let (purple, green) = self.membership(rgb);
        let pull = (self.purple[0] * purple + self.green[0] * green).min(1.0);
        if pull <= 0.0 {
            return rgb;
        }
        let edge = smoothstep(EDGE_GATE.0, EDGE_GATE.1, sums[0] - sums[1]);
        let fraction = sums[3] / sums[2];
        let protect = 1.0 - smoothstep(OBJECT_GATE.0, OBJECT_GATE.1, fraction);
        let amount = pull * edge * protect;
        if amount <= 0.0 {
            return rgb;
        }
        let luma_signed = luminance(rgb);
        let luma = luma_signed.max(0.0);
        let own = rgb.map(|value| (value - luma_signed) / (luma + DEFRINGE_FLOOR));
        let share = 1.0 / (sums[7] + NEUTRAL_PULL * sums[2]);
        let mut target = [sums[4] * share, sums[5] * share, sums[6] * share];
        let norm = |c: [f32; 3]| (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
        let (own_norm, target_norm) = (norm(own), norm(target));
        if target_norm > own_norm {
            let limit = own_norm / target_norm;
            target = target.map(|value| value * limit);
        }
        let mut out = rgb;
        for channel in 0..3 {
            let chroma = rgb[channel] - luma_signed;
            out[channel] = rgb[channel] + amount * (target[channel] * luma - chroma);
        }
        out
    }

    /// The CPU reference over a whole `width × height` plane of
    /// scene-linear RGB (row-major); an inactive kernel copies it.
    pub fn apply(&self, width: usize, height: usize, pixels: &[[f32; 3]]) -> Vec<[f32; 3]> {
        assert_eq!(pixels.len(), width * height, "plane size");
        if !self.is_active() || pixels.is_empty() {
            return pixels.to_vec();
        }
        let rows = par_map(height, |y| self.row(pixels[y * width..][..width].to_vec()));
        let reach = self.reach() as usize;
        par_map(height, |y| {
            let first = y.saturating_sub(reach);
            let window: Vec<&DefringeRow> =
                rows[first..(y + reach + 1).min(height)].iter().collect();
            self.finish_row(&window, y - first)
        })
        .concat()
    }
}

fn luminance(rgb: [f32; 3]) -> f32 {
    rgb[0] * LUMINANCE[0] + rgb[1] * LUMINANCE[1] + rgb[2] * LUMINANCE[2]
}

/// The hexcone hue in degrees of a pixel whose largest channel is `high`
/// and range `delta > 0`.
fn hue(rgb: [f32; 3], high: f32, delta: f32) -> f32 {
    let [r, g, b] = rgb;
    let sixth = if high == r {
        (g - b) / delta
    } else if high == g {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };
    let hue = 60.0 * sixth;
    if hue < 0.0 { hue + 360.0 } else { hue }
}

/// Membership of `hue` in `[strength, min, max]`'s range, feathered, the
/// hue circle wrapped so a feather past 0° or 360° reaches round.
fn in_range(hue: f32, colour: [f32; 3]) -> f32 {
    let [strength, min, max] = colour;
    if strength <= 0.0 || max == min {
        return 0.0;
    }
    let max = if max < min { max + 360.0 } else { max };
    let at = |h: f32| {
        smoothstep(min - HUE_FEATHER, min, h) * (1.0 - smoothstep(max, max + HUE_FEATHER, h))
    };
    at(hue).max(at(hue - 360.0)).max(at(hue + 360.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PURPLE: DefringeControls = DefringeControls {
        purple_amount: 10.0,
        ..DefringeControls::OFF
    };

    /// A bright neutral highlight on the left, a dark neutral background
    /// on the right, and a purple band of `band` pixels on the dark side.
    fn fringed_edge(width: usize, height: usize, band: usize) -> Vec<[f32; 3]> {
        let mut pixels = Vec::with_capacity(width * height);
        for _ in 0..height {
            for x in 0..width {
                let edge = width / 2;
                pixels.push(if x < edge {
                    [4.0, 4.0, 4.0]
                } else if x < edge + band {
                    [0.12, 0.03, 0.2]
                } else {
                    [0.04, 0.04, 0.04]
                });
            }
        }
        pixels
    }

    fn luma(rgb: [f32; 3]) -> f32 {
        luminance(rgb)
    }

    fn saturation(rgb: [f32; 3]) -> f32 {
        let high = rgb[0].max(rgb[1]).max(rgb[2]);
        let low = rgb[0].min(rgb[1]).min(rgb[2]);
        (high - low) / high
    }

    #[test]
    fn off_is_inactive_and_an_exact_copy() {
        assert!(!DefringeControls::OFF.is_active());
        assert_eq!(DefringeControls::OFF.kernel(1.0), DefringeKernel::OFF);
        assert_eq!(DefringeKernel::OFF.reach(), 0);
        let pixels = fringed_edge(32, 4, 3);
        assert_eq!(DefringeKernel::OFF.apply(32, 4, &pixels), pixels);
        // An empty range is off whatever its amount.
        let empty = DefringeControls {
            purple_amount: 20.0,
            purple_hue_min: 300.0,
            purple_hue_max: 300.0,
            ..DefringeControls::OFF
        };
        assert!(!empty.is_active());
    }

    #[test]
    fn the_band_widens_with_amount_within_the_maximum_reach() {
        let at = |amount: f32, scale: f64| {
            DefringeControls {
                green_amount: amount,
                ..DefringeControls::OFF
            }
            .kernel(scale)
        };
        assert_eq!(at(1.0, 1.0).radius, 1);
        assert_eq!(at(20.0, 1.0).radius, MAX_DEFRINGE_RADIUS);
        assert_eq!(at(20.0, 0.5).radius, 3);
        // A coarse level still reads one ring.
        assert_eq!(at(20.0, 1.0 / 16.0).radius, 1);
        let mut previous = 0.0;
        for step in 1..=40 {
            let kernel = at(step as f32 * 0.5, 1.0);
            let width: f32 = kernel.taps.iter().sum();
            assert!(width >= previous, "{step}");
            previous = width;
            assert!(kernel.reach() <= MAX_DEFRINGE_RADIUS);
        }
    }

    #[test]
    fn hues_follow_the_hexcone() {
        for (rgb, expected) in [
            ([1.0, 0.0, 0.0], 0.0),
            ([1.0, 1.0, 0.0], 60.0),
            ([0.0, 1.0, 0.0], 120.0),
            ([0.0, 1.0, 1.0], 180.0),
            ([0.0, 0.0, 1.0], 240.0),
            ([1.0, 0.0, 1.0], 300.0),
            ([0.5, 0.2, 0.8], 270.0),
        ] {
            let rgb: [f32; 3] = rgb;
            let high = rgb[0].max(rgb[1]).max(rgb[2]);
            let low = rgb[0].min(rgb[1]).min(rgb[2]);
            assert!(
                (hue(rgb, high, high - low) - expected).abs() < 1e-4,
                "{rgb:?}"
            );
        }
        // The feather wraps round the circle.
        assert!(in_range(355.0, [1.0, 0.0, 30.0]) > 0.0);
        assert!(in_range(5.0, [1.0, 320.0, 360.0]) > 0.0);
        assert_eq!(in_range(180.0, [1.0, 250.0, 320.0]), 0.0);
        assert_eq!(in_range(285.0, [1.0, 250.0, 320.0]), 1.0);
        // A reversed range wraps through 0°; equal ends are empty.
        assert_eq!(in_range(350.0, [1.0, 330.0, 20.0]), 1.0);
        assert_eq!(in_range(10.0, [1.0, 330.0, 20.0]), 1.0);
        assert_eq!(in_range(180.0, [1.0, 330.0, 20.0]), 0.0);
        assert_eq!(in_range(90.0, [1.0, 90.0, 90.0]), 0.0);
    }

    #[test]
    fn a_purple_fringe_at_a_strong_edge_is_neutralised_keeping_luminance() {
        let (width, height) = (40, 6);
        let pixels = fringed_edge(width, height, 3);
        let kernel = PURPLE.kernel(1.0);
        let out = kernel.apply(width, height, &pixels);
        for y in 0..height {
            for x in 0..width {
                let (before, after) = (pixels[y * width + x], out[y * width + x]);
                assert!((luma(before) - luma(after)).abs() < 1e-5, "{x} {y}");
                assert!(saturation(after) <= saturation(before) + 1e-5, "{x} {y}");
                assert!(after.iter().all(|value| *value >= 0.0));
                if (20..23).contains(&x) {
                    assert!(
                        saturation(after) < 0.25 * saturation(before),
                        "{x}: {after:?}"
                    );
                } else {
                    assert_eq!(before, after, "{x} {y} is out of range");
                }
            }
        }
    }

    #[test]
    fn a_purple_object_away_from_strong_edges_is_kept() {
        // A flat purple field with a soft step in it.
        let (width, height) = (40, 8);
        let mut pixels = vec![[0.12, 0.03, 0.2]; width * height];
        for y in 0..height {
            for x in 20..width {
                pixels[y * width + x] = [0.2, 0.05, 0.33];
            }
        }
        let out = PURPLE.kernel(1.0).apply(width, height, &pixels);
        assert_eq!(out, pixels);
        // A large purple object against a bright sky: its interior is
        // kept (the window is all purple), only a rim may change.
        let pixels = fringed_edge(60, 8, 24);
        let out = PURPLE.kernel(1.0).apply(60, 8, &pixels);
        for y in 0..8 {
            for x in 36..54 {
                assert_eq!(pixels[y * 60 + x], out[y * 60 + x], "{x}");
            }
        }
    }

    #[test]
    fn green_is_independent_of_purple() {
        let (width, height) = (40, 4);
        let mut pixels = fringed_edge(width, height, 3);
        for y in 0..height {
            pixels[y * width + 21] = [0.05, 0.12, 0.03];
        }
        let out = PURPLE.kernel(1.0).apply(width, height, &pixels);
        assert_eq!(out[21], pixels[21], "purple only leaves green");
        let both = DefringeControls {
            green_amount: 10.0,
            ..PURPLE
        };
        let out = both.kernel(1.0).apply(width, height, &pixels);
        assert!(saturation(out[21]) < 0.5 * saturation(pixels[21]));
    }

    #[test]
    fn rows_and_columns_are_symmetric() {
        let (width, height) = (24, 24);
        let rows = fringed_edge(width, height, 3);
        let mut columns = rows.clone();
        for y in 0..height {
            for x in 0..width {
                columns[x * width + y] = rows[y * width + x];
            }
        }
        let kernel = PURPLE.kernel(1.0);
        let (a, b) = (
            kernel.apply(width, height, &rows),
            kernel.apply(width, height, &columns),
        );
        for y in 0..height {
            for x in 0..width {
                let (p, q) = (a[y * width + x], b[x * width + y]);
                for channel in 0..3 {
                    assert!((p[channel] - q[channel]).abs() < 1e-5, "{x} {y}");
                }
            }
        }
    }

    #[test]
    fn a_tile_of_the_plane_matches_the_plane_within_its_reach() {
        let (width, height) = (48, 20);
        let mut pixels = fringed_edge(width, height, 4);
        for (index, pixel) in pixels.iter_mut().enumerate() {
            let wobble = ((index * 7919) % 97) as f32 / 970.0;
            pixel[1] *= 1.0 + wobble;
        }
        let kernel = DefringeControls {
            purple_amount: 20.0,
            green_amount: 8.0,
            ..DefringeControls::OFF
        }
        .kernel(1.0);
        let whole = kernel.apply(width, height, &pixels);
        let reach = kernel.reach() as usize;
        let (x0, y0, w, h) = (10, 3, 30, 14);
        let tile: Vec<[f32; 3]> = (y0..y0 + h)
            .flat_map(|y| pixels[y * width + x0..][..w].to_vec())
            .collect();
        let part = kernel.apply(w, h, &tile);
        for y in reach..h - reach {
            for x in reach..w - reach {
                assert_eq!(part[y * w + x], whole[(y0 + y) * width + x0 + x], "{x} {y}");
            }
        }
    }
}
