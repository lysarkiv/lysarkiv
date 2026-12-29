// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! Rendering images with a [`Plan`]: the whole frame, one region, or the
//! whole frame in bands.
//!
//! Images are interleaved RGB `f32`, row-major: the input is linear in the
//! look's input space, the output is in its output space and encoding.
//!
//! Spatial steps (halation, coupler spread, grain, sharpening) need pixels
//! around the ones they write. A region is rendered from a crop that is
//! [`Plan::margin`] larger on every side (clamped to the frame), and the
//! grain is drawn from frame positions, so a region matches the same
//! pixels of the whole frame up to the recursive blurs' tails (below 1e-4
//! of the signal). Bands run one after the other, each using every core,
//! so memory stays at about one band's planes.

use crate::error::{Error, Result};
use crate::plan::Plan;
use crate::spatial;
use rayon::prelude::*;

/// Per-render settings that are not part of the look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderOptions {
    /// Size of one pixel on the film, µm. Use [`crate::plan::pixel_pitch_um`]
    /// for spektrafilm's rule (the film format over the long side).
    pub pixel_pitch_um: f64,
    /// Grain seed.
    pub seed: u64,
}

/// A rectangle in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

/// A good band height for [`Plan::render_in_bands`], rows (before the
/// margins).
pub const DEFAULT_BAND_ROWS: usize = 1024;

fn check(input: &[f32], width: usize, height: usize, opts: &RenderOptions) -> Result<()> {
    let pixels = width.checked_mul(height).and_then(|p| p.checked_mul(3));
    if pixels != Some(input.len()) {
        return Err(Error::parameter(
            "the input must hold width × height RGB values",
        ));
    }
    if width > u32::MAX as usize || height > u32::MAX as usize {
        return Err(Error::parameter("the image is too large"));
    }
    if !(opts.pixel_pitch_um.is_finite() && opts.pixel_pitch_um > 0.0) {
        return Err(Error::parameter("the pixel pitch must be above zero"));
    }
    Ok(())
}

fn planes(n: usize, len: usize) -> Vec<Vec<f32>> {
    (0..n).map(|_| vec![0.0f32; len]).collect()
}

#[inline]
fn get3(planes: &[Vec<f32>], i: usize) -> [f64; 3] {
    std::array::from_fn(|c| planes.get(c).map_or(0.0, |p| p[i] as f64))
}

/// Runs `f` on every pixel index of `n`, in parallel row chunks, writing
/// the returned values into `out` planes.
fn per_pixel<const K: usize>(out: &mut [Vec<f32>], n: usize, f: impl Fn(usize) -> [f64; K] + Sync) {
    const CHUNK: usize = 4096;
    let k = out.len().min(K);
    let ptrs: Vec<Plane> = out.iter_mut().map(|p| Plane(p.as_mut_ptr())).collect();
    (0..n.div_ceil(CHUNK)).into_par_iter().for_each(|ci| {
        let ptrs = &ptrs;
        for i in ci * CHUNK..((ci + 1) * CHUNK).min(n) {
            let v = f(i);
            for (c, p) in ptrs.iter().enumerate().take(k) {
                // SAFETY: every plane holds `n` values and each index is
                // written by exactly one task.
                unsafe { *p.0.add(i) = v[c] as f32 };
            }
        }
    });
}

#[derive(Clone, Copy)]
struct Plane(*mut f32);
// SAFETY: `per_pixel` hands each index to exactly one task.
unsafe impl Send for Plane {}
unsafe impl Sync for Plane {}

impl Plan {
    /// Renders the whole frame in one piece.
    pub fn render(
        &self,
        input: &[f32],
        width: usize,
        height: usize,
        opts: &RenderOptions,
    ) -> Result<Vec<f32>> {
        check(input, width, height, opts)?;
        let mut out = vec![0.0f32; input.len()];
        self.render_into(
            input,
            width,
            height,
            Region {
                x: 0,
                y: 0,
                width,
                height,
            },
            opts,
            &mut out,
            width,
        )?;
        Ok(out)
    }

