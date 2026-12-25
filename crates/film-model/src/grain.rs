// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! Film grain (`model/grain.py`, `apply_grain`), with our own random numbers
//! and our own luma coupling.
//!
//! The particle model is spektrafilm's: every dye layer has sub-layers of
//! particles; at each pixel the number of developed particles is drawn from
//! the density, the dye clouds are blurred, a micro-structure clumping
//! multiplies the result, then a blur and a multiplicative unsharp mask.
//!
//! What differs from Python, on purpose:
//!
//! - **Random numbers.** Every draw is a hash of (seed, pixel position in
//!   the full frame, channel, sub-layer), not numpy's sequential generator.
//!   A tile therefore gets exactly the grain of the same pixels in the whole
//!   frame. The grain matches Python in its statistics, not pixel by pixel.
//! - **One draw per sub-layer.** Python draws `seeds ~ Poisson(n / sat)` and
//!   then `Binomial(seeds, p)`. A binomial thinning of a Poisson count is
//!   itself Poisson, so we draw `Poisson(n p / sat)` once: the same
//!   distribution, half the work, and no slow binomial loop near `p = 1`.
//!   Like Python's `fast_poisson`, means of 30 and more use the normal
//!   approximation.
//! - **Luma grain** (our addition, written from a description of the idea
//!   only): `luma` in 0-1 correlates the three dye layers' random numbers
//!   through a shared normal variable (a Gaussian copula), so colour grain
//!   turns towards neutral grain. Each channel's own distribution, and so
//!   its grain strength, is unchanged. 0 (the default) is spektrafilm's
//!   independent layers.
//! - **No whole-image renormalisation** after the unsharp mask (Python
//!   rescales each channel by a frame sum; the factor is 0.9993-0.99999).
//! - A profile with more sub-layers than particle scales repeats the last
//!   scale (Python fails on it).

use crate::curves::norm_cdf;
use crate::data::profile::Matrix;
use crate::error::{Error, Result};
use crate::interp::Curve;
use crate::render::RenderOptions;
use crate::spatial;
use rayon::prelude::*;

const RMS_APERTURE_AREA_UM2: f64 = std::f64::consts::PI * 24.0 * 24.0;
const POISSON_NORMAL_FROM: f64 = 30.0;
/// [`poisson`]'s inversion clamps `z` to ±this: further out, `Phi(z)` is
/// within f32 rounding of 0 or 1 and a GPU cannot find the same count. It
/// moves 6e-5 of the draws a little way in from the far tail.
pub const INVERSE_Z_MAX: f64 = 4.0;
/// The range of means over which [`poisson`] blends its two methods.
pub const POISSON_BLEND: f64 = 4.0;
const USM_EPS: f64 = 1e-6;

/// Grain settings (`GrainParams`), per channel where there are three
/// values. The defaults are spektrafilm's schema defaults; [`crate::Look`]
/// applies `grain.toml` on top.
#[derive(Clone, Debug, PartialEq)]
pub struct GrainParams {
    pub active: bool,
    /// RMS granularity (x1000) at net density 1 through a 48 µm aperture.
    pub rms_granularity: [f64; 3],
    /// Fog density per channel.
    pub density_min: [f64; 3],
    /// How evenly the particles fill a layer, 0-1.
    pub uniformity: [f64; 3],
    /// Relative particle size of each sub-layer, the coarsest first.
    pub particle_scale_sublayers: Vec<f64>,
    /// Final blur, pixels.
    pub blur: f64,
    pub mult_usm_sigma: f64,
    pub mult_usm_amount: f64,
    /// Dye-cloud blur. spektrafilm names it in µm but uses it in pixels
    /// (`blur_dye_clouds_um * sqrt(od_particle)`); we follow Python.
    pub blur_dye_clouds_um: f64,
    /// Micro-structure: (blur µm, size nm).
    pub micro_structure: (f64, f64),
    /// Our luma coupling, 0-1 (see the module notes).
    pub luma: f64,
}

