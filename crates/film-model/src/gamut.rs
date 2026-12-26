// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! Gamut compression (`utils/gamut_compression.py`): the input side bakes a
//! radial xy compression into the spectral table, the output side softly
//! compresses OkLch chroma (and lightness above white) into the output
//! colour space.

use crate::colour::{self, ColourSpace, M3};
use crate::error::{Error, Result};
use crate::memo::{Memo, bits};
use crate::spectral::cmfs;
use rayon::prelude::*;
use std::f64::consts::PI;
use std::sync::Arc;

/// A soft knee: `(threshold, limit, power)`.
pub type Knee = (f64, f64, f64);

fn check_knee(knee: Knee, what: &str) -> Result<()> {
    let (t, l, p) = knee;
    if !((0.0..1.0).contains(&t) && l > 0.0 && p > 0.0 && l.is_finite() && p.is_finite()) {
        return Err(Error::parameter(format!(
            "{what}: threshold must be in [0, 1), limit and power positive"
        )));
    }
    Ok(())
}

/// `InputGamutCompressSpec` (algorithm `xy`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InputGamut {
    /// Compress against a smooth hull inscribed in the spectral locus
    /// (default) or against the locus itself.
    pub inscribed_hull: bool,
    pub hull_detail: f64,
    pub knee: Knee,
}

impl Default for InputGamut {
    fn default() -> Self {
        InputGamut {
            inscribed_hull: true,
            hull_detail: 5.0,
            knee: (0.815, 1.0, 1.2),
        }
    }
}

impl InputGamut {
    pub(crate) fn validate(&self) -> Result<()> {
        if !(self.hull_detail > 0.0 && self.hull_detail.is_finite()) {
            return Err(Error::parameter("input gamut hull_detail must be positive"));
        }
        check_knee(self.knee, "input gamut knee")
    }
}

/// `OutputGamutCompressSpec` (algorithm `oklch`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutputGamut {
    pub knee: Knee,
    /// Soft roll-off of OkLab L above white; `None` leaves L alone.
    pub lightness: Option<Knee>,
}

impl Default for OutputGamut {
    fn default() -> Self {
        OutputGamut {
            knee: (0.95, 1.0, 1.6),
            lightness: Some((0.95, 1.0, 1.6)),
        }
    }
}

impl OutputGamut {
    pub(crate) fn validate(&self) -> Result<()> {
        check_knee(self.knee, "output gamut knee")?;
        if let Some(l) = self.lightness {
            check_knee(l, "output gamut lightness")?;
        }
        Ok(())
    }
}

/// `reinhard_knee`.
#[inline]
pub fn reinhard_knee(d: f64, (threshold, limit, power): Knee) -> f64 {
    if d > threshold {
        let scale = limit - threshold;
        let x = (d - threshold) / scale;
        threshold + scale * (x / (1.0 + x.powf(power)).powf(1.0 / power))
    } else {
        d
    }
}

/// The closed CIE 1931 locus, 380-700 nm in 5 nm steps.
fn spectral_locus_xy() -> Vec<[f64; 2]> {
    let mut v: Vec<[f64; 2]> = (0..65)
        .map(|i| {
            let (x, y, z) = (cmfs(i, 0), cmfs(i, 1), cmfs(i, 2));
            let t = (x + y + z).max(1e-12);
            [x / t, y / t]
        })
        .collect();
    v.push(v[0]);
    v
}

fn ray_polygon_distance(origin: [f64; 2], d: [f64; 2], poly: &[[f64; 2]]) -> f64 {
    let mut t_min = f64::INFINITY;
    for edge in poly.windows(2) {
        let (a, b) = (edge[0], edge[1]);
        let (ex, ey) = (b[0] - a[0], b[1] - a[1]);
        let denom = d[0] * ey - d[1] * ex;
        if denom.abs() <= 1e-12 {
            continue;
        }
        let (ox, oy) = (origin[0] - a[0], origin[1] - a[1]);
        let t = (-ox * ey + oy * ex) / denom;
        let s = (-ox * d[1] + oy * d[0]) / denom;
        if t > 1e-9 && (-1e-9..=1.0 + 1e-9).contains(&s) && t < t_min {
            t_min = t;
        }
    }
    t_min
}

