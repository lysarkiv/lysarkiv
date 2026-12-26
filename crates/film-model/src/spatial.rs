// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! Blurs on single-channel planes (`utils/fast_gaussian_filter.py`): a
//! fused FIR Gaussian for small sigmas, a Young-van Vliet recursive
//! Gaussian for large ones, and the three-Gaussian exponential filter.
//!
//! Planes are row-major `f32` (half the memory of `f64`, and what a GPU
//! uses); the arithmetic runs in `f64`. Edges are handled as in Python:
//! the FIR reflects (`-i - 1`), the IIR starts each pass from the edge
//! value. So on a tile, only pixels at least [`reach`] from a cut edge are
//! exact; [`crate::Plan::margin`] sums the reaches.

use rayon::prelude::*;

/// spektrafilm switches from the FIR to the IIR at this sigma.
pub const SMALL_SIGMA_MAX: f64 = 3.0;
const FIR_TRUNCATE: f64 = 3.0;
const FIR_STRIP: usize = 16;
const IIR_COLUMN_CHUNK: usize = 32;
/// Rows the horizontal recursive pass steps together.
const IIR_ROWS: usize = 4;
/// How far an IIR blur is treated as reaching, in sigmas. The recursive
/// filter never quite ends; past 4 sigma its weight is below 1e-4.
pub const IIR_REACH_SIGMAS: f64 = 4.0;

/// The exponential filter's Gaussian mixture: `(amplitude, sigma / decay)`.
pub const EXPONENTIAL_FIT: [(f64, f64); 3] = [(0.1633, 0.5360), (0.6496, 1.5236), (0.1870, 2.7684)];

/// How many pixels a Gaussian of this sigma reads on each side.
pub fn reach(sigma: f64) -> usize {
    if sigma <= 0.0 {
        0
    } else if sigma >= SMALL_SIGMA_MAX {
        (IIR_REACH_SIGMAS * sigma).ceil() as usize
    } else {
        (FIR_TRUNCATE * sigma + 0.5) as usize
    }
}

/// How many pixels an exponential filter reads on each side.
pub fn exponential_reach(decay: f64) -> usize {
    EXPONENTIAL_FIT
        .iter()
        .map(|(_, r)| reach(r * decay))
        .max()
        .unwrap_or(0)
}

#[inline]
fn reflect(i: isize, n: isize) -> usize {
    if (0..n).contains(&i) {
        return i as usize;
    }
    if (-n..0).contains(&i) {
        return (-i - 1) as usize;
    }
    if (n..2 * n).contains(&i) {
        return (2 * n - 1 - i) as usize;
    }
    let p = 2 * n;
    let mut i = i.rem_euclid(p);
    if i >= n {
        i = p - 1 - i;
    }
    i as usize
}

pub(crate) fn kernel(sigma: f64) -> (Vec<f64>, usize) {
    let r = (FIR_TRUNCATE * sigma + 0.5) as usize;
    let mut k: Vec<f64> = (0..=2 * r)
        .map(|i| {
            let x = i as f64 - r as f64;
            (-0.5 * (x / sigma).powi(2)).exp()
        })
        .collect();
    let total: f64 = k.iter().sum();
    k.iter_mut().for_each(|v| *v /= total);
    (k, r)
}

fn fir(src: &[f32], dst: &mut [f32], w: usize, h: usize, sigma: f64) {
    let (k, r) = kernel(sigma);
    let (wi, hi, ri) = (w as isize, h as isize, r as isize);
    dst.par_chunks_mut(w * FIR_STRIP)
        .enumerate()
        .for_each(|(s, out)| {
            let i0 = s * FIR_STRIP;
            let rows = out.len() / w;
            let mut tmp = vec![0.0f64; rows * w];
            for (kk, &kw) in k.iter().enumerate() {
                for li in 0..rows {
                    let ii = reflect((i0 + li) as isize + kk as isize - ri, hi);
                    let src_row = &src[ii * w..ii * w + w];
                    for (t, &v) in tmp[li * w..li * w + w].iter_mut().zip(src_row) {
                        *t += v as f64 * kw;
                    }
                }
            }
            for li in 0..rows {
                let t = &tmp[li * w..li * w + w];
                let o = &mut out[li * w..li * w + w];
                let inner = if 2 * r < w { r..w - r } else { 0..0 };
                for j in 0..w {
                    let mut s = 0.0;
                    if inner.contains(&j) {
                        for (kk, &kw) in k.iter().enumerate() {
                            s += t[j + kk - r] * kw;
                        }
                    } else {
                        for (kk, &kw) in k.iter().enumerate() {
                            s += t[reflect(j as isize + kk as isize - ri, wi)] * kw;
                        }
                    }
                    o[j] = s as f32;
                }
            }
        });
}