impl Default for GrainParams {
    fn default() -> Self {
        GrainParams {
            active: true,
            rms_granularity: [6.0, 8.0, 10.0],
            density_min: [0.03, 0.03, 0.03],
            uniformity: [0.97, 0.97, 0.97],
            particle_scale_sublayers: vec![1.0, 0.5, 0.25],
            blur: 0.89,
            mult_usm_sigma: 0.7,
            mult_usm_amount: 1.5,
            blur_dye_clouds_um: 2.0,
            micro_structure: (0.2, 30.0),
            luma: 0.0,
        }
    }
}

/// The per-look grain data. Flat arrays: `[channel][sub-layer]`.
#[derive(Clone, Debug)]
pub struct GrainPlan {
    pub channels: usize,
    pub sublayers: usize,
    pub positive: bool,
    /// Per (channel, sub-layer): total normalised density (negated for a
    /// positive) to the sub-layer's density.
    pub layer_curves: Vec<Curve>,
    pub density_min: Vec<f64>,
    pub density_min_layers: Vec<f64>,
    pub density_max_layers: Vec<f64>,
    /// Particle area of each sub-layer, µm² (`a_coarsest * scale`).
    pub particle_area_um2: Vec<f64>,
    /// `density_max_fractions`.
    pub fractions: Vec<f64>,
    pub uniformity: Vec<f64>,
    pub blur_dye_clouds: f64,
    pub micro_structure: (f64, f64),
    pub blur: f64,
    pub usm: (f64, f64),
    pub luma: f64,
    /// For previews: the export's pixel pitch, µm. A render at a coarser
    /// pitch then scales its grain so it looks like the export shrunk to
    /// the preview's size ([`crate::Plan::preview_grain_gain`]). `None`
    /// (the default) renders grain as it comes at every pitch.
    pub export_pitch_um: Option<f64>,
}

fn finite_channels(v: &[f64; 3], n: usize, what: &str) -> Result<Vec<f64>> {
    let out = v[..n].to_vec();
    if out.iter().all(|x| x.is_finite()) {
        Ok(out)
    } else {
        Err(Error::parameter(format!(
            "grain {what} needs {n} finite values"
        )))
    }
}

