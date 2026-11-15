//! X-Trans demosaic selection and the project-owned residual demosaic.
//!
//! [`XTransDemosaic::NearestShell`] averages the nearest same-colour
//! neighbours (process 1 and 2). [`XTransDemosaic::ResidualInterpolation`]
//! (process 3 and later) is a clean-room design from published principles,
//! recorded with its references in `docs/legal/technology-register.md`:
//!
//! 1. **Green at red and blue sites** is a weighted blend of linear estimates
//!    along four directions (horizontal, vertical and both diagonals) between
//!    the nearest green on each side, which X-Trans always has within two
//!    samples on at least one side. A direction is weighted by the inverse
//!    square of the mean absolute green-to-green difference along it in a
//!    5x5 window, so interpolation follows edges instead of crossing them
//!    (directional, gradient-weighted interpolation; Hirakawa and Parks 2005,
//!    Gunturk et al. 2005, Lukac and Plataniotis 2005).
//! 2. **Red and blue** use residual interpolation (Kiku et al. 2013, 2016): a
//!    guided filter (He et al. 2013) fitted to the sparse samples of the
//!    channel, guided by the green plane, gives a tentative estimate; its
//!    residual at the channel's own samples is interpolated from the nearest
//!    shell of those samples and added back.
//! 3. **Green is refined** once (successive approximation; Li 2005): at red
//!    and blue sites, green is the measured sample minus the directional
//!    interpolation of the channel-minus-green difference at the neighbouring
//!    green sites, with the weights of step 1. Red and blue are then
//!    interpolated again with the refined green as guide.
//!
//! Every measured sample keeps its value. Every step reads a fixed
//! neighbourhood in a fixed order and treats samples outside the buffer as
//! absent, so a pixel depends only on the samples within
//! [`DEPENDENCY_RADIUS`] of it (clipped to the interpolation rectangle). A
//! region developed from itself plus [`XTRANS_RESIDUAL_DEMOSAIC_MARGIN`] is
//! therefore bit-identical to the same pixels of the whole frame, which is
//! itself developed tile by tile through the same function.

use std::num::NonZeroUsize;
use std::sync::Mutex;

use image_domain::ProcessVersion;

use crate::developer::WorkingCalibration;
use crate::mosaic::{CfaMosaic, SensorRect};

/// Mosaic samples read beyond an X-Trans region on each side (where the
/// interpolation rectangle allows) by [`XTransDemosaic::ResidualInterpolation`].
/// Its dependency radius is 19; 24 is four whole CFA periods.
pub const XTRANS_RESIDUAL_DEMOSAIC_MARGIN: u32 = 24;

/// How X-Trans mosaics are interpolated to RGB.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum XTransDemosaic {
    /// Each missing channel is the mean of the nearest shell of same-colour
    /// samples (search radius 3). The demosaic of [`ProcessVersion::V1`] and
    /// [`ProcessVersion::V2`].
    NearestShell,
    /// Edge-directed green with residual-interpolated red and blue and one
    /// green refinement (see the module documentation). The demosaic of
    /// [`ProcessVersion::V3`] and later.
    #[default]
    ResidualInterpolation,
}

impl XTransDemosaic {
    /// The demosaic of [`ProcessVersion::LATEST`].
    pub const LATEST: Self = Self::for_process(ProcessVersion::LATEST);

    /// The X-Trans demosaic a photo's process version develops with.
    #[deny(clippy::wildcard_enum_match_arm)]
    pub const fn for_process(process: ProcessVersion) -> Self {
        match process {
            ProcessVersion::V1 | ProcessVersion::V2 => Self::NearestShell,
            ProcessVersion::V3 | ProcessVersion::V4 | ProcessVersion::V5 | ProcessVersion::V6 => {
                Self::ResidualInterpolation
            }
        }
    }

    /// Mosaic samples a region develop reads beyond the region on each side.
    pub const fn margin(self) -> u32 {
        match self {
            Self::NearestShell => crate::region::XTRANS_DEMOSAIC_MARGIN,
            Self::ResidualInterpolation => XTRANS_RESIDUAL_DEMOSAIC_MARGIN,
        }
    }
}

