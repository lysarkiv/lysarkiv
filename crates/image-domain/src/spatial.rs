//! The spatial stage's default detail (process 6, #55): light luminance
//! sharpening and edge-aware, ISO-scaled chroma noise reduction.
//!
//! Both operators are defined in developed-frame pixels by a
//! [`SpatialLook`] and evaluated on one pyramid level by a [`SpatialKernel`]
//! resampled to that level's scale, so a 1:1 tile, a 1:2 tile and a binned
//! draft plane show the same look at their own density. The kernel reaches
//! at most [`MAX_KERNEL_RADIUS`] level pixels in each axis; callers keep
//! that much context around every pixel they keep.
//!
//! The evaluation is two separable passes, mirrored operation for operation
//! by `viewport-renderer`'s `spatial.wgsl`:
//!
//! 1. Along rows: a joint (cross) bilateral average of the chroma
//!    `d = rgb − Y` (`Y` the BT.709 luminance), with a Gaussian spatial
//!    weight and a range weight on the difference of `log2(Y + floor)`, so
//!    colour does not bleed across luminance edges; and a Gaussian average of
//!    the sharpening signal `ℓ = log2(Y + floor)`.
//! 2. Along columns, on the row pass's output, with the range weights taken
//!    from the original luminance again. The chroma average replaces `d`;
//!    `D = ℓ − blur(ℓ)` is the detail in stops, soft-thresholded (noise) and
//!    limited (halos), and the pixel is scaled by `2^(amount · D')`.
//!
//! Luminance is not changed by the chroma average (each `d` has zero
//! luminance, and so has their weighted mean), and sharpening scales whole
//! pixels, so hue is kept. Taps outside the plane are dropped and the
//! weights renormalised.

use crate::{LUMINANCE, ProcessVersion};

/// The furthest a [`SpatialKernel`] reaches, in level pixels per axis.
pub const MAX_KERNEL_RADIUS: u32 = 12;
/// Tap slots per kernel (radius 0..=12, padded to whole `vec4`s).
pub const KERNEL_TAPS: usize = 16;
/// `f32` values in [`SpatialKernel::uniform`].
pub const SPATIAL_UNIFORM_LEN: usize = 2 * KERNEL_TAPS + 8;

/// Luminance sharpening (unsharp masking in log luminance).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sharpening {
    /// Detail gain: `D` stops of local contrast become `amount · D` more.
    pub amount: f32,
    /// Gaussian blur radius (standard deviation) in developed pixels.
    pub sigma: f32,
    /// Detail below this many stops is treated as noise and left alone.
    pub threshold: f32,
    /// The largest detail (stops, after the threshold) that is amplified, so
    /// strong edges do not ring.
    pub limit: f32,
    /// Scene-linear floor added before the logarithm, which keeps deep
    /// shadows (and their noise) from being sharpened.
    pub floor: f32,
}

/// Edge-aware chroma noise reduction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChromaNoiseReduction {
    /// Gaussian radius (standard deviation) in developed pixels at
    /// [`Self::BASE_ISO`] and below.
    pub sigma: f32,
    /// Added to the radius per doubling of ISO above [`Self::BASE_ISO`].
    pub sigma_per_stop: f32,
    /// The largest radius, in developed pixels.
    pub max_sigma: f32,
    /// Range standard deviation in stops of luminance.
    pub range: f32,
    /// Scene-linear floor added before the logarithm of the range weight.
    pub floor: f32,
}

impl ChromaNoiseReduction {
    pub const BASE_ISO: u32 = 100;

    /// The radius for a capture `iso` (`None`: unknown, treated as base).
    pub fn sigma_for(&self, iso: Option<u32>) -> f32 {
        let stops = iso.map_or(0.0, |iso| {
            (iso.max(1) as f32 / Self::BASE_ISO as f32).log2().max(0.0)
        });
        (self.sigma + self.sigma_per_stop * stops).clamp(0.0, self.max_sigma)
    }
}