impl GrainPlan {
    /// `curves`: the film's normalised total curves (n_le, channels);
    /// `layers`: its sub-layer curves (empty for a single-layer model).
    pub fn new(
        g: &GrainParams,
        curves: &Matrix,
        layers: &[Matrix],
        positive: bool,
    ) -> Result<GrainPlan> {
        let channels = curves.cols;
        if !(1..=3).contains(&channels) || layers.iter().any(|l| l.cols != channels) {
            return Err(Error::parameter("grain needs 1 to 3 channels of curves"));
        }
        let single = [curves.clone()];
        let layers = if layers.is_empty() {
            &single[..]
        } else {
            layers
        };
        let sublayers = layers.len();
        let rms = finite_channels(&g.rms_granularity, channels, "rms_granularity")?;
        let dmin = finite_channels(&g.density_min, channels, "density_min")?;
        let uniformity = finite_channels(&g.uniformity, channels, "uniformity")?;
        let ps = &g.particle_scale_sublayers;
        if ps.is_empty() || ps.iter().any(|s| !(s.is_finite() && *s > 0.0)) {
            return Err(Error::parameter(
                "grain particle_scale_sublayers must be positive",
            ));
        }
        let scale: Vec<f64> = (0..sublayers).map(|s| ps[s.min(ps.len() - 1)]).collect();
        for (name, v) in [
            ("blur", g.blur),
            ("mult_usm_sigma", g.mult_usm_sigma),
            ("mult_usm_amount", g.mult_usm_amount),
            ("blur_dye_clouds_um", g.blur_dye_clouds_um),
            ("micro_structure", g.micro_structure.0),
            ("micro_structure", g.micro_structure.1),
        ] {
            if !(v.is_finite() && v >= 0.0) {
                return Err(Error::parameter(format!(
                    "grain {name} must be zero or more"
                )));
            }
        }
        if !(0.0..=1.0).contains(&g.luma) {
            return Err(Error::parameter("grain luma must be in [0, 1]"));
        }
        let idx = |c: usize, s: usize| c * sublayers + s;
        let nanmax = |m: &Matrix, c: usize| {
            m.col(c)
                .into_iter()
                .filter(|v| !v.is_nan())
                .fold(f64::NEG_INFINITY, f64::max)
        };
        let mut dmax_layers = vec![0.0; channels * sublayers];
        for c in 0..channels {
            for s in 0..sublayers {
                dmax_layers[idx(c, s)] = nanmax(&layers[s], c);
            }
        }
        let mut fractions = vec![0.0; channels * sublayers];
        let mut dmin_layers = vec![0.0; channels * sublayers];
        for c in 0..channels {
            let total: f64 = (0..sublayers).map(|s| dmax_layers[idx(c, s)]).sum();
            for s in 0..sublayers {
                fractions[idx(c, s)] = dmax_layers[idx(c, s)] / total;
                dmin_layers[idx(c, s)] = fractions[idx(c, s)] * dmin[c];
                dmax_layers[idx(c, s)] += dmin_layers[idx(c, s)];
            }
        }
        if dmax_layers
            .iter()
            .chain(&fractions)
            .any(|v| !(v.is_finite() && *v > 0.0))
        {
            return Err(Error::unsupported(
                "grain needs every sub-layer to reach a positive density",
            ));
        }
        // _coarsest_area_from_curves
        let mut particle_area_um2 = vec![0.0; channels * sublayers];
        for c in 0..channels {
            let mut peak = f64::NEG_INFINITY;
            for k in 0..curves.rows {
                let mut sum = 0.0;
                for (s, layer) in layers.iter().enumerate() {
                    let d = layer.at(k, c);
                    let d_abs = if d.is_nan() { 0.0 } else { d } + dmin_layers[idx(c, s)];
                    sum += scale[s] / fractions[idx(c, s)]
                        * d_abs
                        * (dmax_layers[idx(c, s)] - uniformity[c] * d_abs);
                }
                if !sum.is_nan() {
                    peak = peak.max(sum);
                }
            }
            let sigma48 = rms[c] / 1000.0;
            let a_coarsest = sigma48 * sigma48 * RMS_APERTURE_AREA_UM2 / peak.max(1e-9);
            for s in 0..sublayers {
                particle_area_um2[idx(c, s)] = a_coarsest * scale[s];
            }
        }
        let mut layer_curves = Vec::with_capacity(channels * sublayers);
        for c in 0..channels {
            let x: Vec<f64> = curves
                .col(c)
                .into_iter()
                .map(|v| if positive { -v } else { v })
                .collect();
            for layer in layers {
                layer_curves.push(Curve::new(x.clone(), layer.col(c)));
            }
        }
        Ok(GrainPlan {
            channels,
            sublayers,
            positive,
            layer_curves,
            density_min: dmin,
            density_min_layers: dmin_layers,
            density_max_layers: dmax_layers,
            particle_area_um2,
            fractions,
            uniformity,
            blur_dye_clouds: g.blur_dye_clouds_um,
            micro_structure: g.micro_structure,
            blur: g.blur,
            usm: (g.mult_usm_sigma, g.mult_usm_amount),
            luma: g.luma,
            export_pitch_um: None,
        })
    }

    /// How far the grain's blurs read, in pixels.
    pub fn reach(&self, pixel_pitch_um: f64) -> usize {
        let mut dye = 0;
        for c in 0..self.channels {
            for s in 0..self.sublayers {
                let i = c * self.sublayers + s;
                let n = self.particles_per_pixel(i, pixel_pitch_um);
                dye = dye.max(spatial::reach(
                    self.blur_dye_clouds * (self.density_max_layers[i] / n).sqrt(),
                ));
            }
        }
        let micro = self.micro_blur_px(pixel_pitch_um).map_or(0, spatial::reach);
        dye + micro + spatial::reach(self.blur) + spatial::reach(self.usm.0)
    }