/// The farthest sample, in Chebyshev distance, that can change an output
/// pixel: gradients 3, first green 3, first red/blue 10 (guided-filter
/// statistics 2, coefficient smoothing 2, residual shells 3), refined green
/// 12, final red/blue 19.
pub(crate) const DEPENDENCY_RADIUS: usize = 19;
const _: () = assert!(XTRANS_RESIDUAL_DEMOSAIC_MARGIN as usize >= DEPENDENCY_RADIUS);

const GREEN: u8 = 1;
/// `(dy, dx)` of the horizontal, vertical, diagonal and anti-diagonal
/// directions.
const DIRECTIONS: [(isize, isize); 4] = [(0, 1), (1, 0), (1, 1), (1, -1)];
/// Nearest greens farther than this along a direction are not used.
const MAX_GREEN_STEP: usize = 2;
/// The radius of the gradient, guided-filter statistics and coefficient
/// smoothing windows.
const BOX_RADIUS: usize = 2;
/// Regularises the inverse-square gradient weights, in scaled sample units.
const GRADIENT_EPSILON: f32 = 1e-4;
/// Guided-filter regularisation, in squared scaled sample units.
const GUIDED_EPSILON: f64 = 3e-7;
const SHELL_RADII: isize = 3;

/// Output rows each worker develops at a time, and output columns per tile.
const BAND_ROWS: usize = 256;
const TILE_COLUMNS: usize = 512;
const MAX_WORKERS: usize = 8;

/// Develops `output` with [`XTransDemosaic::ResidualInterpolation`] and
/// `calibration`, reading only samples inside `frame` (the interpolation
/// rectangle). Both rectangles are in sensor coordinates, and `output` must
/// lie inside `frame`.
///
/// `output` is split into bands of rows that worker threads develop tile by
/// tile; each tile reads itself plus [`XTRANS_RESIDUAL_DEMOSAIC_MARGIN`]
/// clipped to `frame`, so the result does not depend on the split.
pub(crate) fn develop_residual(
    mosaic: &CfaMosaic<'_>,
    frame: SensorRect,
    output: SensorRect,
    calibration: &WorkingCalibration,
) -> Vec<[f32; 3]> {
    let mut developed = vec![[0.0; 3]; output.width * output.height];
    let bands = developed.chunks_mut(BAND_ROWS * output.width).enumerate();
    let band_count = output.height.div_ceil(BAND_ROWS);
    let workers = std::thread::available_parallelism()
        .map_or(1, NonZeroUsize::get)
        .min(MAX_WORKERS)
        .min(band_count);
    let develop_band = |index: usize, band: &mut [[f32; 3]]| {
        let y = output.y + index * BAND_ROWS;
        let height = band.len() / output.width;
        let mut x = output.x;
        while x < output.x + output.width {
            let tile = SensorRect {
                x,
                y,
                width: TILE_COLUMNS.min(output.x + output.width - x),
                height,
            };
            develop_tile(mosaic, frame, tile, calibration, |row, pixels| {
                let start = row * output.width + (tile.x - output.x);
                band[start..start + pixels.len()].copy_from_slice(pixels);
            });
            x += tile.width;
        }
    };
    if workers <= 1 {
        for (index, band) in bands {
            develop_band(index, band);
        }
    } else {
        let queue = Mutex::new(bands);
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    loop {
                        let next = queue
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .next();
                        let Some((index, band)) = next else {
                            break;
                        };
                        develop_band(index, band);
                    }
                });
            }
        });
    }
    developed
}