/// What a process's spatial stage does, in developed-frame units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpatialLook {
    pub sharpening: Sharpening,
    pub chroma: ChromaNoiseReduction,
}

impl SpatialLook {
    /// Process 6's default detail.
    pub const BASE_V6: Self = Self {
        sharpening: Sharpening {
            amount: 1.2,
            sigma: 0.9,
            threshold: 0.03,
            limit: 0.3,
            floor: 0.025,
        },
        chroma: ChromaNoiseReduction {
            sigma: 1.0,
            sigma_per_stop: 0.75,
            max_sigma: 4.0,
            range: 0.35,
            floor: 0.01,
        },
    };

    /// The spatial stage a process applies; processes 1 to 5 have none.
    #[deny(clippy::wildcard_enum_match_arm)]
    pub const fn for_process(process: ProcessVersion) -> Option<Self> {
        match process {
            ProcessVersion::V1
            | ProcessVersion::V2
            | ProcessVersion::V3
            | ProcessVersion::V4
            | ProcessVersion::V5 => None,
            ProcessVersion::V6 => Some(Self::BASE_V6),
        }
    }

    /// The exact bits that identify the look (stage keys).
    pub fn key_bits(&self) -> [u32; 10] {
        let s = self.sharpening;
        let c = self.chroma;
        [
            s.amount,
            s.sigma,
            s.threshold,
            s.limit,
            s.floor,
            c.sigma,
            c.sigma_per_stop,
            c.max_sigma,
            c.range,
            c.floor,
        ]
        .map(f32::to_bits)
    }

    /// The kernel for one level: `level_scale` level pixels per developed
    /// pixel (1 at 1:1, 0.5 at 1:2, `1/k` for a `k`-binned plane), for a
    /// capture at `iso`.
    pub fn kernel(&self, iso: Option<u32>, level_scale: f64) -> SpatialKernel {
        let scale = level_scale.max(0.0);
        let (chroma_taps, chroma_radius) =
            gaussian_taps(f64::from(self.chroma.sigma_for(iso)) * scale);
        let (sharpen_taps, sharpen_radius) =
            gaussian_taps(f64::from(self.sharpening.sigma) * scale);
        let range = f64::from(self.chroma.range).max(1e-3);
        SpatialKernel {
            chroma_taps,
            chroma_radius,
            sharpen_taps,
            sharpen_radius,
            range_scale: (0.5 / (range * range)) as f32,
            chroma_floor: self.chroma.floor,
            sharpen_floor: self.sharpening.floor,
            amount: self.sharpening.amount,
            threshold: self.sharpening.threshold,
            limit: self.sharpening.limit,
        }
    }
}

/// Symmetric taps `w[0..=radius]` of a sampled Gaussian whose discrete
/// variance equals `sigma²` (in level pixels), normalised so the full
/// kernel `w[|t|]` sums to one. A plain sampled Gaussian loses variance
/// below about one pixel and leaves a 1/k-scaled kernel with no effect at
/// all; matching the variance keeps a level's response equal to the
/// developed-frame kernel's to second order, down to the coarsest plane.
pub fn gaussian_taps(sigma: f64) -> ([f32; KERNEL_TAPS], u32) {
    let mut identity = [0.0; KERNEL_TAPS];
    identity[0] = 1.0;
    if !sigma.is_finite() || sigma <= 1e-4 {
        return (identity, 0);
    }
    let target = sigma * sigma;
    let sampled = |s: f64| -> (Vec<f64>, f64) {
        let radius = ((3.0 * s).ceil() as u32).clamp(1, MAX_KERNEL_RADIUS);
        let weights: Vec<f64> = (0..=radius)
            .map(|t| (-f64::from(t * t) / (2.0 * s * s)).exp())
            .collect();
        let sum = weights[0] + 2.0 * weights[1..].iter().sum::<f64>();
        let variance = 2.0
            * weights
                .iter()
                .enumerate()
                .map(|(t, w)| (t * t) as f64 * w)
                .sum::<f64>()
            / sum;
        (weights.iter().map(|w| w / sum).collect(), variance)
    };
    let (mut low, mut high) = (0.0_f64, (2.0 * sigma).max(1.0));
    for _ in 0..60 {
        let middle = 0.5 * (low + high);
        if sampled(middle).1 < target {
            low = middle;
        } else {
            high = middle;
        }
    }
    let (weights, _) = sampled(0.5 * (low + high));
    let mut taps = [0.0; KERNEL_TAPS];
    // Trailing taps that round to nothing do not widen the reach.
    let mut radius = 0;
    for (t, weight) in weights.iter().enumerate() {
        taps[t] = *weight as f32;
        if taps[t] > 0.0 {
            radius = t as u32;
        }
    }
    (taps, radius)
}