    /// The variance of channel `c`'s grain noise at this pitch, on a
    /// mid-density layer, after the grain's blurs and sharpening, then
    /// `sharpen` (more `(sigma px, amount)` unsharp masks, the scanner's),
    /// then averaged over squares `boxed` pixels a side (1: not averaged).
    ///
    /// Each sub-layer's draws are white noise of variance `od² λ sat`
    /// (`poisson`'s), blurred by its dye clouds and the grain blur. An
    /// unsharp mask is linear about the mean, `(1 + a) x - a blur(x)`
    /// (the multiplicative one in relative terms), so the whole is a sum
    /// of separable Gaussians and needs only 1-D sums. Micro-structure
    /// clumps are left out.
    pub(crate) fn noise_variance(
        &self,
        c: usize,
        pitch: f64,
        sharpen: &[(f64, f64)],
        boxed: f64,
    ) -> f64 {
        let (us, ua) = self.usm;
        let mut masks: Vec<(f64, f64)> = Vec::new();
        if us > 0.0 && ua > 0.0 {
            masks.push((us, ua));
        }
        masks.extend(sharpen.iter().filter(|(s, a)| *s > 0.0 && *a > 0.0));
        let p = 0.5;
        let sat = 1.0 - p * self.uniformity[c];
        let mut total = 0.0;
        for s in 0..self.sublayers {
            let i = c * self.sublayers + s;
            let n = self.particles_per_pixel(i, pitch);
            if n.is_nan() || n <= 0.0 {
                continue;
            }
            let od = self.density_max_layers[i] / n;
            let white = od * od * n * p * sat;
            let dye = self.blur_dye_clouds * od.sqrt();
            // (weight, Gaussian variance) terms.
            let mut terms = vec![(1.0, dye * dye + self.blur * self.blur)];
            for &(sigma, a) in &masks {
                terms = terms
                    .iter()
                    .flat_map(|&(w, v)| [(w * (1.0 + a), v), (-w * a, v + sigma * sigma)])
                    .collect();
            }
            let reach = terms.iter().map(|t| t.1.sqrt()).fold(0.0, f64::max);
            let r = (5.0 * reach + boxed) as isize + 2;
            let kernels: Vec<Vec<f64>> = terms.iter().map(|t| line_kernel(t.1, boxed, r)).collect();
            let mut sum = 0.0;
            for (a, ka) in terms.iter().zip(&kernels) {
                for (b, kb) in terms.iter().zip(&kernels) {
                    let dot: f64 = ka.iter().zip(kb).map(|(x, y)| x * y).sum();
                    sum += a.0 * b.0 * dot * dot;
                }
            }
            total += white * sum;
        }
        total
    }

    pub(crate) fn particles_per_pixel(&self, i: usize, pixel_pitch_um: f64) -> f64 {
        pixel_pitch_um * pixel_pitch_um * self.fractions[i] / self.particle_area_um2[i]
    }

    pub(crate) fn micro_sigma(&self, pixel_pitch_um: f64) -> f64 {
        self.micro_structure.1 * 0.001 / pixel_pitch_um
    }

    pub(crate) fn micro_blur_px(&self, pixel_pitch_um: f64) -> Option<f64> {
        let b = self.micro_structure.0 / pixel_pitch_um;
        (self.micro_sigma(pixel_pitch_um) > 0.05 && b > 0.4).then_some(b)
    }

