// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.

use crate::error::{Error, Result};
use crate::render::Region;
use crate::spatial;
use rayon::prelude::*;
use std::borrow::Cow;

// Separable fit to the default Black Pro-Mist radial PSF, including its
// different halo weights in R, G and B. Widths are on the film plane.
const SIGMA_UM: [f64; 4] = [15.269, 44.173, 128.218, 346.138];
const WEIGHTS: [[f64; 4]; 3] = [
    [0.222_959, 0.206_491, 0.240_890, 0.329_660],
    [0.222_170, 0.270_446, 0.269_693, 0.237_691],
    [0.221_351, 0.361_416, 0.304_993, 0.112_240],
];
// The sampled PSF's central peak is sharper than the Gaussian fit.
const CENTER_RESIDUAL: [f64; 3] = [0.000_169_58, 0.000_172_49, 0.000_176_23];

pub(crate) const SCALE: usize = 4;
const COARSE_SIGMA_MIN: f64 = 6.0;

#[derive(Clone, Debug)]
pub(crate) struct Diffusion {
    scatter: f64,
}

impl Diffusion {
    pub(crate) fn new(grade: f64) -> Result<Option<Self>> {
        if !grade.is_finite() || grade < 0.0 {
            return Err(Error::parameter(
                "camera diffusion strength must be finite and non-negative",
            ));
        }
        if grade == 0.0 {
            return Ok(None);
        }
        // Python interpolates between commercial grades in log2 space.
        // Below the first grade, fade to zero rather than snap the filter on.
        let scatter = match grade.log2() {
            g if g < -3.0 => 0.10 * (grade * 8.0),
            g if g < -2.0 => 0.10 + 0.10 * (g + 3.0),
            g if g < -1.0 => 0.20 + 0.15 * (g + 2.0),
            g => 0.35 + 0.20 * (g + 1.0).clamp(0.0, 2.0),
        } * 0.75;
        Ok(Some(Self { scatter }))
    }

    pub(crate) fn reach(pitch: f64) -> usize {
        // Use a longer settling distance than the other recursive blurs;
        // the input at this stage can contain very bright highlights.
        let sigma = SIGMA_UM[3] / pitch;
        let reach = (7.0 * sigma).ceil() as usize;
        if sigma >= COARSE_SIGMA_MIN {
            reach.saturating_add(2 * SCALE)
        } else {
            reach
        }
    }

    pub(crate) fn taps(pitch: f64) -> [f64; 4] {
        SIGMA_UM.map(|v| v / pitch)
    }

    pub(crate) fn is_coarse(sigma: f64) -> bool {
        sigma >= COARSE_SIGMA_MIN
    }

    pub(crate) fn coarse_sigma(sigma: f64) -> f64 {
        // Remove the variance introduced by the box reduction and linear
        // reconstruction (averaged over the four possible phases).
        (sigma * sigma - ((SCALE * SCALE - 1) as f64 / 4.0)).sqrt() / SCALE as f64
    }

    pub(crate) fn coarse_size(n: usize) -> usize {
        n.div_ceil(SCALE) + 1
    }

    pub(crate) fn blend(&self, channel: usize, pitch: f64) -> (f64, [f64; 4]) {
        if pitch > 6.0 * SIGMA_UM[3] {
            // All four FIR kernels fit in one pixel.
            return (1.0, [0.0; 4]);
        }
        let sigma = Self::taps(pitch);
        let mut weights = WEIGHTS[channel];
        for (weight, s) in weights.iter_mut().zip(sigma) {
            if s < 1.0 {
                // Sample the continuous Gaussian on the pixel grid before
                // normalising the mixture, as Python does for the radial PSF.
                let mass = 1.0
                    + 2.0
                        * (1..=4)
                            .map(|i| (-0.5 * (i as f64 / s).powi(2)).exp())
                            .sum::<f64>();
                *weight *= (mass / (std::f64::consts::TAU.sqrt() * s)).powi(2);
            }
        }
        let centre = CENTER_RESIDUAL[channel] * pitch * pitch;
        let total = weights.iter().sum::<f64>() + centre;
        (
            1.0 - self.scatter + self.scatter * (centre / total),
            weights.map(|w| self.scatter * (w / total)),
        )
    }