/// A [`SpatialLook`] resampled to one level, ready to evaluate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpatialKernel {
    pub chroma_taps: [f32; KERNEL_TAPS],
    pub chroma_radius: u32,
    pub sharpen_taps: [f32; KERNEL_TAPS],
    pub sharpen_radius: u32,
    /// `1 / (2 · range²)`.
    pub range_scale: f32,
    pub chroma_floor: f32,
    pub sharpen_floor: f32,
    pub amount: f32,
    pub threshold: f32,
    pub limit: f32,
}

/// One plane row after [`SpatialKernel::row`], the first pass.
#[derive(Clone, Debug)]
pub struct SpatialRow {
    prepared: Vec<Prepared>,
    /// Per pixel: the chroma average along the row, then the sharpening
    /// blur of `log2(Y + floor)`.
    rows: Vec<[f32; 4]>,
}

#[derive(Clone, Copy, Debug)]
struct Prepared {
    luma: f32,
    chroma_log: f32,
    sharpen_log: f32,
}

impl SpatialKernel {
    /// Level pixels the kernel reads beyond each output pixel, per axis.
    pub const fn reach(&self) -> u32 {
        if self.chroma_radius > self.sharpen_radius {
            self.chroma_radius
        } else {
            self.sharpen_radius
        }
    }

    /// The shader's uniform: chroma taps, sharpening taps, then
    /// `[range_scale, chroma_floor, sharpen_floor, amount]` and
    /// `[threshold, limit, chroma_radius, sharpen_radius]`.
    pub fn uniform(&self) -> [f32; SPATIAL_UNIFORM_LEN] {
        let mut values = [0.0; SPATIAL_UNIFORM_LEN];
        values[..KERNEL_TAPS].copy_from_slice(&self.chroma_taps);
        values[KERNEL_TAPS..2 * KERNEL_TAPS].copy_from_slice(&self.sharpen_taps);
        values[2 * KERNEL_TAPS..].copy_from_slice(&[
            self.range_scale,
            self.chroma_floor,
            self.sharpen_floor,
            self.amount,
            self.threshold,
            self.limit,
            self.chroma_radius as f32,
            self.sharpen_radius as f32,
        ]);
        values
    }

    fn prepare(&self, rgb: [f32; 3]) -> Prepared {
        let luma = rgb[0] * LUMINANCE[0] + rgb[1] * LUMINANCE[1] + rgb[2] * LUMINANCE[2];
        let positive = luma.max(0.0);
        Prepared {
            luma,
            chroma_log: (positive + self.chroma_floor).log2(),
            sharpen_log: (positive + self.sharpen_floor).log2(),
        }
    }

    /// The CPU reference: evaluates the kernel over a whole
    /// `width × height` plane of scene-linear RGB (row-major). Rows are
    /// split over the available threads; the result does not depend on how.
    pub fn apply(&self, width: usize, height: usize, pixels: &[[f32; 3]]) -> Vec<[f32; 3]> {
        assert_eq!(pixels.len(), width * height, "plane size");
        if pixels.is_empty() {
            return Vec::new();
        }
        let rows = par_map(height, |y| self.row(pixels[y * width..][..width].to_vec()));
        let reach = self.reach() as usize;
        par_map(height, |y| {
            let first = y.saturating_sub(reach);
            let window: Vec<&SpatialRow> =
                rows[first..(y + reach + 1).min(height)].iter().collect();
            self.finish_row(&window, y - first)
        })
        .concat()
    }