/// Develops one tile and hands each of its rows (tile-relative row index and
/// calibrated pixels) to `emit`.
fn develop_tile(
    mosaic: &CfaMosaic<'_>,
    frame: SensorRect,
    tile: SensorRect,
    calibration: &WorkingCalibration,
    mut emit: impl FnMut(usize, &[[f32; 3]]),
) {
    let input = crate::region::expand_within(tile, XTRANS_RESIDUAL_DEMOSAIC_MARGIN as usize, frame);
    let mut samples = Vec::with_capacity(input.width * input.height);
    for y in input.y..input.y + input.height {
        samples.extend((input.x..input.x + input.width).map(|x| mosaic.scaled(x, y)));
    }
    let pattern: [[u8; 6]; 6] = std::array::from_fn(|y| {
        std::array::from_fn(|x| mosaic.color_at(input.x + x, input.y + y) as u8)
    });
    let rgb = demosaic(&samples, input.width, input.height, &pattern);
    let mut row = Vec::with_capacity(tile.width);
    for y in 0..tile.height {
        let start = (tile.y - input.y + y) * input.width + (tile.x - input.x);
        row.clear();
        row.extend(
            rgb[start..start + tile.width]
                .iter()
                .map(|&pixel| calibration.apply(pixel)),
        );
        emit(y, &row);
    }
}

/// The CFA geometry of one buffer: per-pixel colours and, per 6x6 phase, the
/// green steps along each direction and the nearest-shell offsets of each
/// colour.
struct Layout {
    width: usize,
    height: usize,
    colors: Vec<u8>,
    /// `[phase][direction]`: steps to the nearest green on the positive and
    /// negative side, or `None` if either is farther than [`MAX_GREEN_STEP`].
    green_steps: [[Option<GreenSteps>; 4]; 36],
    /// `[phase][colour]`: same-colour neighbours by radius 1..=3, then row,
    /// then column.
    shells: Vec<[Vec<Neighbour>; 3]>,
}

#[derive(Clone, Copy)]
struct GreenSteps {
    forward: usize,
    backward: usize,
    /// Buffer index offsets of the forward and backward green.
    forward_delta: isize,
    backward_delta: isize,
}

#[derive(Clone, Copy)]
struct Neighbour {
    dy: isize,
    dx: isize,
    radius: isize,
    /// Buffer index offset.
    delta: isize,
}

/// The farthest any per-pixel neighbour read reaches (the outer shell).
const REACH: usize = SHELL_RADII as usize;

impl Layout {
    fn new(width: usize, height: usize, pattern: &[[u8; 6]; 6]) -> Self {
        let color =
            |y: isize, x: isize| pattern[y.rem_euclid(6) as usize][x.rem_euclid(6) as usize];
        let colors = (0..height)
            .flat_map(|y| (0..width).map(move |x| pattern[y % 6][x % 6]))
            .collect();
        let green_steps = std::array::from_fn(|phase| {
            let (py, px) = ((phase / 6) as isize, (phase % 6) as isize);
            std::array::from_fn(|direction| {
                let (dy, dx) = DIRECTIONS[direction];
                let step = |sign: isize| {
                    (1..=6).find(|&r| color(py + sign * r * dy, px + sign * r * dx) == GREEN)
                };
                match (step(1), step(-1)) {
                    (Some(a), Some(b))
                        if a as usize <= MAX_GREEN_STEP && b as usize <= MAX_GREEN_STEP =>
                    {
                        Some(GreenSteps {
                            forward: a as usize,
                            backward: b as usize,
                            forward_delta: a * (dy * width as isize + dx),
                            backward_delta: -b * (dy * width as isize + dx),
                        })
                    }
                    _ => None,
                }
            })
        });
        let shells = (0..36)
            .map(|phase| {
                let (py, px) = ((phase / 6) as isize, (phase % 6) as isize);
                std::array::from_fn(|channel| {
                    let mut offsets = Vec::new();
                    for radius in 1..=SHELL_RADII {
                        for dy in -radius..=radius {
                            for dx in -radius..=radius {
                                if dx.abs().max(dy.abs()) == radius
                                    && usize::from(color(py + dy, px + dx)) == channel
                                {
                                    offsets.push(Neighbour {
                                        dy,
                                        dx,
                                        radius,
                                        delta: dy * width as isize + dx,
                                    });
                                }
                            }
                        }
                    }
                    offsets
                })
            })
            .collect();
        Self {
            width,
            height,
            colors,
            green_steps,
            shells,
        }
    }