    pub(crate) fn render(
        &self,
        raw: &[Vec<f32>],
        w: usize,
        h: usize,
        origin: (usize, usize),
        pitch: f64,
        out: Region,
    ) -> Vec<Vec<f32>> {
        let sigma = Self::taps(pitch);
        // Only the output crop needs fine blurs; the extra exposure pixels
        // are there for the broad lobes on the coarse grid.
        let fine_reach = sigma
            .into_iter()
            .filter(|&s| !Self::is_coarse(s))
            .map(|s| {
                if s < spatial::SMALL_SIGMA_MAX {
                    spatial::reach(s)
                } else {
                    (7.0 * s).ceil() as usize
                }
            })
            .max()
            .unwrap_or(0);
        let fine_x = out.x.saturating_sub(fine_reach);
        let fine_y = out.y.saturating_sub(fine_reach);
        let fine_w = (out.x + out.width + fine_reach).min(w) - fine_x;
        let fine_h = (out.y + out.height + fine_reach).min(h) - fine_y;
        let mut fine_blurs: Vec<_> = sigma
            .into_iter()
            .enumerate()
            .filter(|&(_, s)| !Self::is_coarse(s))
            .map(|(i, s)| (i, s, vec![0.0; fine_w * fine_h]))
            .collect();
        let (cw, ch) = (Self::coarse_size(w), Self::coarse_size(h));
        let (ox, oy) = (origin.0 % SCALE, origin.1 % SCALE);
        let mut coarse = sigma
            .into_iter()
            .any(Self::is_coarse)
            .then(|| (vec![0.0; cw * ch], vec![0.0; cw * ch], vec![0.0; cw * ch]));
        let x_interp = coarse.as_ref().map(|_| {
            (out.x..out.x + out.width)
                .map(|x| sample(x + ox, cw))
                .collect::<Vec<_>>()
        });
        let mut result = Vec::with_capacity(raw.len());
        for (ch, plane) in raw.iter().enumerate() {
            let (direct, weights) = self.blend(ch, pitch);
            let fine: Cow<'_, [f32]> = if fine_w == w {
                Cow::Borrowed(&plane[fine_y * w..(fine_y + fine_h) * w])
            } else {
                Cow::Owned(
                    (fine_y..fine_y + fine_h)
                        .flat_map(|y| &plane[(y * w + fine_x)..][..fine_w])
                        .copied()
                        .collect(),
                )
            };
            for (_, s, tmp) in &mut fine_blurs {
                spatial::gaussian_into(&fine, tmp, fine_w, fine_h, *s);
            }
            if let Some((input, tmp, blurred)) = &mut coarse {
                reduce(plane, w, h, (ox, oy), cw, input);
                blurred.fill(0.0);
                for (s, weight) in sigma
                    .into_iter()
                    .zip(weights)
                    .filter(|(s, _)| Self::is_coarse(*s))
                {
                    spatial::gaussian_into(input, tmp, cw, input.len() / cw, Self::coarse_sigma(s));
                    blurred
                        .par_iter_mut()
                        .zip(tmp.par_iter())
                        .for_each(|(a, &v)| *a += weight * f64::from(v));
                }
            }
            let mut pixels = vec![0.0; out.width * out.height];
            pixels.par_chunks_mut(out.width).enumerate().for_each_init(
                || vec![0.0; out.width],
                |row, (y, dst)| {
                    let raw = &plane[((out.y + y) * w + out.x)..][..out.width];
                    for (a, &v) in row.iter_mut().zip(raw) {
                        *a = direct * f64::from(v);
                    }
                    let i = (out.y - fine_y + y) * fine_w + out.x - fine_x;
                    for (tap, _, tmp) in &fine_blurs {
                        let weight = weights[*tap];
                        for (a, &v) in row.iter_mut().zip(&tmp[i..][..out.width]) {
                            *a += weight * f64::from(v);
                        }
                    }
                    if let (Some((_, _, blurred)), Some(x_interp)) = (&coarse, &x_interp) {
                        let (y0, y1, fy) = sample(out.y + oy + y, blurred.len() / cw);
                        let (top, bottom) = (&blurred[y0 * cw..][..cw], &blurred[y1 * cw..][..cw]);
                        for ((v, &a), &(x0, x1, fx)) in dst.iter_mut().zip(row.iter()).zip(x_interp)
                        {
                            let t = top[x0] * (1.0 - fx) + top[x1] * fx;
                            let b = bottom[x0] * (1.0 - fx) + bottom[x1] * fx;
                            *v = (a + t * (1.0 - fy) + b * fy) as f32;
                        }
                    } else {
                        for (v, &a) in dst.iter_mut().zip(row.iter()) {
                            *v = a as f32;
                        }
                    }
                },
            );
            result.push(pixels);
        }
        result
    }
}

fn reduce(plane: &[f32], w: usize, h: usize, (ox, oy): (usize, usize), cw: usize, out: &mut [f32]) {
    out.par_chunks_mut(cw).enumerate().for_each(|(y, row)| {
        let rows: [&[f32]; SCALE] = std::array::from_fn(|dy| {
            let iy = (SCALE * y + dy).saturating_sub(oy).min(h - 1);
            &plane[iy * w..][..w]
        });
        for (x, dst) in row.iter_mut().enumerate() {
            let mut sum = 0.0;
            let first = SCALE * x;
            if first >= ox && first - ox + SCALE <= w {
                let x0 = first - ox;
                for input in rows {
                    for &v in &input[x0..x0 + SCALE] {
                        sum += f64::from(v);
                    }
                }
            } else {
                for input in rows {
                    for dx in 0..SCALE {
                        let ix = (first + dx).saturating_sub(ox).min(w - 1);
                        sum += f64::from(input[ix]);
                    }
                }
            }
            *dst = (sum / (SCALE * SCALE) as f64) as f32;
        }
    });
}

fn sample(pos: usize, limit: usize) -> (usize, usize, f64) {
    let v = ((pos as f64 + 0.5) / SCALE as f64 - 0.5).clamp(0.0, (limit - 1) as f64);
    let lo = v as usize;
    (lo, (lo + 1).min(limit - 1), v - lo as f64)
}