/// Young-van Vliet coefficients `(B, b1, b2, b3)`.
pub(crate) fn yvv(sigma: f64) -> [f64; 4] {
    let q = if sigma >= 2.5 {
        0.98711 * sigma - 0.96330
    } else {
        3.97156 - 4.14554 * (1.0 - 0.26891 * sigma).sqrt()
    };
    let (q2, q3) = (q * q, q * q * q);
    let b0 = 1.57825 + 2.44413 * q + 1.4281 * q2 + 0.422205 * q3;
    let b1 = 2.44413 * q + 2.85619 * q2 + 1.26661 * q3;
    let b2 = -(1.4281 * q2 + 1.26661 * q3);
    let b3 = 0.422205 * q3;
    [1.0 - (b1 + b2 + b3) / b0, b1 / b0, b2 / b0, b3 / b0]
}

/// The horizontal pass on `rows` whole rows of `src` into `dst`, the rows
/// stepped together so their recursions overlap (each row's arithmetic is
/// the same as alone). `line` holds `IIR_ROWS * w` values.
fn iir_rows(src: &[f32], dst: &mut [f32], w: usize, line: &mut [f64], c: &[f64; 4]) {
    const R: usize = IIR_ROWS;
    let [b, b1, b2, b3] = *c;
    let rows = src.len() / w;
    if rows != R {
        for (s, d) in src.chunks_exact(w).zip(dst.chunks_exact_mut(w)) {
            iir_rows_one(s, d, &mut line[..w], c);
        }
        return;
    }
    let (mut s1, mut s2, mut s3) = ([0.0f64; R], [0.0f64; R], [0.0f64; R]);
    for k in 0..R {
        let x0 = src[k * w] as f64;
        (s1[k], s2[k], s3[k]) = (x0, x0, x0);
    }
    for j in 0..w {
        for k in 0..R {
            let v = b * src[k * w + j] as f64 + b1 * s1[k] + b2 * s2[k] + b3 * s3[k];
            line[j * R + k] = v;
            s3[k] = s2[k];
            s2[k] = s1[k];
            s1[k] = v;
        }
    }
    for k in 0..R {
        let xn = line[(w - 1) * R + k];
        (s1[k], s2[k], s3[k]) = (xn, xn, xn);
    }
    for j in (0..w).rev() {
        for k in 0..R {
            let v = b * line[j * R + k] + b1 * s1[k] + b2 * s2[k] + b3 * s3[k];
            dst[k * w + j] = v as f32;
            s3[k] = s2[k];
            s2[k] = s1[k];
            s1[k] = v;
        }
    }
}

/// [`iir_rows`] for one row.
fn iir_rows_one(src: &[f32], dst: &mut [f32], line: &mut [f64], c: &[f64; 4]) {
    let [b, b1, b2, b3] = *c;
    let x0 = src[0] as f64;
    let (mut w1, mut w2, mut w3) = (x0, x0, x0);
    for (l, &v) in line.iter_mut().zip(src.iter()) {
        let w = b * v as f64 + b1 * w1 + b2 * w2 + b3 * w3;
        *l = w;
        w3 = w2;
        w2 = w1;
        w1 = w;
    }
    let xn = *line.last().expect("non-empty row");
    let (mut y1, mut y2, mut y3) = (xn, xn, xn);
    for (l, o) in line.iter().zip(dst.iter_mut()).rev() {
        let y = b * l + b1 * y1 + b2 * y2 + b3 * y3;
        *o = y as f32;
        y3 = y2;
        y2 = y1;
        y1 = y;
    }
}