    /// Renders the whole frame in full-width bands of `rows` rows, one after
    /// the other. Peak memory is about one band's working planes (with its
    /// margins above and below) on top of the input and output; full-width
    /// bands pay the margin on two sides only, so they cost less extra work
    /// than square tiles.
    pub fn render_in_bands(
        &self,
        input: &[f32],
        width: usize,
        height: usize,
        opts: &RenderOptions,
        rows: usize,
    ) -> Result<Vec<f32>> {
        check(input, width, height, opts)?;
        if rows == 0 {
            return Err(Error::parameter("the band height must be above zero"));
        }
        let mut out = vec![0.0f32; input.len()];
        for y in (0..height).step_by(rows) {
            let r = Region {
                x: 0,
                y,
                width,
                height: rows.min(height - y),
            };
            self.render_into(
                input,
                width,
                height,
                r,
                opts,
                &mut out[y * width * 3..],
                width,
            )?;
        }
        Ok(out)
    }

    /// Renders one region of the frame; the result is `region.width` ×
    /// `region.height` RGB values.
    pub fn render_region(
        &self,
        input: &[f32],
        width: usize,
        height: usize,
        region: Region,
        opts: &RenderOptions,
    ) -> Result<Vec<f32>> {
        check(input, width, height, opts)?;
        let mut out = vec![0.0f32; region.width * region.height * 3];
        self.render_into(input, width, height, region, opts, &mut out, region.width)?;
        Ok(out)
    }

    /// Renders a window of a larger frame: `input` is the window (`width`
    /// × `height` RGB values) and `origin` its top-left pixel in the
    /// frame. Grain is drawn at frame positions, so windows of one frame
    /// draw the same grain where they overlap. The spatial steps see only
    /// the window, so keep [`Plan::margin`] around the part you use; there
    /// the window gives the frame's pixels, as a region does.
    pub fn render_window(
        &self,
        input: &[f32],
        width: usize,
        height: usize,
        origin: (usize, usize),
        opts: &RenderOptions,
    ) -> Result<Vec<f32>> {
        check(input, width, height, opts)?;
        if origin
            .0
            .checked_add(width)
            .is_none_or(|e| e > u32::MAX as usize)
            || origin
                .1
                .checked_add(height)
                .is_none_or(|e| e > u32::MAX as usize)
        {
            return Err(Error::parameter("the window must lie inside a u32 frame"));
        }
        let mut out = vec![0.0f32; input.len()];
        let whole = Region {
            x: 0,
            y: 0,
            width,
            height,
        };
        self.render_into_at(input, width, height, whole, opts, &mut out, width, origin)?;
        Ok(out)
    }

    /// Renders `region` into `out`, whose rows are `out_stride` pixels apart.
    #[allow(clippy::too_many_arguments)]
    fn render_into(
        &self,
        input: &[f32],
        width: usize,
        height: usize,
        region: Region,
        opts: &RenderOptions,
        out: &mut [f32],
        out_stride: usize,
    ) -> Result<()> {
        self.render_into_at(input, width, height, region, opts, out, out_stride, (0, 0))
    }

    /// [`Self::render_into`] for a frame that is a window at `origin` of a
    /// larger one ([`Self::render_window`]).
    #[allow(clippy::too_many_arguments)]
    fn render_into_at(
        &self,
        input: &[f32],
        width: usize,
        height: usize,
        region: Region,
        opts: &RenderOptions,
        out: &mut [f32],
        out_stride: usize,
        origin: (usize, usize),
    ) -> Result<()> {
        let Region {
            x,
            y,
            width: rw,
            height: rh,
        } = region;
        if x.checked_add(rw).is_none_or(|e| e > width)
            || y.checked_add(rh).is_none_or(|e| e > height)
        {
            return Err(Error::parameter("the region must lie inside the frame"));
        }
        if rw == 0 || rh == 0 {
            return Ok(());
        }
        if self.is_per_pixel() {
            out.par_chunks_mut(out_stride * 3)
                .take(rh)
                .enumerate()
                .for_each(|(j, row)| {
                    let src = &input[((y + j) * width + x) * 3..((y + j) * width + x + rw) * 3];
                    for (o, i) in row[..rw * 3].chunks_exact_mut(3).zip(src.chunks_exact(3)) {
                        let v = self.pixel([i[0] as f64, i[1] as f64, i[2] as f64]);
                        o.copy_from_slice(&v.map(|c| c as f32));
                    }
                });
        } else {
            self.render_crop(input, width, height, region, opts, out, out_stride, origin);
        }
        Ok(())
    }