    /// The first (row) pass over one plane row of scene-linear RGB. Rows
    /// are independent; [`Self::finish_row`] combines them.
    pub fn row(&self, pixels: Vec<[f32; 3]>) -> SpatialRow {
        let prepared: Vec<Prepared> = pixels.iter().map(|rgb| self.prepare(*rgb)).collect();
        let width = pixels.len() as isize;
        let reach = self.reach() as isize;
        let (chroma_radius, sharpen_radius) =
            (self.chroma_radius as isize, self.sharpen_radius as isize);
        let rows = (0..pixels.len())
            .map(|x| {
                let centre = prepared[x];
                let (mut weight_sum, mut chroma) = (0.0_f32, [0.0_f32; 3]);
                let (mut tap_sum, mut detail) = (0.0_f32, 0.0_f32);
                for t in -reach..=reach {
                    let q = x as isize + t;
                    if q < 0 || q >= width {
                        continue;
                    }
                    let (rgb, other) = (pixels[q as usize], prepared[q as usize]);
                    let distance = t.unsigned_abs();
                    if t.abs() <= chroma_radius {
                        let difference = other.chroma_log - centre.chroma_log;
                        let weight = self.chroma_taps[distance]
                            * (-(difference * difference) * self.range_scale).exp();
                        weight_sum += weight;
                        for channel in 0..3 {
                            chroma[channel] += weight * (rgb[channel] - other.luma);
                        }
                    }
                    if t.abs() <= sharpen_radius {
                        let tap = self.sharpen_taps[distance];
                        tap_sum += tap;
                        detail += tap * other.sharpen_log;
                    }
                }
                [
                    chroma[0] / weight_sum,
                    chroma[1] / weight_sum,
                    chroma[2] / weight_sum,
                    detail / tap_sum,
                ]
            })
            .collect();
        SpatialRow { prepared, rows }
    }

    /// The second (column) pass for one output row. `window` holds, in
    /// order, every plane row within [`Self::reach`] of it (fewer at the
    /// plane's top and bottom edges), and `centre` is the output row's
    /// index in `window`. Rows outside the window count as outside the
    /// plane.
    pub fn finish_row(&self, window: &[&SpatialRow], centre: usize) -> Vec<[f32; 3]> {
        let reach = self.reach() as isize;
        let (chroma_radius, sharpen_radius) =
            (self.chroma_radius as isize, self.sharpen_radius as isize);
        let middle = window[centre];
        (0..middle.rows.len())
            .map(|x| {
                let pixel = middle.prepared[x];
                let (mut weight_sum, mut chroma) = (0.0_f32, [0.0_f32; 3]);
                let (mut tap_sum, mut blurred) = (0.0_f32, 0.0_f32);
                for t in -reach..=reach {
                    let q = centre as isize + t;
                    if q < 0 || q >= window.len() as isize {
                        continue;
                    }
                    let other = window[q as usize];
                    let (row, prepared) = (other.rows[x], other.prepared[x]);
                    let distance = t.unsigned_abs();
                    if t.abs() <= chroma_radius {
                        let difference = prepared.chroma_log - pixel.chroma_log;
                        let weight = self.chroma_taps[distance]
                            * (-(difference * difference) * self.range_scale).exp();
                        weight_sum += weight;
                        for channel in 0..3 {
                            chroma[channel] += weight * row[channel];
                        }
                    }
                    if t.abs() <= sharpen_radius {
                        let tap = self.sharpen_taps[distance];
                        tap_sum += tap;
                        blurred += tap * row[3];
                    }
                }
                let gain = self.gain(pixel.sharpen_log - blurred / tap_sum);
                chroma.map(|sum| (pixel.luma + sum / weight_sum) * gain)
            })
            .collect()
    }