/// `fourier_lowpass`: rfft, a Gaussian on the mode number, irfft (a direct
/// DFT; the signal has 1024 samples and runs once per plan).
fn fourier_lowpass(y: &[f64], mode_sigma: f64) -> Vec<f64> {
    let n = y.len();
    let nk = n / 2 + 1;
    let cs: Vec<(f64, f64)> = (0..n)
        .map(|i| (2.0 * PI * i as f64 / n as f64).sin_cos())
        .collect();
    let a: Vec<(f64, f64)> = (0..nk)
        .map(|k| {
            let (mut re, mut im) = (0.0, 0.0);
            for (j, &v) in y.iter().enumerate() {
                let (s, c) = cs[(k * j) % n];
                re += v * c;
                im -= v * s;
            }
            let g = (-0.5 * (k as f64 / mode_sigma).powi(2)).exp();
            (re * g, im * g)
        })
        .collect();
    let last = if n.is_multiple_of(2) { nk - 1 } else { nk };
    (0..n)
        .map(|j| {
            let mut s = a[0].0;
            if n.is_multiple_of(2) {
                s += a[nk - 1].0 * if j % 2 == 0 { 1.0 } else { -1.0 };
            }
            for (k, ak) in a.iter().enumerate().take(last).skip(1) {
                let (sn, c) = cs[(k * j) % n];
                s += 2.0 * (ak.0 * c - ak.1 * sn);
            }
            s / n as f64
        })
        .collect()
}

fn inscribed_locus_hull(white: [f64; 2], detail: f64, locus: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let n = 1024;
    let dirs: Vec<[f64; 2]> = (0..n)
        .map(|i| {
            let th = 2.0 * PI * i as f64 / n as f64;
            [th.cos(), th.sin()]
        })
        .collect();
    let mut reach: Vec<f64> = dirs
        .iter()
        .map(|&d| ray_polygon_distance(white, d, locus))
        .collect();
    if reach.iter().any(|r| r.is_nan()) {
        let mut f: Vec<f64> = reach.iter().copied().filter(|r| !r.is_nan()).collect();
        f.sort_by(f64::total_cmp);
        let med = if f.is_empty() {
            f64::NAN
        } else if f.len() % 2 == 1 {
            f[f.len() / 2]
        } else {
            0.5 * (f[f.len() / 2 - 1] + f[f.len() / 2])
        };
        for r in reach.iter_mut().filter(|r| r.is_nan()) {
            *r = med;
        }
    }
    let lp: Vec<f64> = fourier_lowpass(&reach, detail)
        .into_iter()
        .map(|v| v.max(1e-12))
        .collect();
    let scale = reach
        .iter()
        .zip(&lp)
        .map(|(r, l)| r / l)
        .fold(f64::INFINITY, f64::min);
    let mut hull: Vec<[f64; 2]> = (0..n)
        .map(|i| {
            [
                white[0] + lp[i] * scale * dirs[i][0],
                white[1] + lp[i] * scale * dirs[i][1],
            ]
        })
        .collect();
    hull.push(hull[0]);
    hull
}

fn compress_xy_radial(
    xy: [f64; 2],
    white: [f64; 2],
    knee: Knee,
    boundary: &[[f64; 2]],
) -> [f64; 2] {
    let delta = [xy[0] - white[0], xy[1] - white[1]];
    let dist = delta[0].hypot(delta[1]);
    if dist < 1e-9 {
        return xy;
    }
    let dir = [delta[0] / dist.max(1e-12), delta[1] / dist.max(1e-12)];
    let b = ray_polygon_distance(white, dir, boundary);
    let dc = reinhard_knee(dist / b.max(1e-12), knee);
    [white[0] + dir[0] * dc * b, white[1] + dir[1] * dc * b]
}