    /// Adds grain to the film's density planes in place. `origin` is the
    /// planes' top-left pixel in the full frame; `gain` scales each
    /// channel's grain (missing channels: 1; see
    /// [`crate::Plan::preview_grain_gain`]).
    pub fn apply(
        &self,
        planes: &mut [Vec<f32>],
        (w, h): (usize, usize),
        origin: (usize, usize),
        opts: &RenderOptions,
        gain: &[f64],
    ) {
        let (pixel_pitch_um, seed) = (opts.pixel_pitch_um, opts.seed);
        let n_px = w * h;
        let independent = (1.0 - self.luma).sqrt();
        let shared = self.luma.sqrt();
        let mut layer = vec![0.0f32; n_px];
        let mut blurred = vec![0.0f32; n_px];
        for (c, plane) in planes.iter_mut().enumerate().take(self.channels) {
            let mut acc = vec![0.0f32; n_px];
            for s in 0..self.sublayers {
                let i = c * self.sublayers + s;
                let dmax = self.density_max_layers[i];
                let n = self.particles_per_pixel(i, pixel_pitch_um);
                let od = dmax / n;
                let u = self.uniformity[c];
                let off = self.density_min_layers[i];
                let curve = &self.layer_curves[i];
                let positive = self.positive;
                let own = Stream::Particles {
                    channel: c,
                    sublayer: s,
                };
                let common = Stream::SharedParticles { sublayer: s };
                layer
                    .par_chunks_mut(w)
                    .zip(plane.par_chunks(w))
                    .enumerate()
                    .for_each(|(y, (out, src))| {
                        let gy = (origin.1 + y) as u32;
                        for (x, (o, &d)) in out.iter_mut().zip(src).enumerate() {
                            let key = pixel_key(seed, (origin.0 + x) as u32, gy);
                            let d = d as f64;
                            let dl = curve.eval(if positive { -d } else { d }) + off;
                            let p = (dl / dmax).clamp(1e-6, 1.0 - 1e-6);
                            let sat = 1.0 - p * u * (1.0 - 1e-6);
                            let z = coupled_normal(key, own, common, independent, shared);
                            *o = (poisson(n * p / sat, z) * od * sat) as f32;
                        }
                    });
                let sigma = self.blur_dye_clouds * od.sqrt();
                let src = if sigma > 0.0 {
                    spatial::gaussian_into(&layer, &mut blurred, w, h, sigma);
                    &blurred
                } else {
                    &layer
                };
                acc.par_iter_mut()
                    .zip(src.par_iter())
                    .for_each(|(a, &v)| *a += v);
            }
            // add_micro_structure
            let micro_sigma = self.micro_sigma(pixel_pitch_um);
            if micro_sigma > 0.05 {
                let s2 = micro_sigma.powi(2).ln_1p();
                let own = Stream::Clumps { channel: c };
                layer.par_chunks_mut(w).enumerate().for_each(|(y, out)| {
                    let gy = (origin.1 + y) as u32;
                    for (x, o) in out.iter_mut().enumerate() {
                        let key = pixel_key(seed, (origin.0 + x) as u32, gy);
                        let z = coupled_normal(key, own, Stream::SharedClumps, independent, shared);
                        *o = (z * s2.sqrt() - 0.5 * s2).exp() as f32;
                    }
                });
                let clumps = match self.micro_blur_px(pixel_pitch_um) {
                    Some(b) => {
                        spatial::gaussian_into(&layer, &mut blurred, w, h, b);
                        &blurred
                    }
                    None => &layer,
                };
                acc.par_iter_mut()
                    .zip(clumps.par_iter())
                    .for_each(|(a, &k)| *a *= k);
            }
            if self.blur > 0.0 {
                spatial::gaussian_into(&acc, &mut blurred, w, h, self.blur);
                std::mem::swap(&mut acc, &mut blurred);
            }
            let (us, ua) = self.usm;
            if us > 0.0 && ua > 0.0 {
                multiplicative_unsharp(&mut acc, &mut blurred, w, h, us, ua);
            }
            let dmin = self.density_min[c] as f32;
            let g = gain.get(c).copied().unwrap_or(1.0);
            plane
                .par_iter_mut()
                .zip(acc.par_iter())
                .for_each(|(p, &a)| {
                    *p = if g == 1.0 {
                        a - dmin
                    } else {
                        // The grain's departure from the density, scaled.
                        (g * (a - dmin) as f64 + (1.0 - g) * *p as f64) as f32
                    }
                });
        }
    }
}

/// `apply_multiplicative_unsharp_mask` without the whole-image
/// renormalisation. `scratch` is a plane-sized buffer.
fn multiplicative_unsharp(
    img: &mut [f32],
    scratch: &mut [f32],
    w: usize,
    h: usize,
    sigma: f64,
    amount: f64,
) {
    img.par_iter_mut().for_each(|v| *v = v.max(0.0));
    spatial::gaussian_into(img, scratch, w, h, sigma);
    img.par_iter_mut()
        .zip(scratch.par_iter())
        .for_each(|(d, &b)| {
            let dv = *d as f64;
            *d = if dv <= 0.0 {
                0.0
            } else {
                (dv.max(USM_EPS).powf(1.0 + amount) / (b as f64).max(USM_EPS).powf(amount)) as f32
            };
        });
}