    /// The plane pipeline for one region, writing its interleaved, encoded
    /// RGB into `out` (rows `out_stride` pixels apart). Each step runs on the smallest crop the later steps need: the
    /// region grown by the reaches of the spatial steps still to come, so
    /// the costly spectral steps run close to the region itself.
    #[allow(clippy::too_many_arguments)]
    fn render_crop(
        &self,
        input: &[f32],
        width: usize,
        height: usize,
        region: Region,
        opts: &RenderOptions,
        out: &mut [f32],
        out_stride: usize,
        origin: (usize, usize),
    ) {
        let pitch = opts.pixel_pitch_um;
        let nf = self.film_channels;
        let [r_exposure, r_couplers, r_grain, r_unsharp] = self.reaches(pitch);
        let grow = |r: Crop, m: usize| {
            let (x0, y0) = (r.x.saturating_sub(m), r.y.saturating_sub(m));
            let (x1, y1) = (
                (r.x + r.w).saturating_add(m).min(width),
                (r.y + r.h).saturating_add(m).min(height),
            );
            Crop {
                x: x0,
                y: y0,
                w: x1 - x0,
                h: y1 - y0,
            }
        };
        let c4 = Crop {
            x: region.x,
            y: region.y,
            w: region.width,
            h: region.height,
        };
        let c3 = grow(c4, r_unsharp);
        let c2 = grow(c3, r_grain);
        let c1 = grow(c2, r_couplers);
        let exposure = grow(c1, r_exposure);
        let c0 = if self.camera_diffusion.is_some() {
            grow(c1, self.halation_reach(pitch))
        } else {
            exposure
        };

        // Exposure, camera diffusion, then halation.
        let n = exposure.w * exposure.h;
        let mut raw = planes(nf, n);
        per_pixel::<3>(&mut raw, n, |i| {
            let p = ((exposure.y + i / exposure.w) * width + exposure.x + i % exposure.w) * 3;
            self.expose
                .expose([input[p] as f64, input[p + 1] as f64, input[p + 2] as f64])
        });
        let mut raw = if let Some(diffusion) = &self.camera_diffusion {
            diffusion.render(
                &raw,
                exposure.w,
                exposure.h,
                (origin.0 + exposure.x, origin.1 + exposure.y),
                pitch,
                Region {
                    x: c0.x - exposure.x,
                    y: c0.y - exposure.y,
                    width: c0.w,
                    height: c0.h,
                },
            )
        } else {
            raw
        };
        let n = c0.w * c0.h;
        if let Some(h) = &self.halation {
            let (w, hh) = (c0.w, c0.h);
            if h.scatters(nf) {
                for (c, p) in raw.iter_mut().enumerate() {
                    let core = (h.scatter_core_um[c] / pitch).max(1e-6);
                    let tail = (h.scatter_tail_um[c] / pitch).max(1e-6);
                    let blurred =
                        spatial::core_and_tail(p, w, hh, core, tail, h.scatter_tail_weight[c]);
                    let s = h.scatter_amount;
                    p.par_iter_mut()
                        .zip(blurred.par_iter())
                        .for_each(|(v, &b)| *v = (*v as f64 * (1.0 - s) + b as f64 * s) as f32);
                }
            }
            if h.bounces(nf) {
                let mut tmp = vec![0.0f32; n];
                for (c, p) in raw.iter_mut().enumerate() {
                    let a = h.strength[c];
                    let norm = if h.renormalize { 1.0 + a } else { 1.0 };
                    if a == 0.0 && norm == 1.0 {
                        // (v + blur * 0) / 1: nothing to blur.
                        continue;
                    }
                    let mut acc = vec![0.0f64; n];
                    for (k, wk) in h.bounce_weights.iter().enumerate() {
                        let sigma =
                            (h.first_sigma_um[c] / pitch * ((k + 1) as f64).sqrt()).max(1e-6);
                        spatial::gaussian_into(p, &mut tmp, w, hh, sigma);
                        acc.par_iter_mut()
                            .zip(tmp.par_iter())
                            .for_each(|(a, &t)| *a += t as f64 * wk);
                    }
                    p.par_iter_mut()
                        .zip(acc.par_iter())
                        .for_each(|(v, &b)| *v = ((*v as f64 + b * a) / norm) as f32);
                }
            }
        }
        let raw = cut(raw, c0, c1);

        // Development, with the coupler correction spread over c1.
        let n = c1.w * c1.h;
        let mut log_raw = planes(nf, n);
        per_pixel::<3>(&mut log_raw, n, |i| self.log_raw(get3(&raw, i)));
        drop(raw);
        let spread = self.couplers.as_ref().and_then(|c| c.diffusion);
        let mut density;
        if let Some((size, tail, weight)) = spread {
            let mut correction = planes(nf, n);
            per_pixel::<3>(&mut correction, n, |i| {
                self.develop_start(get3(&log_raw, i)).1
            });
            for p in correction.iter_mut() {
                *p = spatial::core_and_tail(p, c1.w, c1.h, size / pitch, tail / pitch, weight);
            }
            let (log_raw, correction) = (cut(log_raw, c1, c2), cut(correction, c1, c2));
            let n = c2.w * c2.h;
            density = planes(nf, n);
            per_pixel::<3>(&mut density, n, |i| {
                self.develop_finish(get3(&log_raw, i), [0.0; 3], get3(&correction, i))
            });
        } else {
            let log_raw = cut(log_raw, c1, c2);
            let n = c2.w * c2.h;
            density = planes(nf, n);
            per_pixel::<3>(&mut density, n, |i| {
                let l = get3(&log_raw, i);
                let (d, c) = self.develop_start(l);
                self.develop_finish(l, d, c)
            });
        }
        if let Some(g) = &self.grain {
            let gain = self.preview_grain_gain(pitch);
            let at = (origin.0 + c2.x, origin.1 + c2.y);
            g.apply(&mut density, (c2.w, c2.h), at, opts, &gain);
        }
        let density = cut(density, c2, c3);

        // Print, scan, sharpen, encode.
        let n = c3.w * c3.h;
        let mut rgb = planes(3, n);
        per_pixel::<3>(&mut rgb, n, |i| self.print_and_scan(get3(&density, i)));
        drop(density);
        if let Some((sigma, amount)) = self.unsharp {
            let mut blurred = vec![0.0f32; n];
            for p in rgb.iter_mut() {
                spatial::gaussian_into(p, &mut blurred, c3.w, c3.h, sigma);
                p.par_iter_mut()
                    .zip(blurred.par_iter())
                    .for_each(|(v, &b)| *v = (*v as f64 + amount * (*v as f64 - b as f64)) as f32);
            }
        }
        let (dx, dy) = (c4.x - c3.x, c4.y - c3.y);
        out.par_chunks_mut(out_stride * 3)
            .take(c4.h)
            .enumerate()
            .for_each(|(j, row)| {
                for (i, o) in row[..c4.w * 3].chunks_exact_mut(3).enumerate() {
                    let k = (dy + j) * c3.w + dx + i;
                    let v = self.encode([rgb[0][k] as f64, rgb[1][k] as f64, rgb[2][k] as f64]);
                    o.copy_from_slice(&v.map(|c| c as f32));
                }
            });
    }
}

