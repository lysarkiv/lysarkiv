//! Detail ▸ Noise Reduction (#321): the controls, and Luminance's joint
//! bilateral pre-pass of the spatial stage (process 17 and later).
//!
//! The method was chosen in #340 (docs/tech/noise-reduction-evaluation.md):
//! of bounded patch non-local means, à-trous wavelet shrinkage and a joint
//! bilateral filter, the bilateral gave the best measured quality per
//! millisecond on the tiled GPU pipeline. It is classical (Tomasi and
//! Manduchi 1998); there is no learned model anywhere.
//!
//! Each pixel is taken to the signal `s = (ℓ, cr, cb)`: `ℓ = log2(Y⁺ +
//! floor)` (BT.709 `Y`) and the relative chroma `(R − Y, B − Y) / (Y⁺ +
//! floor)`. Over a 7 × 7 window (a Gaussian of 2 developed pixels, cut at
//! [`MAX_NOISE_RADIUS`] level pixels) each neighbour `q` weighs
//!
//! `w = g(dx) · g(dy) · exp(−(Σ_k ((s_q,k − s_p,k) / σ_k)²) / (3 · 2k²))`
//!
//! with `σ_k` the capture's noise in each channel (the ISO noise model of
//! Texture's gate and noise-aware sharpening, #172 and #176, on the level)
//! and `k` the strength. Only `ℓ` is averaged: `ℓ̄ = Σ w ℓ / Σ w`. The
//! chroma takes part in the distance (a colour edge of equal luminance is
//! still an edge) but is left to Colour, which is the stage's existing
//! edge-aware chroma noise reduction.
//!
//! Contrast puts back the part of the removed residual `r = ℓ − ℓ̄` that
//! stands out from the noise: `ℓ' = ℓ̄ + c · r · smoothstep(1, 3, |r| / σ_ℓ)`.
//! The pixel then keeps its relative chroma at the new luminance:
//! `rgb' = rgb + Δ · (1 + (rgb − Y) / base)` with `Δ = 2^ℓ' − 2^ℓ`, which
//! changes `Y` by exactly `Δ`, keeps hue and saturation, and is the identity
//! when `ℓ' = ℓ`.
//!
//! Everything a pixel reads is within its window, and every sum runs in a
//! fixed order, so tiles, regions and repeated renders agree exactly.

use crate::LUMINANCE;

/// The furthest the pre-pass reaches, in level pixels per axis.
pub const MAX_NOISE_RADIUS: u32 = 3;
/// Spatial taps per axis (distance `0..=MAX_NOISE_RADIUS`).
pub const NOISE_TAPS: usize = MAX_NOISE_RADIUS as usize + 1;
/// `f32` values in [`NoiseReductionKernel::uniform`].
pub const NOISE_UNIFORM_LEN: usize = 12;
/// Scene-linear floor added before the logarithm.
pub const NOISE_FLOOR: f32 = 0.01;
/// The window's Gaussian radius, in developed pixels (#340's candidate).
pub const NOISE_SIGMA: f32 = 2.0;

/// The Detail ▸ Noise Reduction controls (#321), in slider units, all
/// `0..=100`. They apply from process 17 on
/// ([`crate::ProcessVersion::has_noise_reduction_controls`]); the defaults
/// render exactly as process 16 (Luminance off, Colour at the automatic
/// level).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoiseReductionControls {
    /// How strongly luminance noise is smoothed; 0 is off.
    pub luminance: f32,
    /// Low values smooth more; high values keep more fine detail.
    pub luminance_detail: f32,
    /// High values put back contrast that stands out from the noise.
    pub luminance_contrast: f32,
    /// How far colour noise is averaged; 25 is processes 6 to 16's
    /// automatic level and 0 is off.
    pub colour: f32,
    /// High values keep colour from crossing finer luminance edges.
    pub colour_detail: f32,
    /// High values also average larger colour blotches; low values only
    /// the finest speckle.
    pub colour_smoothness: f32,
}

impl NoiseReductionControls {
    pub const DEFAULT: Self = Self {
        luminance: 0.0,
        luminance_detail: 50.0,
        luminance_contrast: 0.0,
        colour: 25.0,
        colour_detail: 50.0,
        colour_smoothness: 50.0,
    };
    pub const MAX: f32 = 100.0;

    pub fn is_default(&self) -> bool {
        *self == Self::DEFAULT
    }