/// A sampled Gaussian of this variance (a unit impulse for none), averaged
/// over a box `boxed` pixels wide, on pixels `-r..=r`; sums to 1 (`r`
/// must cover the Gaussian and the box).
fn line_kernel(variance: f64, boxed: f64, r: isize) -> Vec<f64> {
    let mut g: Vec<f64> = (-r..=r)
        .map(|x| {
            if variance < 1e-9 {
                (x == 0) as u8 as f64
            } else {
                (-0.5 * (x * x) as f64 / variance).exp()
            }
        })
        .collect();
    let total: f64 = g.iter().sum();
    g.iter_mut().for_each(|v| *v /= total);
    if boxed <= 1.0 {
        return g;
    }
    // Pixel x covers [x - 0.5, x + 0.5]; the box starts at a pixel's
    // edge, as when shrinking by a whole factor, [-0.5, boxed - 0.5].
    let weight = |x: isize| {
        let (lo, hi) = (x as f64 - 0.5, x as f64 + 0.5);
        (hi.min(boxed - 0.5) - lo.max(-0.5)).max(0.0) / boxed
    };
    (-r..=r)
        .map(|x| (-r..=r).map(|k| g[(k + r) as usize] * weight(x - k)).sum())
        .collect()
}

/// Which random variable a draw is for.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Stream {
    Particles { channel: usize, sublayer: usize },
    SharedParticles { sublayer: usize },
    Clumps { channel: usize },
    SharedClumps,
}

impl Stream {
    pub(crate) fn id(self) -> u32 {
        match self {
            Stream::Particles { channel, sublayer } => 1 + (channel as u32) * 16 + sublayer as u32,
            Stream::SharedParticles { sublayer } => 0x100 + sublayer as u32,
            Stream::Clumps { channel } => 0x200 + channel as u32,
            Stream::SharedClumps => 0x300,
        }
    }
}

/// `lowbias32` (Chris Wellons), a 32-bit integer hash: all 32-bit
/// arithmetic, so a GPU can reproduce it.
#[inline]
pub fn hash32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

/// The key of one pixel of the full frame for one seed.
#[inline]
pub fn pixel_key(seed: u64, x: u32, y: u32) -> u32 {
    let s = hash32(seed as u32 ^ hash32((seed >> 32) as u32 ^ 0x9e37_79b9));
    hash32(hash32(s ^ x) ^ y.wrapping_mul(0x85eb_ca6b))
}