    #[inline]
    fn phase(&self, x: usize, y: usize) -> usize {
        (y % 6) * 6 + x % 6
    }

    /// Whether every neighbour read of `(x, y)` is inside the buffer.
    #[inline]
    fn interior(&self, x: usize, y: usize) -> bool {
        x >= REACH && y >= REACH && x + REACH < self.width && y + REACH < self.height
    }

    #[inline]
    fn offset(&self, x: usize, y: usize, dy: isize, dx: isize) -> Option<usize> {
        let x = x.checked_add_signed(dx).filter(|&x| x < self.width)?;
        let y = y.checked_add_signed(dy).filter(|&y| y < self.height)?;
        Some(y * self.width + x)
    }

    /// The mean of `values` over the nearest non-empty shell of `channel`
    /// sites around `(x, y)`, if any lies within radius 3.
    fn shell_mean(&self, values: &[f32], x: usize, y: usize, channel: u8) -> Option<f32> {
        let interior = self.interior(x, y);
        let index = y * self.width + x;
        let mut radius = 0;
        let mut sum = 0.0;
        let mut count = 0_u32;
        for neighbour in &self.shells[self.phase(x, y)][usize::from(channel)] {
            if neighbour.radius != radius {
                if count > 0 {
                    break;
                }
                radius = neighbour.radius;
            }
            let at = if interior {
                Some(index.wrapping_add_signed(neighbour.delta))
            } else {
                self.offset(x, y, neighbour.dy, neighbour.dx)
            };
            if let Some(at) = at {
                sum += values[at];
                count += 1;
            }
        }
        (count > 0).then(|| sum / count as f32)
    }

    /// The directional estimate of `values` at `(x, y)` from the nearest
    /// green sites on both sides along `direction`, if both are inside.
    #[inline]
    fn directional(&self, values: &[f32], x: usize, y: usize, direction: usize) -> Option<f32> {
        let steps = self.green_steps[self.phase(x, y)][direction]?;
        let (a, b) = (steps.forward, steps.backward);
        let (forward, backward) = if self.interior(x, y) {
            let index = y * self.width + x;
            (
                index.wrapping_add_signed(steps.forward_delta),
                index.wrapping_add_signed(steps.backward_delta),
            )
        } else {
            let (dy, dx) = DIRECTIONS[direction];
            (
                self.offset(x, y, dy * a as isize, dx * a as isize)?,
                self.offset(x, y, -dy * b as isize, -dx * b as isize)?,
            )
        };
        Some((values[forward] * b as f32 + values[backward] * a as f32) / (a + b) as f32)
    }
}

/// Demosaics a `width x height` buffer of scaled samples whose colours repeat
/// `pattern` (indexed `[y % 6][x % 6]`) into camera RGB. Buffer edges are
/// treated as image edges.
pub(crate) fn demosaic(
    samples: &[f32],
    width: usize,
    height: usize,
    pattern: &[[u8; 6]; 6],
) -> Vec<[f32; 3]> {
    let layout = Layout::new(width, height, pattern);
    let weights = direction_weights(&layout, samples);
    let green = initial_green(&layout, samples, &weights);
    let red = residual_interpolate(&layout, samples, &green, 0);
    let blue = residual_interpolate(&layout, samples, &green, 2);
    let green = refine_green(&layout, samples, &green, [&red, &blue], &weights);
    drop((red, blue));
    let red = residual_interpolate(&layout, samples, &green, 0);
    let blue = residual_interpolate(&layout, samples, &green, 2);
    (0..width * height)
        .map(|index| [red[index], green[index], blue[index]])
        .collect()
}