/// A rectangle of the frame that a step works on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Crop {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

/// Cuts planes covering `from` down to `to` (which lies inside it).
fn cut(planes: Vec<Vec<f32>>, from: Crop, to: Crop) -> Vec<Vec<f32>> {
    if from == to {
        return planes;
    }
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    planes
        .into_iter()
        .map(|p| {
            let mut out = Vec::with_capacity(to.w * to.h);
            for y in 0..to.h {
                let s = (dy + y) * from.w + dx;
                out.extend_from_slice(&p[s..s + to.w]);
            }
            out
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::profile::{Matrix, Profile, tests::synthetic_json};
    use crate::data::table::{
        SpectralTable,
        tests::{DESCRIPTOR, flat_npy},
    };
    use crate::{EnlargerFilters, Look, Output, StockData};

    fn look() -> Look {
        let film = Profile::load(synthetic_json("negative", "color").as_bytes()).unwrap();
        Look::new(film, Output::Scan, &StockData::default()).unwrap()
    }

    fn plan(look: &Look) -> Plan {
        let table = SpectralTable::load(&flat_npy(), DESCRIPTOR.as_bytes()).unwrap();
        look.plan(&table, &EnlargerFilters::default()).unwrap()
    }

    fn scene(w: usize, h: usize) -> Vec<f32> {
        let mut img = vec![0.0f32; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                let v = 0.02 + 0.3 * ((x / 9 + y / 13) % 3) as f32 + 0.1 * (x as f32 / w as f32);
                img[i..i + 3].copy_from_slice(&[v, v * 0.8, v * 0.6]);
                if (x as isize - 150).abs() < 4 && (y as isize - 90).abs() < 4 {
                    img[i..i + 3].copy_from_slice(&[20.0, 18.0, 15.0]);
                }
            }
        }
        img
    }

    /// A slide with every coupler strength at zero develops as with
    /// couplers off. The receiver's reference and knee are then both zero,
    /// which used to give 0 / 0 and a NaN curve that panicked.
    #[test]
    fn a_slide_with_zero_couplers_renders_as_without_couplers() {
        let film = Profile::load(synthetic_json("positive", "color").as_bytes()).unwrap();
        let mut look = Look::new(film, Output::Scan, &StockData::default())
            .unwrap()
            .without_spatial_effects()
            .without_grain();
        look.couplers.gamma_samelayer_rgb = [0.0; 3];
        look.couplers.gamma_interlayer_r_to_gb = [0.0; 2];
        look.couplers.gamma_interlayer_g_to_rb = [0.0; 2];
        look.couplers.gamma_interlayer_b_to_rg = [0.0; 2];
        let zero = plan(&look);
        look.couplers.active = false;
        let off = plan(&look);
        for pixel in [[0.0, 0.0, 0.0], [0.18, 0.18, 0.18], [0.6, 0.2, 0.05]] {
            let (a, b) = (zero.pixel(pixel), off.pixel(pixel));
            for (a, b) in a.iter().zip(b) {
                assert!(a.is_finite() && (a - b).abs() < 1e-9, "{a} {b}");
            }
        }
    }

    /// The scanner's view gain scales the scanned light and nothing else,
    /// and a gain that is not above zero is refused.
    #[test]
    fn the_view_gain_scales_the_scan() {
        let mut look = look().without_spatial_effects().without_grain();
        look.encoding = crate::Encoding::Linear;
        look.output_gamut = None;
        let pixel = [0.2, 0.15, 0.1];
        let plain = plan(&look).pixel(pixel);
        look.scanner.view_gain = 1.5;
        let brighter = plan(&look).pixel(pixel);
        for (a, b) in plain.iter().zip(brighter) {
            assert!((b - 1.5 * a).abs() < 1e-12 * a.abs().max(1.0), "{a} {b}");
        }
        look.scanner.view_gain = 0.0;
        let table = SpectralTable::load(&flat_npy(), DESCRIPTOR.as_bytes()).unwrap();
        assert!(look.plan(&table, &EnlargerFilters::default()).is_err());
    }

    /// Bands and regions give the whole frame's pixels, to the recursive
    /// blurs' cut-off tails (about 1e-5). Grain draws have soft steps, so
    /// such a tiny difference stays tiny with grain too.
    #[test]
    fn bands_and_regions_match_the_whole_frame() {
        for grain in [false, true] {
            let mut look = look();
            // A shorter coupler tail than the default 200 µm, so the margin
            // is well inside the frame and the bands really cut.
            look.couplers.diffusion_tail_um = 40.0;
            look.grain.active = grain;
            let p = plan(&look);
            assert!(p.halation.is_some() && p.unsharp.is_some());
            assert!(p.couplers.as_ref().is_some_and(|c| c.diffusion.is_some()));
            let (w, h) = (400, 300);
            let img = scene(w, h);
            let opts = RenderOptions {
                pixel_pitch_um: 8.0,
                seed: 3,
            };
            assert!(p.margin(opts.pixel_pitch_um) < 200);
            let whole = p.render(&img, w, h, &opts).unwrap();
            let banded = p.render_in_bands(&img, w, h, &opts, 96).unwrap();
            let region = Region {
                x: 137,
                y: 151,
                width: 90,
                height: 70,
            };
            let part = p.render_region(&img, w, h, region, &opts).unwrap();
            let mut diffs: Vec<f32> = whole
                .iter()
                .zip(&banded)
                .map(|(a, b)| (a - b).abs())
                .collect();
            for y in 0..region.height {
                let row = ((region.y + y) * w + region.x) * 3;
                let ours = &part[y * region.width * 3..(y + 1) * region.width * 3];
                diffs.extend(
                    ours.iter()
                        .zip(&whole[row..row + region.width * 3])
                        .map(|(a, b)| (a - b).abs()),
                );
            }
            assert!(diffs.iter().all(|d| d.is_finite()), "non-finite difference");
            let worst = diffs.iter().copied().fold(0.0f32, f32::max);
            let flipped = diffs.iter().filter(|&&d| d > 1e-4).count() as f64 / diffs.len() as f64;
            println!(
                "grain {grain}: bands and region vs whole frame max {worst:.1e}, {:.3}% of values off by more than 1e-4",
                flipped * 100.0
            );
            assert!(
                worst < 5e-5,
                "bands differ from the whole frame by {worst} ({flipped})"
            );
        }
        // Another seed gives other grain.
        let p = plan(&look());
        let (w, h) = (64, 48);
        let img = scene(w, h);
        let opts = RenderOptions {
            pixel_pitch_um: 8.0,
            seed: 3,
        };
        let a = p.render(&img, w, h, &opts).unwrap();
        let b = p
            .render(&img, w, h, &RenderOptions { seed: 4, ..opts })
            .unwrap();
        assert!(a.iter().zip(&b).any(|(a, b)| (a - b).abs() > 1e-3));
    }

    /// A window of a frame, with the margin around the part kept, gives
    /// that part of the whole frame, grain included: the grain is drawn at
    /// frame positions.
    #[test]
    fn a_window_matches_the_whole_frame() {
        let mut look = look();
        look.couplers.diffusion_tail_um = 40.0;
        let p = plan(&look);
        let (w, h) = (720, 560);
        let img = scene(w, h);
        let opts = RenderOptions {
            pixel_pitch_um: 8.0,
            seed: 3,
        };
        let m = p.margin(opts.pixel_pitch_um);
        let whole = p.render(&img, w, h, &opts).unwrap();
        let (x0, y0) = (40, 30);
        let (ww, wh) = (w - x0 - 20, h - y0 - 10);
        assert!(ww > 2 * m + 20 && wh > 2 * m + 20, "margin {m}");
        let mut window = Vec::with_capacity(ww * wh * 3);
        for y in y0..y0 + wh {
            window.extend_from_slice(&img[(y * w + x0) * 3..(y * w + x0 + ww) * 3]);
        }
        let ours = p.render_window(&window, ww, wh, (x0, y0), &opts).unwrap();
        let mut worst = 0.0f32;
        for y in m..wh - m {
            for x in m..ww - m {
                for c in 0..3 {
                    let a = ours[(y * ww + x) * 3 + c];
                    let b = whole[((y0 + y) * w + x0 + x) * 3 + c];
                    worst = worst.max((a - b).abs());
                }
            }
        }
        assert!(worst < 5e-5, "window vs whole frame: {worst}");
        // Without the origin the grain is another frame's.
        let shifted = p.render_window(&window, ww, wh, (0, 0), &opts).unwrap();
        assert!(shifted.iter().zip(&ours).any(|(a, b)| (a - b).abs() > 1e-3));
    }

    fn channel_stats(img: &[f32]) -> ([f64; 3], [[f64; 3]; 3]) {
        let n = (img.len() / 3) as f64;
        let mean: [f64; 3] = std::array::from_fn(|c| {
            img.iter()
                .skip(c)
                .step_by(3)
                .map(|&v| v as f64)
                .sum::<f64>()
                / n
        });
        let cov: [[f64; 3]; 3] = std::array::from_fn(|a| {
            std::array::from_fn(|b| {
                img.chunks_exact(3)
                    .map(|p| (p[a] as f64 - mean[a]) * (p[b] as f64 - mean[b]))
                    .sum::<f64>()
                    / n
            })
        });
        let std: [f64; 3] = std::array::from_fn(|c| cov[c][c].sqrt());
        (
            std,
            std::array::from_fn(|a| std::array::from_fn(|b| cov[a][b] / (std[a] * std[b]))),
        )
    }

    /// Luma grain changes how the dye layers' grain lines up, not how strong
    /// each layer's grain is (measured on the density planes; the scanned
    /// RGB mixes layers through the dyes' overlapping spectra).
    #[test]
    fn luma_grain_keeps_the_strength_and_couples_the_layers() {
        let (w, h) = (256, 256);
        let mut grain = plan(&look()).grain.expect("grain");
        let mut stats = Vec::new();
        for luma in [0.0, 1.0] {
            grain.luma = luma;
            let mut planes: Vec<Vec<f32>> =
                [0.6f32, 0.8, 0.7].iter().map(|&d| vec![d; w * h]).collect();
            let opts = RenderOptions {
                pixel_pitch_um: 6.0,
                seed: 11,
            };
            grain.apply(&mut planes, (w, h), (0, 0), &opts, &[]);
            let interleaved: Vec<f32> = (0..w * h)
                .flat_map(|i| [planes[0][i], planes[1][i], planes[2][i]])
                .collect();
            stats.push(channel_stats(&interleaved));
        }
        let ((s0, r0), (s1, r1)) = (stats[0], stats[1]);
        println!(
            "luma 0 -> 1: std ratio {:.3?}, layer correlation {:.3?} -> {:.3?}",
            [0, 1, 2].map(|c| s1[c] / s0[c]),
            [r0[0][1], r0[0][2], r0[1][2]],
            [r1[0][1], r1[0][2], r1[1][2]]
        );
        for c in 0..3 {
            assert!(
                (s1[c] / s0[c] - 1.0).abs() < 0.05,
                "channel {c}: std {} vs {}",
                s1[c],
                s0[c]
            );
        }
        let (c0, c1) = (
            (r0[0][1] + r0[0][2] + r0[1][2]) / 3.0,
            (r1[0][1] + r1[0][2] + r1[1][2]) / 3.0,
        );
        assert!(
            c0.abs() < 0.05 && c1 > 0.8,
            "correlation {c0:.3} -> {c1:.3}"
        );
    }

    #[test]
    fn plan_refuses_curves_that_do_not_match_the_channels() {
        let mut look = look();
        let d = &mut look.film.channel_density;
        *d = Matrix {
            rows: d.rows,
            cols: 1,
            data: d.col(0),
        };
        let table = SpectralTable::load(&flat_npy(), DESCRIPTOR.as_bytes()).unwrap();
        assert!(look.plan(&table, &EnlargerFilters::default()).is_err());
    }

    #[test]
    fn refuses_bad_inputs() {
        let p = plan(&look());
        let opts = RenderOptions {
            pixel_pitch_um: 5.0,
            seed: 0,
        };
        assert!(p.render(&[0.0; 5], 1, 2, &opts).is_err());
        assert!(
            p.render(
                &[0.0; 6],
                1,
                2,
                &RenderOptions {
                    pixel_pitch_um: 0.0,
                    seed: 0
                }
            )
            .is_err()
        );
        assert!(p.render_in_bands(&[0.0; 6], 1, 2, &opts, 0).is_err());
        let r = Region {
            x: 1,
            y: 0,
            width: 1,
            height: 1,
        };
        assert!(p.render_region(&[0.0; 6], 1, 2, r, &opts).is_err());
    }
}