/// A standard normal for one pixel key and stream (Box-Muller on two
/// hashed uniforms in (0, 1)).
#[inline]
fn normal(key: u32, stream: Stream) -> f64 {
    let a = hash32(key ^ stream.id().wrapping_mul(0xc2b2_ae35));
    let b = hash32(a.wrapping_add(0x27d4_eb2f));
    let u1 = (a as f64 + 0.5) / 4_294_967_296.0;
    let u2 = (b as f64 + 0.5) / 4_294_967_296.0;
    (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
}

#[inline]
fn coupled_normal(key: u32, own: Stream, common: Stream, independent: f64, shared: f64) -> f64 {
    if shared == 0.0 {
        normal(key, own)
    } else if independent == 0.0 {
        normal(key, common)
    } else {
        independent * normal(key, own) + shared * normal(key, common)
    }
}

/// A Poisson draw of mean `lambda` from a standard normal `z`: inversion of
/// the CDF at `Phi(z)` below 30, `round(lambda + sqrt(lambda) z)` above
/// (as `fast_poisson`), with soft steps and a blend from one to the other
/// over [`POISSON_BLEND`].
///
/// A hard draw jumps a whole particle when `lambda` or `z` moves across a
/// step, so a difference of 1e-6 (f32 against f64, the GPU against the CPU,
/// one band against the whole frame) could change a pixel by a visible
/// amount. Near each step the draw instead ramps linearly between the two
/// counts over a window symmetric about the step ([`SOFT_STEP`] of the
/// smaller neighbouring probability, or of one unit above 30), so a tiny
/// difference in gives a tiny difference out. The mean is unchanged and the
/// variance drops by at most `SOFT_STEP / 12` of a particle squared. The
/// two methods give different counts for one `z`, so switching between them
/// would jump too; they blend linearly over the means 30 to 34 instead.
#[inline]
pub fn poisson(lambda: f64, z: f64) -> f64 {
    if lambda.is_nan() || lambda <= 0.0 {
        return 0.0;
    }
    let normal = || soft_round(lambda + lambda.sqrt() * z).max(0.0);
    let t = (lambda - POISSON_NORMAL_FROM) / POISSON_BLEND;
    if t >= 1.0 {
        return normal();
    }
    let k = poisson_inverse(lambda, z);
    if t > 0.0 { k + t * (normal() - k) } else { k }
}

/// [`poisson`] by inversion of the CDF at `Phi(z)`, with soft steps.
#[inline]
fn poisson_inverse(lambda: f64, z: f64) -> f64 {
    let u = norm_cdf(z.clamp(-INVERSE_Z_MAX, INVERSE_Z_MAX));
    let mut p = (-lambda).exp();
    let mut below = 0.0;
    let mut p_below = 0.0;
    let mut cdf = p;
    let mut k = 0.0;
    let cap = lambda + 12.0 * lambda.sqrt() + 30.0;
    while u > cdf && k < cap {
        k += 1.0;
        p_below = p;
        below = cdf;
        p *= lambda / k;
        cdf += p;
    }
    if u > cdf {
        return k;
    }
    let p_above = p * lambda / (k + 1.0);
    let up = 0.5 * SOFT_STEP * p.min(p_above);
    if u > cdf - up {
        return k + 0.5 + (u - cdf) / (2.0 * up);
    }
    let down = 0.5 * SOFT_STEP * p.min(p_below);
    if k > 0.0 && u < below + down {
        return k - 0.5 + (u - below) / (2.0 * down);
    }
    k
}

/// The width of [`poisson`]'s soft steps, as a fraction.
pub const SOFT_STEP: f64 = 0.5;

/// `round`, but ramping linearly over [`SOFT_STEP`] around each half.
#[inline]
pub fn soft_round(x: f64) -> f64 {
    let n = x.floor();
    n + ((x - n - 0.5) / SOFT_STEP + 0.5).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poisson_draws_have_the_right_moments() {
        for lambda in [0.3, 4.0, 22.0, 31.0, 80.0] {
            let n = 200_000u32;
            let (mut m, mut v) = (0.0, 0.0);
            for i in 0..n {
                let x = poisson(lambda, normal(pixel_key(7, i, 3), Stream::SharedClumps));
                m += x;
                v += x * x;
            }
            m /= n as f64;
            v = v / n as f64 - m * m;
            assert!((m / lambda - 1.0).abs() < 0.01, "lambda {lambda}: mean {m}");
            // The soft steps take at most SOFT_STEP / 12 off.
            assert!(
                ((v + SOFT_STEP / 24.0) / lambda - 1.0).abs() < 0.03,
                "lambda {lambda}: variance {v}"
            );
        }
    }

    /// A tiny change in lambda or z gives a tiny change in the draw.
    #[test]
    fn poisson_draws_are_continuous() {
        let mut worst = 0.0f64;
        for i in 0..200_000u32 {
            let z = normal(pixel_key(3, i, 1), Stream::SharedClumps);
            let lambda = 0.05 + 60.0 * (i as f64 / 200_000.0);
            for (dl, dz) in [(1e-7 * lambda, 0.0), (0.0, 1e-7)] {
                let a = poisson(lambda, z);
                let b = poisson(lambda + dl, z + dz);
                worst = worst.max((a - b).abs());
            }
        }
        for i in 0..20_000u32 {
            let z = normal(pixel_key(5, i, 2), Stream::SharedClumps);
            for edge in [POISSON_NORMAL_FROM, POISSON_NORMAL_FROM + POISSON_BLEND] {
                worst = worst.max((poisson(edge - 1e-9, z) - poisson(edge + 1e-9, z)).abs());
            }
        }
        assert!(worst < 1e-4, "a tiny step moved a draw by {worst}");
    }

    #[test]
    fn normals_are_standard_and_streams_independent() {
        let n = 200_000u32;
        let (mut m, mut v, mut cov) = (0.0, 0.0, 0.0);
        for i in 0..n {
            let key = pixel_key(1, i % 1000, i / 1000);
            let a = normal(
                key,
                Stream::Particles {
                    channel: 0,
                    sublayer: 0,
                },
            );
            let b = normal(
                key,
                Stream::Particles {
                    channel: 1,
                    sublayer: 0,
                },
            );
            m += a;
            v += a * a;
            cov += a * b;
        }
        let n = n as f64;
        assert!((m / n).abs() < 0.01 && (v / n - 1.0).abs() < 0.01 && (cov / n).abs() < 0.01);
    }
}