    /// Luminance's strength `k`: `L / 50` (so 50 is #340's strength 1),
    /// times `2^((50 − Detail) / 50)`: Detail 0 smooths twice as far into
    /// the noise, Detail 100 half as far. 0 while Luminance is off.
    pub fn luminance_strength(&self) -> f32 {
        if self.luminance <= 0.0 {
            return 0.0;
        }
        (self.luminance / 50.0) * ((50.0 - self.luminance_detail) / 50.0).exp2()
    }

    /// Colour's amount, `C / 25`: the default is exactly 1 (the automatic
    /// radius) and 0 is off; see [`crate::ChromaNoiseReduction::scale`].
    pub fn colour_scale(&self) -> f32 {
        self.colour.max(0.0) / Self::DEFAULT.colour
    }

    /// Colour Detail's multiple of the chroma average's luminance range:
    /// `2^((50 − D) / 25)`, exactly 1 at the default.
    pub fn colour_range_scale(&self) -> f32 {
        ((Self::DEFAULT.colour_detail - self.colour_detail) / 25.0).exp2()
    }

    /// Colour Smoothness as the chroma kernel's shape, `−1..=1`: 0 (the
    /// default) is the Gaussian; positive blends in one twice as wide,
    /// negative one half as wide.
    pub fn colour_shape(&self) -> f32 {
        ((self.colour_smoothness - Self::DEFAULT.colour_smoothness) / 50.0).clamp(-1.0, 1.0)
    }
}

impl Default for NoiseReductionControls {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Luminance noise reduction in developed-frame units, part of a
/// [`crate::SpatialLook`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LuminanceNoiseReduction {
    /// The strength `k` (0 is off): the range is `k` noise deviations.
    pub strength: f32,
    /// Contrast's share of the residual put back, `0..=1`.
    pub contrast: f32,
    /// The window's Gaussian radius, in developed pixels.
    pub sigma: f32,
    /// The relative chroma's noise as a multiple of `ℓ`'s (measured,
    /// docs/tech/noise-reduction.md).
    pub chroma_ratio: f32,
}

impl LuminanceNoiseReduction {
    /// Off: no pass runs.
    pub const OFF: Self = Self {
        strength: 0.0,
        contrast: 0.0,
        sigma: NOISE_SIGMA,
        chroma_ratio: CHROMA_NOISE_RATIO,
    };

    /// The pass for the controls.
    pub fn for_controls(controls: &NoiseReductionControls) -> Self {
        Self {
            strength: controls.luminance_strength(),
            contrast: (controls.luminance_contrast / NoiseReductionControls::MAX).clamp(0.0, 1.0),
            ..Self::OFF
        }
    }

    pub fn is_active(&self) -> bool {
        self.strength > 0.0
    }

    pub fn key_bits(&self) -> [u32; 4] {
        [self.strength, self.contrast, self.sigma, self.chroma_ratio].map(f32::to_bits)
    }

    /// The pass on a level `level_scale` level pixels per developed pixel,
    /// for a capture whose luminance noise (stops of `ℓ`) on that level is
    /// `noise`.
    pub fn kernel(&self, level_scale: f64, noise: f32) -> NoiseReductionKernel {
        if !self.is_active() {
            return NoiseReductionKernel::OFF;
        }
        let sigma = f64::from(self.sigma) * level_scale.max(0.0);
        let radius = ((3.0 * sigma).ceil() as u32).clamp(1, MAX_NOISE_RADIUS);
        let mut taps = [0.0; NOISE_TAPS];
        for (t, tap) in taps.iter_mut().enumerate().take(radius as usize + 1) {
            *tap = if sigma > 0.0 {
                (-((t * t) as f64) / (2.0 * sigma * sigma)).exp() as f32
            } else {
                f32::from(u8::from(t == 0))
            };
        }
        let noise = noise.max(1e-6);
        NoiseReductionKernel {
            radius,
            taps,
            inverse_noise: [
                1.0 / noise,
                1.0 / (noise * self.chroma_ratio),
                1.0 / (noise * self.chroma_ratio),
            ],
            range_scale: 1.0 / (3.0 * 2.0 * self.strength * self.strength),
            contrast: self.contrast,
            noise,
            preview: false,
        }
    }
}

/// The relative chroma's noise as a multiple of `ℓ`'s: the median over 51
/// high-ISO captures from 13 bodies (quartiles 1.14 and 1.44,
/// docs/tech/noise-reduction.md).
pub const CHROMA_NOISE_RATIO: f32 = 1.25;