/// A pointer that may cross threads; each thread touches its own columns.
#[derive(Clone, Copy)]
struct Columns(*mut f32);
// SAFETY: `iir_vertical` gives every task a disjoint range of columns, so no
// element is accessed by two threads.
unsafe impl Send for Columns {}
unsafe impl Sync for Columns {}

fn iir_vertical(data: &mut [f32], w: usize, h: usize, c: &[f64; 4]) {
    let [b, b1, b2, b3] = *c;
    let ptr = Columns(data.as_mut_ptr());
    let chunks = w.div_ceil(IIR_COLUMN_CHUNK);
    (0..chunks)
        .into_par_iter()
        .for_each_init(Vec::new, |fwd, ci| {
            let p = ptr;
            let j0 = ci * IIR_COLUMN_CHUNK;
            let cs = IIR_COLUMN_CHUNK.min(w - j0);
            // The forward pass kept in f64 so the backward pass reads it unrounded.
            fwd.resize(cs * h, 0.0);
            let (mut s1, mut s2, mut s3) = (
                [0.0f64; IIR_COLUMN_CHUNK],
                [0.0f64; IIR_COLUMN_CHUNK],
                [0.0f64; IIR_COLUMN_CHUNK],
            );
            // SAFETY: rows i < h and columns j0..j0+cs are inside `data`, and this
            // task is the only one touching these columns.
            let at = |i: usize, k: usize| unsafe { p.0.add(i * w + j0 + k) };
            for k in 0..cs {
                let x0 = unsafe { *at(0, k) } as f64;
                (s1[k], s2[k], s3[k]) = (x0, x0, x0);
            }
            for i in 0..h {
                for k in 0..cs {
                    let x = unsafe { *at(i, k) } as f64;
                    let v = b * x + b1 * s1[k] + b2 * s2[k] + b3 * s3[k];
                    fwd[i * cs + k] = v;
                    s3[k] = s2[k];
                    s2[k] = s1[k];
                    s1[k] = v;
                }
            }
            for k in 0..cs {
                let xn = fwd[(h - 1) * cs + k];
                (s1[k], s2[k], s3[k]) = (xn, xn, xn);
            }
            for i in (0..h).rev() {
                for k in 0..cs {
                    let v = b * fwd[i * cs + k] + b1 * s1[k] + b2 * s2[k] + b3 * s3[k];
                    unsafe { *at(i, k) = v as f32 };
                    s3[k] = s2[k];
                    s2[k] = s1[k];
                    s1[k] = v;
                }
            }
        });
}

fn iir(src: &[f32], dst: &mut [f32], w: usize, h: usize, sigma: f64) {
    let c = yvv(sigma);
    dst.par_chunks_mut(w * IIR_ROWS)
        .zip(src.par_chunks(w * IIR_ROWS))
        .for_each_init(
            || vec![0.0f64; w * IIR_ROWS],
            |line, (d, s)| iir_rows(s, d, w, line, &c),
        );
    iir_vertical(dst, w, h, &c);
}

/// `fast_gaussian_filter` on one plane, into `dst`.
pub fn gaussian_into(src: &[f32], dst: &mut [f32], w: usize, h: usize, sigma: f64) {
    assert_eq!(src.len(), w * h);
    assert_eq!(dst.len(), w * h);
    if w == 0 || h == 0 {
        return;
    }
    if sigma <= 0.0 || !sigma.is_finite() {
        dst.copy_from_slice(src);
    } else if sigma >= SMALL_SIGMA_MAX {
        iir(src, dst, w, h, sigma);
    } else if reach(sigma) == 0 {
        // A one-tap kernel of weight 1.
        dst.par_iter_mut()
            .zip(src.par_iter())
            .for_each(|(d, &s)| *d = s);
    } else {
        fir(src, dst, w, h, sigma);
    }
}