/// Per direction, the inverse-square weight of the mean absolute difference
/// between adjacent green samples along it in a 5x5 window.
fn direction_weights(layout: &Layout, samples: &[f32]) -> [Vec<f32>; 4] {
    let (width, height) = (layout.width, layout.height);
    std::array::from_fn(|direction| {
        let (dy, dx) = DIRECTIONS[direction];
        let mut difference = vec![0.0; width * height];
        let mut valid = vec![0.0; width * height];
        for y in 0..height {
            for x in 0..width {
                let index = y * width + x;
                if layout.colors[index] != GREEN {
                    continue;
                }
                let next = if layout.interior(x, y) {
                    Some(index.wrapping_add_signed(dy * width as isize + dx))
                } else {
                    layout.offset(x, y, dy, dx)
                };
                if let Some(next) = next
                    && layout.colors[next] == GREEN
                {
                    difference[index] = f64::from((samples[next] - samples[index]).abs());
                    valid[index] = 1.0;
                }
            }
        }
        let difference = box_sum(&difference, width, height);
        let valid = box_sum(&valid, width, height);
        difference
            .iter()
            .zip(&valid)
            .map(|(&sum, &count)| {
                let gradient = if count > 0.0 {
                    (sum / count) as f32
                } else {
                    0.0
                };
                let regularised = GRADIENT_EPSILON + gradient;
                1.0 / (regularised * regularised)
            })
            .collect()
    })
}

fn initial_green(layout: &Layout, samples: &[f32], weights: &[Vec<f32>; 4]) -> Vec<f32> {
    let mut green = samples.to_vec();
    for y in 0..layout.height {
        for x in 0..layout.width {
            let index = y * layout.width + x;
            if layout.colors[index] == GREEN {
                continue;
            }
            green[index] = weighted_directional(layout, samples, x, y, weights)
                .or_else(|| layout.shell_mean(samples, x, y, GREEN))
                .unwrap_or(0.0);
        }
    }
    green
}

/// The weighted mean of the directional estimates of `values` at `(x, y)`.
fn weighted_directional(
    layout: &Layout,
    values: &[f32],
    x: usize,
    y: usize,
    weights: &[Vec<f32>; 4],
) -> Option<f32> {
    let index = y * layout.width + x;
    let mut sum = 0.0;
    let mut total = 0.0;
    for (direction, weight) in weights.iter().enumerate() {
        if let Some(estimate) = layout.directional(values, x, y, direction) {
            sum += weight[index] * estimate;
            total += weight[index];
        }
    }
    (total > 0.0).then(|| sum / total)
}

/// Interpolates `channel` (0 red, 2 blue) guided by the full `guide` plane.
fn residual_interpolate(layout: &Layout, samples: &[f32], guide: &[f32], channel: u8) -> Vec<f32> {
    let (width, height) = (layout.width, layout.height);
    let count = width * height;
    let mut present = vec![0.0; count];
    let mut guide_sum = vec![0.0; count];
    let mut target_sum = vec![0.0; count];
    let mut guide_square = vec![0.0; count];
    let mut product = vec![0.0; count];
    for index in 0..count {
        if layout.colors[index] == channel {
            let g = f64::from(guide[index]);
            let t = f64::from(samples[index]);
            present[index] = 1.0;
            guide_sum[index] = g;
            target_sum[index] = t;
            guide_square[index] = g * g;
            product[index] = g * t;
        }
    }
    let present = box_sum(&present, width, height);
    let guide_sum = box_sum(&guide_sum, width, height);
    let target_sum = box_sum(&target_sum, width, height);
    let guide_square = box_sum(&guide_square, width, height);
    let product = box_sum(&product, width, height);
    let mut slope = vec![0.0; count];
    let mut intercept = vec![0.0; count];
    let mut fitted = vec![0.0; count];
    for index in 0..count {
        let n = present[index];
        if n > 0.0 {
            let mean_guide = guide_sum[index] / n;
            let mean_target = target_sum[index] / n;
            let variance = guide_square[index] / n - mean_guide * mean_guide;
            let covariance = product[index] / n - mean_guide * mean_target;
            let a = covariance / (variance + GUIDED_EPSILON);
            slope[index] = a;
            intercept[index] = mean_target - a * mean_guide;
            fitted[index] = 1.0;
        }
    }
    drop((present, guide_sum, target_sum, guide_square, product));
    let slope = box_sum(&slope, width, height);
    let intercept = box_sum(&intercept, width, height);
    let fitted = box_sum(&fitted, width, height);
    let tentative: Vec<f32> = (0..count)
        .map(|index| {
            let n = fitted[index];
            if n > 0.0 {
                ((slope[index] / n) * f64::from(guide[index]) + intercept[index] / n) as f32
            } else {
                guide[index]
            }
        })
        .collect();
    let residual: Vec<f32> = (0..count)
        .map(|index| {
            if layout.colors[index] == channel {
                samples[index] - tentative[index]
            } else {
                0.0
            }
        })
        .collect();
    let mut interpolated = tentative;
    for y in 0..height {
        for x in 0..width {
            let index = y * width + x;
            interpolated[index] = if layout.colors[index] == channel {
                samples[index]
            } else {
                interpolated[index] + layout.shell_mean(&residual, x, y, channel).unwrap_or(0.0)
            };
        }
    }
    interpolated
}