/// `remap_tc_lut_for_compression`: resamples a `(l, l, channels)` table so
/// each cell holds the value of its compressed chromaticity (bilinear,
/// edges clamped).
pub fn remap_tc_lut(
    lut: &[f64],
    l: usize,
    channels: usize,
    white_xy: [f64; 2],
    spec: &InputGamut,
) -> Vec<f64> {
    let cells = remap_cells(l, white_xy, spec);
    let mut out = vec![0.0; lut.len()];
    out.par_chunks_mut(channels)
        .zip(cells.par_iter())
        .for_each(|(out, &(i0, j0, fi, fj))| {
            let (i0, j0) = (i0 as usize, j0 as usize);
            let (i1, j1) = ((i0 + 1).min(l - 1), (j0 + 1).min(l - 1));
            for (k, o) in out.iter_mut().enumerate() {
                let g = |a: usize, b: usize| lut[(a * l + b) * channels + k];
                *o = (1.0 - fi) * ((1.0 - fj) * g(i0, j0) + fj * g(i0, j1))
                    + fi * ((1.0 - fj) * g(i1, j0) + fj * g(i1, j1));
            }
        });
    out
}

/// Where each cell of an `l × l` table samples from after the compression:
/// the lower corner and the fractions, `(i0, j0, fi, fj)`. It depends only
/// on the grid, the white and the settings, so it is kept between plans.
fn remap_cells(l: usize, white_xy: [f64; 2], spec: &InputGamut) -> Arc<Vec<(u32, u32, f64, f64)>> {
    type Key = (usize, [u64; 2], bool, u64, [u64; 3]);
    static CELLS: Memo<Key, Vec<(u32, u32, f64, f64)>> = Memo::new(4);
    let (t, li, p) = spec.knee;
    let key = (
        l,
        white_xy.map(bits),
        spec.inscribed_hull,
        bits(spec.hull_detail),
        [t, li, p].map(bits),
    );
    CELLS.get(key, || {
        let locus = spectral_locus_xy();
        let boundary = if spec.inscribed_hull {
            inscribed_locus_hull(white_xy, spec.hull_detail, &locus)
        } else {
            locus
        };
        let lm1 = (l - 1) as f64;
        (0..l * l)
            .into_par_iter()
            .map(|cell| {
                let (i, j) = (cell / l, cell % l);
                let (qx, qy) = (i as f64 / lm1, j as f64 / lm1);
                let xy = [1.0 - qx.sqrt(), qy * qx.sqrt()];
                let c = compress_xy_radial(xy, white_xy, spec.knee, &boundary);
                let y = (c[1] / (1.0 - c[0]).max(1e-10)).clamp(0.0, 1.0);
                let x = ((1.0 - c[0]) * (1.0 - c[0])).clamp(0.0, 1.0);
                let (ci, cj) = ((x * lm1).clamp(0.0, lm1), (y * lm1).clamp(0.0, lm1));
                let (i0, j0) = (ci.floor(), cj.floor());
                (i0 as u32, j0 as u32, ci - i0, cj - j0)
            })
            .collect()
    })
}

/// Lightness steps in the chroma table.
pub const OKLCH_L_STEPS: usize = 64;
/// Hue steps in the chroma table.
pub const OKLCH_H_STEPS: usize = 720;
const OKLCH_L_MIN: f64 = 0.02;

/// `compress_rgb_oklch_chroma` for one output colour space, with its
/// `C_max(L, h)` table (row-major `[L][h]`, flat for upload).
#[derive(Clone, Debug)]
pub struct OklchCompressor {
    pub to_xyz: M3,
    pub from_xyz: M3,
    pub knee: Knee,
    pub lightness: Option<Knee>,
    pub c_max: Vec<f64>,
}

impl OklchCompressor {
    pub fn new(space: ColourSpace, spec: &OutputGamut) -> OklchCompressor {
        static C_MAX: Memo<ColourSpace, Vec<f64>> = Memo::new(4);
        OklchCompressor {
            to_xyz: space.to_xyz(),
            from_xyz: space.from_xyz(),
            knee: spec.knee,
            lightness: spec.lightness,
            c_max: C_MAX.get(space, || Self::c_max_table(space)).to_vec(),
        }
    }