    /// `2^(amount · D')` for detail `D` in stops.
    fn gain(&self, detail: f32) -> f32 {
        let magnitude = (detail.abs() - self.threshold).clamp(0.0, self.limit);
        let signed = if detail < 0.0 { -magnitude } else { magnitude };
        (self.amount * signed).exp2()
    }
}

/// `(0..count).map(item)` split over the available threads, in order.
fn par_map<T: Send>(count: usize, item: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(count.div_ceil(64))
        .max(1);
    let per_thread = count.div_ceil(threads);
    std::thread::scope(|scope| {
        let item = &item;
        let handles: Vec<_> = (0..threads)
            .map(|thread| {
                scope.spawn(move || {
                    (thread * per_thread..((thread + 1) * per_thread).min(count))
                        .map(item)
                        .collect::<Vec<T>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().expect("spatial worker"))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variance(taps: &[f32; KERNEL_TAPS], radius: u32) -> f64 {
        (1..=radius as usize)
            .map(|t| 2.0 * (t * t) as f64 * f64::from(taps[t]))
            .sum()
    }

    fn sum(taps: &[f32; KERNEL_TAPS], radius: u32) -> f64 {
        f64::from(taps[0])
            + 2.0
                * (1..=radius as usize)
                    .map(|t| f64::from(taps[t]))
                    .sum::<f64>()
    }

    #[test]
    fn only_process_six_has_a_spatial_stage() {
        for process in ProcessVersion::ALL {
            assert_eq!(
                SpatialLook::for_process(process).is_some(),
                process >= ProcessVersion::V6,
                "{process}"
            );
        }
    }

    #[test]
    fn taps_match_the_requested_variance_at_every_scale() {
        for sigma in [0.05, 0.2, 0.25, 0.45, 0.5, 0.9, 1.0, 1.7, 3.0, 4.0] {
            let (taps, radius) = gaussian_taps(sigma);
            assert!(radius <= MAX_KERNEL_RADIUS);
            assert!((sum(&taps, radius) - 1.0).abs() < 1e-6, "{sigma}");
            let error = (variance(&taps, radius) - sigma * sigma).abs();
            assert!(error < 1e-4 * (1.0 + sigma * sigma), "{sigma}: {error}");
        }
        assert_eq!(gaussian_taps(0.0).1, 0);
        // Variance-matched taps grow continuously from the identity.
        let small = gaussian_taps(0.1).0;
        assert!(small[0] > 0.98 && small[1] > 0.0);
    }

    #[test]
    fn chroma_radius_grows_with_iso_within_the_halo() {
        let chroma = SpatialLook::BASE_V6.chroma;
        assert_eq!(chroma.sigma_for(None), chroma.sigma);
        assert_eq!(chroma.sigma_for(Some(50)), chroma.sigma);
        assert!(chroma.sigma_for(Some(400)) > chroma.sigma_for(Some(200)));
        assert_eq!(chroma.sigma_for(Some(102_400)), chroma.max_sigma);
        let kernel = SpatialLook::BASE_V6.kernel(Some(102_400), 1.0);
        assert!(kernel.reach() <= MAX_KERNEL_RADIUS);
        let half = SpatialLook::BASE_V6.kernel(Some(400), 0.5);
        let full = SpatialLook::BASE_V6.kernel(Some(400), 1.0);
        assert!(half.reach() < full.reach());
    }

    fn plane(width: usize, height: usize, f: impl Fn(usize, usize) -> [f32; 3]) -> Vec<[f32; 3]> {
        (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .map(|(x, y)| f(x, y))
            .collect()
    }

    #[test]
    fn flat_planes_are_unchanged() {
        let kernel = SpatialLook::BASE_V6.kernel(Some(800), 1.0);
        let input = plane(40, 30, |_, _| [0.4, 0.2, 0.1]);
        for (a, b) in kernel.apply(40, 30, &input).iter().zip(&input) {
            for channel in 0..3 {
                assert!((a[channel] - b[channel]).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn chroma_noise_is_smoothed_without_changing_luminance() {
        let kernel = SpatialLook::BASE_V6.kernel(Some(1600), 1.0);
        // Grey with alternating red/cyan speckle of equal luminance.
        let input = plane(48, 48, |x, y| {
            let s = if (x * 7 + y * 13) % 5 < 2 {
                0.03
            } else {
                -0.02
            };
            [0.2 + s, 0.2 - s * LUMINANCE[0] / LUMINANCE[1], 0.2]
        });
        let output = kernel.apply(48, 48, &input);
        let spread = |p: &[[f32; 3]]| -> f32 {
            p.iter().map(|c| (c[0] - c[1]).abs()).sum::<f32>() / p.len() as f32
        };
        assert!(spread(&output) < 0.25 * spread(&input));
        for (a, b) in output.iter().zip(&input) {
            let luma =
                |c: &[f32; 3]| c[0] * LUMINANCE[0] + c[1] * LUMINANCE[1] + c[2] * LUMINANCE[2];
            assert!((luma(a) - luma(b)).abs() < 2e-3 * luma(b).max(1e-3) + 1e-5);
        }
    }

    #[test]
    fn colour_stays_on_its_side_of_a_luminance_edge() {
        let kernel = SpatialLook::BASE_V6.kernel(Some(1600), 1.0);
        // Dark saturated blue left, bright neutral right.
        let input = plane(40, 8, |x, _| {
            if x < 20 {
                [0.01, 0.015, 0.12]
            } else {
                [0.5, 0.5, 0.5]
            }
        });
        let output = kernel.apply(40, 8, &input);
        let bright = output[4 * 40 + 21];
        assert!(
            (bright[2] - bright[0]).abs() < 0.01 * bright[0],
            "{bright:?}"
        );
        let dark = output[4 * 40 + 18];
        assert!(dark[2] > 4.0 * dark[0], "{dark:?}");
    }

    #[test]
    fn sharpening_raises_edge_contrast_by_a_bounded_amount() {
        let kernel = SpatialLook::BASE_V6.kernel(Some(100), 1.0);
        let input = plane(32, 4, |x, _| if x < 16 { [0.1; 3] } else { [0.4; 3] });
        let output = kernel.apply(32, 4, &input);
        let (dark, bright) = (output[2 * 32 + 15][1], output[2 * 32 + 16][1]);
        assert!(dark < 0.1 && bright > 0.4, "{dark} {bright}");
        let ratio = (bright / dark).log2() - 2.0;
        assert!(ratio > 0.1, "{ratio}");
        let bound = 2.0 * kernel.amount * kernel.limit + 1e-3;
        assert!(ratio <= bound, "{ratio} > {bound}");
        // Far from the edge, nothing changes.
        assert!((output[2 * 32 + 2][1] - 0.1).abs() < 1e-6);
    }

    #[test]
    fn results_do_not_depend_on_the_thread_split_and_stay_within_reach() {
        let kernel = SpatialLook::BASE_V6.kernel(Some(640), 1.0);
        let reach = kernel.reach() as usize;
        let input = plane(90, 70, |x, y| {
            let n = ((x * 2_654_435_761 + y * 40_503) % 997) as f32 / 997.0;
            [
                0.05 + 0.3 * n,
                0.1 + 0.05 * (x as f32).sin().abs(),
                0.08 + 0.1 * n * n,
            ]
        });
        let whole = kernel.apply(90, 70, &input);
        // A window keeps the interior that is at least `reach` from its cut.
        let (x0, y0, w, h) = (20, 15, 50, 40);
        let window: Vec<[f32; 3]> = (y0..y0 + h)
            .flat_map(|y| (x0..x0 + w).map(move |x| (x, y)))
            .map(|(x, y)| input[y * 90 + x])
            .collect();
        let part = kernel.apply(w, h, &window);
        for y in reach..h - reach {
            for x in reach..w - reach {
                assert_eq!(part[y * w + x], whole[(y + y0) * 90 + x + x0], "{x},{y}");
            }
        }
    }
}