/// [`LuminanceNoiseReduction`] resampled to one level, ready to evaluate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoiseReductionKernel {
    /// Level pixels read beyond each output pixel; 0 is off.
    pub radius: u32,
    /// The window's Gaussian, `taps[|d|]` per axis (`taps[0] = 1`).
    pub taps: [f32; NOISE_TAPS],
    /// `1 / σ` of `ℓ`, `cr` and `cb`.
    pub inverse_noise: [f32; 3],
    /// `1 / (3 · 2k²)`.
    pub range_scale: f32,
    pub contrast: f32,
    /// `σ_ℓ`, Contrast's unit.
    pub noise: f32,
    /// Draw the noise mask instead of the photo (Alt-drag, #321).
    pub preview: bool,
}

/// One plane row's signal, the pre-pass's first step.
#[derive(Clone, Debug)]
pub struct NoiseRow {
    pixels: Vec<[f32; 3]>,
    signal: Vec<[f32; 3]>,
}

impl NoiseRow {
    pub fn pixels(&self) -> &[[f32; 3]] {
        &self.pixels
    }
}

/// `smoothstep(edge0, edge1, x)`.
fn ramp(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `(ℓ, cr, cb)` and the base `Y⁺ + floor`.
fn signal(rgb: [f32; 3]) -> ([f32; 3], f32) {
    let y = rgb[0] * LUMINANCE[0] + rgb[1] * LUMINANCE[1] + rgb[2] * LUMINANCE[2];
    let base = y.max(0.0) + NOISE_FLOOR;
    ([base.log2(), (rgb[0] - y) / base, (rgb[2] - y) / base], y)
}

impl NoiseReductionKernel {
    pub const OFF: Self = Self {
        radius: 0,
        taps: [1.0, 0.0, 0.0, 0.0],
        inverse_noise: [0.0; 3],
        range_scale: 0.0,
        contrast: 0.0,
        noise: 0.0,
        preview: false,
    };

    pub const fn is_active(&self) -> bool {
        self.radius > 0
    }

    /// Level pixels the pass reads beyond each output pixel, per axis.
    pub const fn reach(&self) -> u32 {
        self.radius
    }

    pub const fn with_preview(mut self, preview: bool) -> Self {
        self.preview = preview;
        self
    }

    /// The shader's uniform: the taps, `[1/σ_ℓ, 1/σ_cr, 1/σ_cb,
    /// range_scale]` and `[contrast, σ_ℓ, radius, preview]`.
    pub fn uniform(&self) -> [f32; NOISE_UNIFORM_LEN] {
        let [a, b, c, d] = self.taps;
        let [l, cr, cb] = self.inverse_noise;
        [
            a,
            b,
            c,
            d,
            l,
            cr,
            cb,
            self.range_scale,
            self.contrast,
            self.noise,
            self.radius as f32,
            f32::from(u8::from(self.preview)),
        ]
    }

    /// The first step over one plane row: its signal.
    pub fn row(&self, pixels: Vec<[f32; 3]>) -> NoiseRow {
        let signal = pixels.iter().map(|&rgb| signal(rgb).0).collect();
        NoiseRow { pixels, signal }
    }

    /// The pass's output for the row `window[centre]`, `window` being the
    /// plane rows within [`Self::reach`] of it (fewer at the plane's top
    /// and bottom).
    pub fn finish_row(&self, window: &[&NoiseRow], centre: usize) -> Vec<[f32; 3]> {
        let row = window[centre];
        let width = row.pixels.len();
        let reach = self.radius as isize;
        (0..width)
            .map(|x| {
                let rgb = row.pixels[x];
                let s = row.signal[x];
                let (mut sum, mut weights, mut spatial) = (0.0_f32, 0.0_f32, 0.0_f32);
                for dy in -reach..=reach {
                    let Some(other) = centre.checked_add_signed(dy).and_then(|y| window.get(y))
                    else {
                        continue;
                    };
                    let wy = self.taps[dy.unsigned_abs()];
                    for dx in -reach..=reach {
                        let Some(q) = x.checked_add_signed(dx).filter(|&q| q < width) else {
                            continue;
                        };
                        let o = other.signal[q];
                        let ws = wy * self.taps[dx.unsigned_abs()];
                        let mut distance = 0.0;
                        for c in 0..3 {
                            let d = (o[c] - s[c]) * self.inverse_noise[c];
                            distance += d * d;
                        }
                        let w = ws * (-distance * self.range_scale).exp();
                        sum += w * o[0];
                        weights += w;
                        spatial += ws;
                    }
                }
                let smoothed = sum / weights;
                let residual = s[0] - smoothed;
                let kept = self.contrast * ramp(1.0, 3.0, residual.abs() / self.noise);
                if self.preview {
                    // The share of the result the neighbours make, against
                    // a flat patch's, less what Contrast puts back: white is
                    // smoothed, black kept.
                    let flat = 1.0 - 1.0 / spatial;
                    let share = if flat > 0.0 {
                        ((1.0 - 1.0 / weights) / flat).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    return [crate::preview_linear(share * (1.0 - kept)); 3];
                }
                let target = smoothed + kept * residual;
                let base = s[0].exp2();
                let delta = target.exp2() - base;
                let (_, y) = signal(rgb);
                rgb.map(|v| v + delta * (1.0 + (v - y) / base))
            })
            .collect()
    }

    /// The CPU reference over a whole `width × height` plane (row-major).
    pub fn apply(&self, width: usize, height: usize, pixels: &[[f32; 3]]) -> Vec<[f32; 3]> {
        assert_eq!(pixels.len(), width * height, "plane size");
        if !self.is_active() {
            return if self.preview {
                vec![[crate::preview_linear(0.0); 3]; pixels.len()]
            } else {
                pixels.to_vec()
            };
        }
        let rows =
            crate::spatial::par_map(height, |y| self.row(pixels[y * width..][..width].to_vec()));
        let reach = self.radius as usize;
        crate::spatial::par_map(height, |y| {
            let first = y.saturating_sub(reach);
            let window: Vec<&NoiseRow> = rows[first..(y + reach + 1).min(height)].iter().collect();
            self.finish_row(&window, y - first)
        })
        .concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noisy(width: usize, height: usize, sigma: f32) -> Vec<[f32; 3]> {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut uniform = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            ((state >> 40) as f32 + 0.5) / (1_u64 << 24) as f32
        };
        (0..width * height)
            .map(|i| {
                let x = i % width;
                let level: f32 = if x < width / 2 { 0.1 } else { 0.4 };
                let mut gauss = || {
                    let (u, v) = (uniform(), uniform());
                    (-2.0 * u.ln()).sqrt() * (std::f32::consts::TAU * v).cos()
                };
                let n = (sigma * gauss()).exp2();
                [level * 1.1 * n, level * n, level * 0.8 * n]
            })
            .collect()
    }

    fn deviation(values: impl Iterator<Item = f32>) -> f32 {
        let values: Vec<f32> = values.collect();
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        (values.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / values.len() as f32).sqrt()
    }

    fn luma(rgb: [f32; 3]) -> f32 {
        signal(rgb).0[0]
    }

    #[test]
    fn defaults_are_off_and_strength_follows_the_controls() {
        let off = LuminanceNoiseReduction::for_controls(&NoiseReductionControls::DEFAULT);
        assert!(!off.is_active());
        assert_eq!(off.kernel(1.0, 0.05), NoiseReductionKernel::OFF);
        let controls = |luminance, luminance_detail| NoiseReductionControls {
            luminance,
            luminance_detail,
            ..NoiseReductionControls::DEFAULT
        };
        assert_eq!(controls(50.0, 50.0).luminance_strength(), 1.0);
        assert_eq!(controls(100.0, 50.0).luminance_strength(), 2.0);
        assert_eq!(controls(50.0, 0.0).luminance_strength(), 2.0);
        assert_eq!(controls(50.0, 100.0).luminance_strength(), 0.5);
        let defaults = NoiseReductionControls::DEFAULT;
        assert_eq!(defaults.colour_scale(), 1.0);
        assert_eq!(defaults.colour_range_scale(), 1.0);
        assert_eq!(defaults.colour_shape(), 0.0);
    }

    #[test]
    fn smooths_flat_noise_and_keeps_the_edge_and_the_chroma() {
        let (width, height) = (48, 40);
        let sigma = 0.08;
        let input = noisy(width, height, sigma);
        let look = LuminanceNoiseReduction::for_controls(&NoiseReductionControls {
            luminance: 50.0,
            ..NoiseReductionControls::DEFAULT
        });
        let kernel = look.kernel(1.0, sigma);
        let output = kernel.apply(width, height, &input);
        let flat = |plane: &[[f32; 3]]| {
            deviation(
                (8..height - 8)
                    .flat_map(|y| (4..width / 2 - 4).map(move |x| (x, y)))
                    .map(|(x, y)| luma(plane[y * width + x])),
            )
        };
        assert!(flat(&output) < 0.6 * flat(&input), "flat noise falls");
        let step = |plane: &[[f32; 3]]| {
            let mean = |x0: usize, x1: usize| {
                (8..height - 8)
                    .flat_map(|y| (x0..x1).map(move |x| (x, y)))
                    .map(|(x, y)| luma(plane[y * width + x]))
                    .sum::<f32>()
                    / ((height - 16) * (x1 - x0)) as f32
            };
            mean(width / 2, width / 2 + 2) - mean(width / 2 - 2, width / 2)
        };
        let kept = step(&output) / step(&input);
        assert!(kept > 0.95, "the two-stop edge keeps its contrast ({kept})");
        for (before, after) in input.iter().zip(&output) {
            let (b, a) = (signal(*before).0, signal(*after).0);
            assert!((b[1] - a[1]).abs() < 1e-4 && (b[2] - a[2]).abs() < 1e-4);
        }
    }

    #[test]
    fn contrast_puts_back_what_stands_out_and_preview_is_grey() {
        let (width, height) = (32, 24);
        let input = noisy(width, height, 0.08);
        let kernel = |contrast| {
            LuminanceNoiseReduction::for_controls(&NoiseReductionControls {
                luminance: 100.0,
                luminance_contrast: contrast,
                ..NoiseReductionControls::DEFAULT
            })
            .kernel(1.0, 0.08)
        };
        let error = |plane: &[[f32; 3]]| {
            plane
                .iter()
                .zip(&input)
                .map(|(a, b)| (luma(*a) - luma(*b)).abs())
                .sum::<f32>()
        };
        let smooth = kernel(0.0).apply(width, height, &input);
        let contrast = kernel(100.0).apply(width, height, &input);
        assert!(error(&contrast) < error(&smooth));
        let mask = kernel(0.0).with_preview(true).apply(width, height, &input);
        assert!(mask.iter().all(|p| p[0] == p[1] && p[1] == p[2]));
        assert!(mask.iter().all(|p| (0.0..=1.0).contains(&p[0])));
        // Flat areas are mostly smoothed; the edge is mostly kept.
        let at = |x: usize| mask[12 * width + x][0];
        assert!(at(6) > at(width / 2));
        let off = NoiseReductionKernel::OFF.with_preview(true);
        assert!(off.apply(4, 4, &input[..16]).iter().all(|p| p[0] == 0.0));
    }

    #[test]
    fn any_crop_matches_the_whole_plane_exactly() {
        let (width, height) = (41, 37);
        let input = noisy(width, height, 0.1);
        let kernel = LuminanceNoiseReduction::for_controls(&NoiseReductionControls {
            luminance: 70.0,
            luminance_contrast: 40.0,
            ..NoiseReductionControls::DEFAULT
        })
        .kernel(1.0, 0.1);
        let whole = kernel.apply(width, height, &input);
        assert_eq!(whole, kernel.apply(width, height, &input), "deterministic");
        let reach = kernel.reach() as usize;
        for (x0, y0, w, h) in [(0, 0, 20, 17), (9, 5, 23, 19), (21, 20, 20, 17)] {
            let crop: Vec<[f32; 3]> = (y0..y0 + h)
                .flat_map(|y| input[y * width + x0..][..w].iter().copied())
                .collect();
            let out = kernel.apply(w, h, &crop);
            // Pixels at least `reach` inside the crop (or on the plane's own
            // edge) see the same neighbours.
            for y in 0..h {
                for x in 0..w {
                    let (gx, gy) = (x0 + x, y0 + y);
                    let inside = |v: usize, lo: usize, n: usize, total: usize| {
                        (v >= reach || lo == 0) && (v + reach < n || lo + n == total)
                    };
                    if inside(x, x0, w, width) && inside(y, y0, h, height) {
                        assert_eq!(out[y * w + x], whole[gy * width + gx], "({gx}, {gy})");
                    }
                }
            }
        }
    }

    #[test]
    fn reach_follows_the_level() {
        let look = LuminanceNoiseReduction::for_controls(&NoiseReductionControls {
            luminance: 50.0,
            ..NoiseReductionControls::DEFAULT
        });
        assert_eq!(look.kernel(1.0, 0.05).reach(), 3);
        assert_eq!(look.kernel(0.5, 0.05).reach(), 3);
        assert_eq!(look.kernel(0.25, 0.05).reach(), 2);
        assert_eq!(look.kernel(0.125, 0.05).reach(), 1);
    }
}