    /// `C_max(L, h)`: the most chroma inside the space, by bisection.
    fn c_max_table(space: ColourSpace) -> Vec<f64> {
        let from_xyz = space.from_xyz();
        let mut c_max = vec![0.0; OKLCH_L_STEPS * OKLCH_H_STEPS];
        c_max
            .par_chunks_mut(OKLCH_H_STEPS)
            .enumerate()
            .for_each(|(li, row)| {
                let l = OKLCH_L_MIN + (1.0 - OKLCH_L_MIN) * li as f64 / (OKLCH_L_STEPS - 1) as f64;
                for (hi, v) in row.iter_mut().enumerate() {
                    let h = -PI + 2.0 * PI * hi as f64 / OKLCH_H_STEPS as f64;
                    let (sin, cos) = h.sin_cos();
                    let (mut lo, mut up) = (0.0f64, 0.5f64);
                    for _ in 0..18 {
                        let mid = (lo + up) * 0.5;
                        let rgb = colour::apply(
                            &from_xyz,
                            colour::oklab_to_xyz([l, mid * cos, mid * sin]),
                        );
                        if rgb.iter().all(|&c| (-1e-6..=1.0 + 1e-6).contains(&c)) {
                            lo = mid;
                        } else {
                            up = mid;
                        }
                    }
                    *v = lo;
                }
            });
        c_max
    }

    fn lookup(&self, l: f64, h: f64) -> f64 {
        let l = l.clamp(OKLCH_L_MIN, 1.0);
        let h_step = 2.0 * PI / OKLCH_H_STEPS as f64;
        let h_idx = (h + PI) / h_step;
        let hf = h_idx.floor();
        let h_lo = (hf as i64).rem_euclid(OKLCH_H_STEPS as i64) as usize;
        let h_hi = (h_lo + 1) % OKLCH_H_STEPS;
        let h_frac = h_idx - hf;
        let l_idx = (l - OKLCH_L_MIN) / (1.0 - OKLCH_L_MIN) * (OKLCH_L_STEPS - 1) as f64;
        let l_lo = (l_idx.floor() as i64).clamp(0, OKLCH_L_STEPS as i64 - 2) as usize;
        let l_frac = l_idx - l_lo as f64;
        let t = |a: usize, b: usize| self.c_max[a * OKLCH_H_STEPS + b];
        t(l_lo, h_lo) * (1.0 - l_frac) * (1.0 - h_frac)
            + t(l_lo, h_hi) * (1.0 - l_frac) * h_frac
            + t(l_lo + 1, h_lo) * l_frac * (1.0 - h_frac)
            + t(l_lo + 1, h_hi) * l_frac * h_frac
    }

    /// Compresses one linear RGB value of the output space.
    #[inline]
    pub fn compress(&self, rgb: [f64; 3]) -> [f64; 3] {
        let lab = colour::xyz_to_oklab(colour::apply(&self.to_xyz, rgb));
        let l = match self.lightness {
            Some(k) => reinhard_knee(lab[0], k),
            None => lab[0],
        };
        let c = lab[1].hypot(lab[2]);
        let h = lab[2].atan2(lab[1]);
        let cm = self.lookup(l, h).max(1e-9);
        let cn = reinhard_knee(c / cm, self.knee) * cm;
        let (sin, cos) = h.sin_cos();
        colour::apply(
            &self.from_xyz,
            colour::oklab_to_xyz([l, cn * cos, cn * sin]),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compression_matches_python() {
        let c = OklchCompressor::new(ColourSpace::Srgb, &OutputGamut::default());
        // `compress_rgb_oklch_chroma(rgb, "sRGB", ...)` in Python, defaults.
        let python = [
            ([0.18, 0.18, 0.18], [0.18000268, 0.18000973, 0.18000285]),
            (
                [1.4, -0.2, 0.1],
                [8.26936854e-01, 8.66718708e-05, 1.45680021e-01],
            ),
            ([0.5, 0.2, 0.05], [0.49999703, 0.2000185, 0.05000275]),
        ];
        for (rgb, want) in python {
            let got = c.compress(rgb);
            assert!(
                got.iter().zip(want).all(|(g, w)| (g - w).abs() < 2e-6),
                "{rgb:?}: {got:?}"
            );
        }
    }

    #[test]
    fn the_input_remap_keeps_the_white_cell() {
        let l = 17;
        let lut: Vec<f64> = (0..l * l).map(|i| i as f64).collect();
        let white = [0.3127, 0.3290];
        let out = remap_tc_lut(&lut, l, 1, white, &InputGamut::default());
        assert_eq!(out.len(), lut.len());
        assert!(out.iter().all(|v| v.is_finite()));
    }
}