/// `fast_gaussian_filter` on one plane.
pub fn gaussian(src: &[f32], w: usize, h: usize, sigma: f64) -> Vec<f32> {
    let mut dst = vec![0.0; src.len()];
    gaussian_into(src, &mut dst, w, h, sigma);
    dst
}

/// `fast_exponential_filter` (three Gaussians) on one plane.
pub fn exponential(src: &[f32], w: usize, h: usize, decay: f64) -> Vec<f32> {
    let mut acc = vec![0.0f32; src.len()];
    let mut g = vec![0.0f32; src.len()];
    for (amp, ratio) in EXPONENTIAL_FIT {
        gaussian_into(src, &mut g, w, h, ratio * decay);
        acc.par_iter_mut()
            .zip(g.par_iter())
            .for_each(|(a, &v)| *a = (*a as f64 + amp * v as f64) as f32);
    }
    acc
}

/// `(1 - weight) * gaussian(sigma) + weight * exponential(decay)`, the
/// shape of both the in-emulsion scatter and the coupler diffusion.
pub fn core_and_tail(
    src: &[f32],
    w: usize,
    h: usize,
    sigma: f64,
    decay: f64,
    weight: f64,
) -> Vec<f32> {
    let mut out = gaussian(src, w, h, sigma);
    let tail = exponential(src, w, h, decay);
    out.par_iter_mut()
        .zip(tail.par_iter())
        .for_each(|(o, &t)| *o = ((*o as f64) * (1.0 - weight) + t as f64 * weight) as f32);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn impulse(w: usize, h: usize) -> Vec<f32> {
        let mut v = vec![0.0; w * h];
        v[(h / 2) * w + w / 2] = 1.0;
        v
    }

    /// Mass, x width, centre and centre+5 pixels of an impulse blur, from
    /// Python's `fast_gaussian_filter` (101 × 77, impulse at (50, 38)).
    const PYTHON: [(f64, f64, f64, f64, f64); 4] = [
        (0.7, 1.0, 0.698432422874, 0.32480024818, 0.0),
        (2.0, 1.0, 1.9877783033, 0.0398703562167, 0.00175178119463),
        (
            5.0,
            1.00006725078,
            5.55612760112,
            0.00631941432743,
            0.00366299742178,
        ),
        (
            12.0,
            1.03373050746,
            12.6124864119,
            0.00110433295958,
            0.0010009176588,
        ),
    ];

    #[test]
    fn impulse_blurs_match_python() {
        let (w, h) = (101, 77);
        for (sigma, mass, width, centre, side) in PYTHON {
            let out = gaussian(&impulse(w, h), w, h, sigma);
            let m: f64 = out.iter().map(|&v| v as f64).sum();
            let var: f64 = out
                .iter()
                .enumerate()
                .map(|(i, &v)| ((i % w) as f64 - 50.0).powi(2) * v as f64)
                .sum();
            assert!((m - mass).abs() < 1e-5, "sigma {sigma}: mass {m}");
            assert!(
                (var.sqrt() - width).abs() < 1e-4,
                "sigma {sigma}: width {}",
                var.sqrt()
            );
            assert!(
                (out[38 * w + 50] as f64 - centre).abs() < 1e-6,
                "sigma {sigma}: centre"
            );
            assert!(
                (out[38 * w + 55] as f64 - side).abs() < 1e-6,
                "sigma {sigma}: side"
            );
        }
    }

    #[test]
    fn a_flat_plane_stays_flat() {
        let (w, h) = (40, 30);
        let flat = vec![0.25f32; w * h];
        for sigma in [0.0, 1.0, 4.0, 30.0] {
            assert!(
                gaussian(&flat, w, h, sigma)
                    .iter()
                    .all(|v| (v - 0.25).abs() < 1e-6)
            );
        }
        assert!(
            exponential(&flat, w, h, 9.0)
                .iter()
                .all(|v| (v - 0.25).abs() < 1e-4)
        );
    }
}