/// Re-estimates green at red and blue sites from the channel-minus-green
/// difference at the neighbouring green sites.
fn refine_green(
    layout: &Layout,
    samples: &[f32],
    green: &[f32],
    [red, blue]: [&[f32]; 2],
    weights: &[Vec<f32>; 4],
) -> Vec<f32> {
    let count = layout.width * layout.height;
    let difference = |plane: &[f32]| -> Vec<f32> {
        (0..count)
            .map(|index| {
                if layout.colors[index] == GREEN {
                    plane[index] - green[index]
                } else {
                    0.0
                }
            })
            .collect()
    };
    let red_difference = difference(red);
    let blue_difference = difference(blue);
    let mut refined = green.to_vec();
    for y in 0..layout.height {
        for x in 0..layout.width {
            let index = y * layout.width + x;
            let difference = match layout.colors[index] {
                0 => &red_difference,
                2 => &blue_difference,
                _ => continue,
            };
            if let Some(estimate) = weighted_directional(layout, difference, x, y, weights) {
                refined[index] = samples[index] - estimate;
            }
        }
    }
    refined
}

/// The sum of `values` over the 5x5 window around each pixel, clipped to the
/// buffer. Rows are summed first, then columns, each in ascending order from
/// zero, so a pixel's sum depends only on the values in its window.
fn box_sum(values: &[f64], width: usize, height: usize) -> Vec<f64> {
    const RADIUS: usize = BOX_RADIUS;
    let mut rows = vec![0.0; values.len()];
    for (line, out) in values.chunks_exact(width).zip(rows.chunks_exact_mut(width)) {
        if width > 2 * RADIUS {
            for (sum, window) in out[RADIUS..width - RADIUS]
                .iter_mut()
                .zip(line.windows(2 * RADIUS + 1))
            {
                *sum = 0.0 + window[0] + window[1] + window[2] + window[3] + window[4];
            }
        }
        for x in (0..RADIUS.min(width)).chain(width.saturating_sub(RADIUS).max(RADIUS)..width) {
            let start = x.saturating_sub(RADIUS);
            let end = (x + RADIUS).min(width - 1);
            let mut sum = 0.0;
            for &value in &line[start..=end] {
                sum += value;
            }
            out[x] = sum;
        }
    }
    let mut sums = vec![0.0; values.len()];
    let row = |y: usize| &rows[y * width..(y + 1) * width];
    for y in 0..height {
        let start = y.saturating_sub(RADIUS);
        let end = (y + RADIUS).min(height - 1);
        let out = &mut sums[y * width..(y + 1) * width];
        if end - start == 2 * RADIUS {
            let (r0, r1, r2, r3, r4) = (row(start), row(start + 1), row(y), row(end - 1), row(end));
            for x in 0..width {
                out[x] = 0.0 + r0[x] + r1[x] + r2[x] + r3[x] + r4[x];
            }
        } else {
            for source in start..=end {
                for (sum, &value) in out.iter_mut().zip(row(source)) {
                    *sum += value;
                }
            }
        }
    }
    sums
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The X-Pro2 pattern at its developed origin.
    const PATTERN: [[u8; 6]; 6] = [
        [1, 0, 1, 1, 2, 1],
        [1, 2, 1, 1, 0, 1],
        [0, 1, 0, 2, 1, 2],
        [1, 2, 1, 1, 0, 1],
        [1, 0, 1, 1, 2, 1],
        [2, 1, 2, 0, 1, 0],
    ];

    fn shifted(pattern: &[[u8; 6]; 6], x: usize, y: usize) -> [[u8; 6]; 6] {
        std::array::from_fn(|row| {
            std::array::from_fn(|column| pattern[(row + y) % 6][(column + x) % 6])
        })
    }

    /// Deterministic pseudo-random samples in `0..1`.
    fn noise(count: usize, seed: u64) -> Vec<f32> {
        let mut state = seed;
        (0..count)
            .map(|_| {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                (state >> 40) as f32 / (1u64 << 24) as f32
            })
            .collect()
    }

    #[test]
    fn processes_map_to_their_demosaics() {
        assert_eq!(
            XTransDemosaic::for_process(ProcessVersion::V1),
            XTransDemosaic::NearestShell
        );
        assert_eq!(
            XTransDemosaic::for_process(ProcessVersion::V2),
            XTransDemosaic::NearestShell
        );
        assert_eq!(
            XTransDemosaic::for_process(ProcessVersion::V3),
            XTransDemosaic::ResidualInterpolation
        );
        assert_eq!(XTRANS_RESIDUAL_DEMOSAIC_MARGIN % 6, 0);
    }

    #[test]
    fn every_non_green_site_has_a_usable_direction() {
        let layout = Layout::new(6, 6, &PATTERN);
        for phase in 0..36 {
            if layout.colors[phase] != GREEN {
                assert!(
                    layout.green_steps[phase].iter().any(Option::is_some),
                    "{phase}"
                );
            }
        }
    }

    #[test]
    fn measured_samples_are_kept_and_flat_fields_stay_flat() {
        let (width, height) = (48, 42);
        let samples = noise(width * height, 7);
        let rgb = demosaic(&samples, width, height, &PATTERN);
        for (index, pixel) in rgb.iter().enumerate() {
            let channel = usize::from(PATTERN[index / width % 6][index % width % 6]);
            assert_eq!(pixel[channel], samples[index]);
            assert!(pixel.iter().all(|value| value.is_finite()));
        }
        let level = [0.2, 0.45, 0.3];
        let flat: Vec<f32> = (0..width * height)
            .map(|index| level[usize::from(PATTERN[index / width % 6][index % width % 6])])
            .collect();
        for pixel in demosaic(&flat, width, height, &PATTERN) {
            for channel in 0..3 {
                assert!((pixel[channel] - level[channel]).abs() < 1e-5, "{pixel:?}");
            }
        }
    }

    /// A crop of the buffer that contains everything within the dependency
    /// radius of the inner pixels, clipped to the buffer, reproduces them
    /// exactly; one sample beyond the radius does not change them.
    #[test]
    fn output_depends_only_on_the_dependency_radius() {
        let (width, height) = (96, 90);
        let samples = noise(width * height, 11);
        let whole = demosaic(&samples, width, height, &PATTERN);
        for (x0, y0, w, h) in [
            (37_usize, 31_usize, 9_usize, 7_usize),
            (0, 0, 5, 5),
            (90, 84, 6, 6),
            (1, 50, 13, 3),
        ] {
            let cx = x0.saturating_sub(DEPENDENCY_RADIUS);
            let cy = y0.saturating_sub(DEPENDENCY_RADIUS);
            let cw = (x0 + w + DEPENDENCY_RADIUS).min(width) - cx;
            let ch = (y0 + h + DEPENDENCY_RADIUS).min(height) - cy;
            let crop: Vec<f32> = (cy..cy + ch)
                .flat_map(|y| samples[y * width + cx..y * width + cx + cw].iter().copied())
                .collect();
            let regional = demosaic(&crop, cw, ch, &shifted(&PATTERN, cx, cy));
            for y in y0..y0 + h {
                for x in x0..x0 + w {
                    let local = (y - cy) * cw + (x - cx);
                    assert_eq!(
                        regional[local],
                        whole[y * width + x],
                        "({x}, {y}) in {x0},{y0}"
                    );
                }
            }
        }
        // One sample just beyond the radius of (48, 45) changes nothing there.
        let (x, y) = (48, 45);
        let mut perturbed = samples.clone();
        perturbed[(y + DEPENDENCY_RADIUS + 1) * width + x] += 0.5;
        perturbed[y * width + x - DEPENDENCY_RADIUS - 1] += 0.5;
        let changed = demosaic(&perturbed, width, height, &PATTERN);
        assert_eq!(changed[y * width + x], whole[y * width + x]);
    }

    #[test]
    fn box_sums_clip_to_the_buffer() {
        let values = vec![1.0; 5 * 4];
        let sums = box_sum(&values, 5, 4);
        assert_eq!(sums[0], 9.0);
        assert_eq!(sums[2 * 5 + 2], 20.0);
        assert_eq!(sums[5 + 1], 16.0);
    }

    /// Nearest-shell interpolation of the same buffer (the process 2 rule).
    fn nearest_shell(samples: &[f32], width: usize, height: usize) -> Vec<[f32; 3]> {
        let layout = Layout::new(width, height, &PATTERN);
        (0..width * height)
            .map(|index| {
                let (x, y) = (index % width, index / width);
                std::array::from_fn(|channel| {
                    if usize::from(layout.colors[index]) == channel {
                        samples[index]
                    } else {
                        layout.shell_mean(samples, x, y, channel as u8).unwrap()
                    }
                })
            })
            .collect()
    }

    /// Mean absolute error of the red-minus-green and blue-minus-green
    /// differences against the truth, away from the buffer edges.
    fn false_colour(rgb: &[[f32; 3]], truth: &[[f32; 3]], width: usize, height: usize) -> f32 {
        let border = 24;
        let mut sum = 0.0;
        let mut count = 0.0;
        for y in border..height - border {
            for x in border..width - border {
                let (out, expected) = (rgb[y * width + x], truth[y * width + x]);
                sum += ((out[0] - out[1]) - (expected[0] - expected[1])).abs()
                    + ((out[2] - out[1]) - (expected[2] - expected[1])).abs();
                count += 1.0;
            }
        }
        sum / count
    }

    /// A grey zone plate (frequency rising to about 0.4 cycles per sample at
    /// the edges) sampled through the CFA: every colour in the result is
    /// false colour.
    #[test]
    fn zone_plate_false_colour_is_far_below_nearest_shell() {
        let size = 240;
        let truth: Vec<[f32; 3]> = (0..size * size)
            .map(|index| {
                let x = (index % size) as f32 - size as f32 / 2.0;
                let y = (index / size) as f32 - size as f32 / 2.0;
                let value = 0.5
                    + 0.4 * (std::f32::consts::PI * (x * x + y * y) / (size as f32 * 1.2)).cos();
                [value; 3]
            })
            .collect();
        let samples: Vec<f32> = truth
            .iter()
            .enumerate()
            .map(|(index, pixel)| pixel[usize::from(PATTERN[index / size % 6][index % size % 6])])
            .collect();
        let residual = false_colour(
            &demosaic(&samples, size, size, &PATTERN),
            &truth,
            size,
            size,
        );
        let nearest = false_colour(&nearest_shell(&samples, size, size), &truth, size, size);
        eprintln!("zone plate false colour: residual {residual:.4}, nearest shell {nearest:.4}");
        assert!(residual < 0.5 * nearest, "{residual} vs {nearest}");
    }
}
