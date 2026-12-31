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
//!
//! For speed, each stage is computed only on the pixels later stages read,
//! box sums stream row by row through small ring buffers, and each worker
//! reuses its planes across tiles; none of this changes any value or the
//! order of any floating-point operation.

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
            ProcessVersion::V3
            | ProcessVersion::V4
            | ProcessVersion::V5
            | ProcessVersion::V6
            | ProcessVersion::V7
            | ProcessVersion::V8
            | ProcessVersion::V9
            | ProcessVersion::V10
            | ProcessVersion::V11
            | ProcessVersion::V12
            | ProcessVersion::V13
            | ProcessVersion::V14
            | ProcessVersion::V15
            | ProcessVersion::V16
            | ProcessVersion::V17
            | ProcessVersion::V18
            | ProcessVersion::V19 => Self::ResidualInterpolation,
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

/// The largest tile, in output columns and rows. Outputs are split evenly
/// into as few tiles as these allow.
const TILE_COLUMNS: usize = 512;
const TILE_ROWS: usize = 256;
const MAX_WORKERS: usize = 8;

/// Develops `output` with [`XTransDemosaic::ResidualInterpolation`] and
/// `calibration`, reading only samples inside `frame` (the interpolation
/// rectangle). Both rectangles are in sensor coordinates, and `output` must
/// lie inside `frame`.
///
/// `output` is split into tiles that worker threads develop; each tile reads
/// itself plus [`XTRANS_RESIDUAL_DEMOSAIC_MARGIN`] clipped to `frame`, so the
/// result does not depend on the split.
pub(crate) fn develop_residual(
    mosaic: &CfaMosaic<'_>,
    frame: SensorRect,
    output: SensorRect,
    calibration: &WorkingCalibration,
) -> Vec<[f32; 3]> {
    let mut developed = vec![[0.0; 3]; output.width * output.height];
    if developed.is_empty() {
        return developed;
    }
    let columns: Vec<_> = split(output.width, TILE_COLUMNS).collect();
    let mut rows = developed.chunks_mut(output.width);
    let mut tiles = Vec::new();
    for (y, height) in split(output.height, TILE_ROWS) {
        let mut pieces: Vec<Vec<&mut [[f32; 3]]>> =
            columns.iter().map(|_| Vec::with_capacity(height)).collect();
        for mut rest in rows.by_ref().take(height) {
            for (piece, &(_, width)) in pieces.iter_mut().zip(&columns) {
                let (head, tail) = rest.split_at_mut(width);
                piece.push(head);
                rest = tail;
            }
        }
        for (piece, &(x, width)) in pieces.into_iter().zip(&columns) {
            let tile = SensorRect {
                x: output.x + x,
                y: output.y + y,
                width,
                height,
            };
            tiles.push((tile, piece));
        }
    }
    let workers = std::thread::available_parallelism()
        .map_or(1, NonZeroUsize::get)
        .min(MAX_WORKERS)
        .min(tiles.len());
    let develop = |scratch: &mut Scratch, (tile, mut rows): (SensorRect, Vec<&mut [[f32; 3]]>)| {
        develop_tile(mosaic, frame, tile, calibration, scratch, |row, pixels| {
            rows[row].copy_from_slice(pixels);
        });
    };
    if workers <= 1 {
        let mut scratch = Scratch::default();
        for tile in tiles {
            develop(&mut scratch, tile);
        }
    } else {
        let queue = Mutex::new(tiles.into_iter());
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    let mut scratch = Scratch::default();
                    loop {
                        let next = queue
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .next();
                        let Some(tile) = next else {
                            break;
                        };
                        develop(&mut scratch, tile);
                    }
                });
            }
        });
    }
    developed
}

/// Splits `0..length` into the fewest near-equal `(start, length)` parts no
/// longer than `limit`.
fn split(length: usize, limit: usize) -> impl Iterator<Item = (usize, usize)> {
    let parts = length.div_ceil(limit);
    (0..parts).map(move |part| {
        let start = part * length / parts;
        (start, (part + 1) * length / parts - start)
    })
}

/// Buffers a worker reuses from tile to tile, so that it allocates them once.
#[derive(Default)]
struct Scratch {
    samples: Vec<f32>,
    row: Vec<[f32; 3]>,
    planes: Planes,
}

/// Develops one tile and hands each of its rows (tile-relative row index and
/// calibrated pixels) to `emit`.
fn develop_tile(
    mosaic: &CfaMosaic<'_>,
    frame: SensorRect,
    tile: SensorRect,
    calibration: &WorkingCalibration,
    scratch: &mut Scratch,
    mut emit: impl FnMut(usize, &[[f32; 3]]),
) {
    let input = crate::region::expand_within(tile, XTRANS_RESIDUAL_DEMOSAIC_MARGIN as usize, frame);
    let samples = &mut scratch.samples;
    samples.clear();
    for y in input.y..input.y + input.height {
        samples.extend((input.x..input.x + input.width).map(|x| mosaic.scaled(x, y)));
    }
    let pattern: [[u8; 6]; 6] = std::array::from_fn(|y| {
        std::array::from_fn(|x| mosaic.color_at(input.x + x, input.y + y) as u8)
    });
    let core = Span {
        left: tile.x - input.x,
        top: tile.y - input.y,
        right: tile.x - input.x + tile.width,
        bottom: tile.y - input.y + tile.height,
    };
    let planes = &mut scratch.planes;
    planes.demosaic(samples, input.width, input.height, &pattern, core);
    let row = &mut scratch.row;
    for y in 0..tile.height {
        let start = (tile.y - input.y + y) * input.width + (tile.x - input.x);
        row.clear();
        row.extend((start..start + tile.width).map(|index| {
            calibration.apply([planes.red[index], planes.green[index], planes.blue[index]])
        }));
        emit(y, row);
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
    /// `[phase][colour]`: buffer index offsets of the nearest non-empty
    /// shell, which is the whole shell of an interior pixel.
    nearest: Vec<[Vec<isize>; 3]>,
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
    /// The layout of a `width x height` buffer, reusing the allocation of
    /// `colors`.
    fn new(width: usize, height: usize, pattern: &[[u8; 6]; 6], mut colors: Vec<u8>) -> Self {
        let color =
            |y: isize, x: isize| pattern[y.rem_euclid(6) as usize][x.rem_euclid(6) as usize];
        colors.clear();
        for y in 0..height {
            colors.extend((0..width).map(|x| pattern[y % 6][x % 6]));
        }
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
        let shells: Vec<[Vec<Neighbour>; 3]> = (0..36)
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
        let nearest = shells
            .iter()
            .map(|channels| {
                std::array::from_fn(|channel| {
                    let shell = &channels[channel];
                    shell
                        .iter()
                        .filter(|neighbour| neighbour.radius == shell[0].radius)
                        .map(|neighbour| neighbour.delta)
                        .collect()
                })
            })
            .collect();
        Self {
            width,
            height,
            colors,
            green_steps,
            shells,
            nearest,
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

    /// The index of the green next to the green at `(x, y)` along
    /// `direction`, if both are green and inside the buffer.
    #[inline]
    fn green_neighbour(&self, x: usize, y: usize, direction: usize) -> Option<usize> {
        let index = y * self.width + x;
        if self.colors[index] != GREEN {
            return None;
        }
        let (dy, dx) = DIRECTIONS[direction];
        let next = if self.interior(x, y) {
            index.wrapping_add_signed(dy * self.width as isize + dx)
        } else {
            self.offset(x, y, dy, dx)?
        };
        (self.colors[next] == GREEN).then_some(next)
    }

    /// The mean of `values` over the nearest non-empty shell of `channel`
    /// sites around `(x, y)`, if any lies within radius 3.
    fn shell_mean(&self, values: &[f32], x: usize, y: usize, channel: u8) -> Option<f32> {
        let index = y * self.width + x;
        let phase = self.phase(x, y);
        if self.interior(x, y) {
            let nearest = &self.nearest[phase][usize::from(channel)];
            let mut sum = 0.0;
            for &delta in nearest {
                sum += values[index.wrapping_add_signed(delta)];
            }
            return (!nearest.is_empty()).then(|| sum / nearest.len() as f32);
        }
        let mut radius = 0;
        let mut sum = 0.0;
        let mut count = 0_u32;
        for neighbour in &self.shells[phase][usize::from(channel)] {
            if neighbour.radius != radius {
                if count > 0 {
                    break;
                }
                radius = neighbour.radius;
            }
            if let Some(at) = self.offset(x, y, neighbour.dy, neighbour.dx) {
                sum += values[at];
                count += 1;
            }
        }
        (count > 0).then(|| sum / count as f32)
    }

    /// The `weights`-weighted mean of the directional estimates of `value`
    /// at `(x, y)`: along each direction, the linear interpolation between
    /// the nearest green sites on both sides, if both are inside.
    #[inline]
    fn weighted_directional(
        &self,
        value: impl Fn(usize) -> f32,
        x: usize,
        y: usize,
        weights: &[f32; 4],
    ) -> Option<f32> {
        let index = y * self.width + x;
        let interior = self.interior(x, y);
        let mut sum = 0.0;
        let mut total = 0.0;
        for (direction, steps) in self.green_steps[self.phase(x, y)].iter().enumerate() {
            let Some(steps) = steps else {
                continue;
            };
            let (a, b) = (steps.forward, steps.backward);
            let (forward, backward) = if interior {
                (
                    index.wrapping_add_signed(steps.forward_delta),
                    index.wrapping_add_signed(steps.backward_delta),
                )
            } else {
                let (dy, dx) = DIRECTIONS[direction];
                let forward = self.offset(x, y, dy * a as isize, dx * a as isize);
                let backward = self.offset(x, y, -dy * b as isize, -dx * b as isize);
                let (Some(forward), Some(backward)) = (forward, backward) else {
                    continue;
                };
                (forward, backward)
            };
            let estimate =
                (value(forward) * b as f32 + value(backward) * a as f32) / (a + b) as f32;
            sum += weights[direction] * estimate;
            total += weights[direction];
        }
        (total > 0.0).then(|| sum / total)
    }
}

/// Demosaics a `width x height` buffer of scaled samples whose colours repeat
/// `pattern` (indexed `[y % 6][x % 6]`) into camera RGB. Buffer edges are
/// treated as image edges.
#[cfg(test)]
pub(crate) fn demosaic(
    samples: &[f32],
    width: usize,
    height: usize,
    pattern: &[[u8; 6]; 6],
) -> Vec<[f32; 3]> {
    let mut planes = Planes::default();
    let whole = Span {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
    };
    planes.demosaic(samples, width, height, pattern, whole);
    (0..width * height)
        .map(|index| [planes.red[index], planes.green[index], planes.blue[index]])
        .collect()
}

/// A half-open rectangle of buffer coordinates.
#[derive(Clone, Copy, Debug)]
struct Span {
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
}

impl Span {
    /// `self` grown by `by` on each side, clipped to a `width x height` buffer.
    fn grow(self, by: usize, width: usize, height: usize) -> Self {
        Self {
            left: self.left.saturating_sub(by),
            top: self.top.saturating_sub(by),
            right: (self.right + by).min(width),
            bottom: (self.bottom + by).min(height),
        }
    }

    fn width(self) -> usize {
        self.right - self.left
    }

    fn height(self) -> usize {
        self.bottom - self.top
    }

    fn rows(self) -> std::ops::Range<usize> {
        self.top..self.bottom
    }

    fn columns(self) -> std::ops::Range<usize> {
        self.left..self.right
    }
}

/// How far a residual interpolation reads its guide beyond its output:
/// guided-filter statistics, coefficient smoothing and residual shells.
const RESIDUAL_REACH: usize = 2 * BOX_RADIUS + REACH;
const _: () = assert!(
    DEPENDENCY_RADIUS == 2 * RESIDUAL_REACH + MAX_GREEN_STEP + BOX_RADIUS + 1,
    "final and first red/blue, refinement, gradient window and green pairs"
);

/// The working planes of the demosaic of one buffer, kept so that a worker
/// allocates them once. Each step computes only the span that later steps
/// read, but reads with the windows (clipped to the whole buffer) of a
/// whole-buffer demosaic, so the result on that span is the same.
#[derive(Default)]
struct Planes {
    colors: Vec<u8>,
    red: Vec<f32>,
    green: Vec<f32>,
    blue: Vec<f32>,
    /// Red or blue minus its tentative estimate, read at that channel's sites.
    residual: Vec<f32>,
    /// The direction weights of the non-green sites of the initial green
    /// span, in raster order.
    weights: Vec<[f32; 4]>,
    /// The index in `weights` of the first site of each row of that span.
    weight_rows: Vec<usize>,
    /// Per pixel, window counts: first the green pairs along each direction,
    /// then red and blue sites and red and blue guided-filter fits.
    counts: Vec<[u8; 4]>,
    count_line: Vec<[u8; 4]>,
    count_box: BoxSum<[u8; 4]>,
    line4: Vec<[f64; 4]>,
    box4: BoxSum<[f64; 4]>,
    line2: Vec<[f64; 2]>,
    box2: BoxSum<[f64; 2]>,
}

impl Planes {
    /// Demosaics `samples` (see [`demosaic`]) into `red`, `green` and `blue`,
    /// which are exact on `core` and unspecified elsewhere.
    fn demosaic(
        &mut self,
        samples: &[f32],
        width: usize,
        height: usize,
        pattern: &[[u8; 6]; 6],
        core: Span,
    ) {
        let layout = Layout::new(width, height, pattern, std::mem::take(&mut self.colors));
        let count = width * height;
        for plane in [&mut self.red, &mut self.blue, &mut self.residual] {
            plane.resize(count, 0.0);
        }
        self.counts.resize(count, [0; 4]);
        let refined = core.grow(RESIDUAL_REACH, width, height);
        let first = refined.grow(MAX_GREEN_STEP, width, height);
        let initial = first.grow(RESIDUAL_REACH, width, height);
        self.initial_green(&layout, samples, initial);
        self.count_channel_sites(&layout);
        // Refinement reads the first red and blue at green sites only.
        self.residual_interpolate(&layout, samples, 0, first, true);
        self.residual_interpolate(&layout, samples, 2, first, true);
        self.refine_green(&layout, samples, refined, initial);
        self.residual_interpolate(&layout, samples, 0, core, false);
        self.residual_interpolate(&layout, samples, 2, core, false);
        self.colors = layout.colors;
    }

    /// Green at red and blue sites of `span` from the directional estimates,
    /// weighted per direction by the inverse square of the mean absolute
    /// difference between adjacent green samples along it in a 5x5 window.
    /// Records the weights for [`Self::refine_green`].
    fn initial_green(&mut self, layout: &Layout, samples: &[f32], span: Span) {
        let Self {
            green,
            weights,
            weight_rows,
            counts,
            count_line,
            count_box,
            line4,
            box4,
            ..
        } = self;
        let (width, height) = (layout.width, layout.height);
        let input = span.grow(BOX_RADIUS, width, height);
        green.clear();
        green.extend_from_slice(samples);
        weights.clear();
        weight_rows.clear();
        count_line.resize(input.width(), [0; 4]);
        line4.resize(input.width(), [0.0; 4]);
        count_box.start(input.width(), input.height());
        box4.start(input.width(), input.height());
        for y in input.rows() {
            let pairs = count_line.iter_mut().zip(line4.iter_mut());
            for (x, (valid, difference)) in input.columns().zip(pairs) {
                for direction in 0..4 {
                    let index = y * width + x;
                    (valid[direction], difference[direction]) =
                        match layout.green_neighbour(x, y, direction) {
                            Some(next) => (1, f64::from((samples[next] - samples[index]).abs())),
                            None => (0, 0.0),
                        };
                }
            }
            // Both boxes emit the same rows, the valid counts first.
            count_box.push(count_line, |row, sums| {
                let start = (input.top + row) * width + input.left;
                counts[start..start + sums.len()].copy_from_slice(sums);
            });
            box4.push(line4, |row, sums| {
                let y = input.top + row;
                if !span.rows().contains(&y) {
                    return;
                }
                weight_rows.push(weights.len());
                for x in span.columns() {
                    let index = y * width + x;
                    if layout.colors[index] == GREEN {
                        continue;
                    }
                    let sum = sums[x - input.left];
                    let weight = std::array::from_fn(|direction| {
                        let count = counts[index][direction];
                        let gradient = if count > 0 {
                            (sum[direction] / f64::from(count)) as f32
                        } else {
                            0.0
                        };
                        let regularised = GRADIENT_EPSILON + gradient;
                        1.0 / (regularised * regularised)
                    });
                    weights.push(weight);
                    green[index] = layout
                        .weighted_directional(|at| samples[at], x, y, &weight)
                        .or_else(|| layout.shell_mean(samples, x, y, GREEN))
                        .unwrap_or(0.0);
                }
            });
        }
    }

    /// Counts the red and blue sites in each pixel's 5x5 window, then the
    /// pixels in its window whose own window has such sites (guided-filter
    /// fits).
    fn count_channel_sites(&mut self, layout: &Layout) {
        let Self {
            counts,
            count_line,
            count_box,
            ..
        } = self;
        let (width, height) = (layout.width, layout.height);
        count_line.resize(width, [0; 4]);
        count_box.start(width, height);
        for y in 0..height {
            let colors = &layout.colors[y * width..(y + 1) * width];
            for (sites, &color) in count_line.iter_mut().zip(colors) {
                *sites = [u8::from(color == 0), u8::from(color == 2), 0, 0];
            }
            count_box.push(count_line, |y, sums| {
                for (count, sum) in counts[y * width..(y + 1) * width].iter_mut().zip(sums) {
                    count[..2].copy_from_slice(&sum[..2]);
                }
            });
        }
        count_box.start(width, height);
        for y in 0..height {
            for (fits, count) in count_line
                .iter_mut()
                .zip(&counts[y * width..(y + 1) * width])
            {
                *fits = [u8::from(count[0] > 0), u8::from(count[1] > 0), 0, 0];
            }
            count_box.push(count_line, |y, sums| {
                for (count, sum) in counts[y * width..(y + 1) * width].iter_mut().zip(sums) {
                    count[2..].copy_from_slice(&sum[..2]);
                }
            });
        }
    }

    /// Interpolates `channel` (0 red, 2 blue) on `span` (only at green sites
    /// if `green_only`) into its plane, guided by the green plane.
    fn residual_interpolate(
        &mut self,
        layout: &Layout,
        samples: &[f32],
        channel: u8,
        span: Span,
        green_only: bool,
    ) {
        let Self {
            red,
            green: guide,
            blue,
            residual,
            counts,
            line4,
            box4,
            line2,
            box2,
            ..
        } = self;
        let output = if channel == 0 { red } else { blue };
        let lane = usize::from(channel / 2);
        let (width, height) = (layout.width, layout.height);
        // Sums near the edges of `input` that the buffer does not clip are
        // incomplete, but only feed pixels outside `span`.
        let input = span.grow(RESIDUAL_REACH, width, height);
        let columns = |y: usize| y * width + input.left..y * width + input.right;
        line4.resize(input.width(), [0.0; 4]);
        line2.resize(input.width(), [0.0; 2]);
        box4.start(input.width(), input.height());
        box2.start(input.width(), input.height());
        for y in input.rows() {
            let row = columns(y);
            let pixels = line4
                .iter_mut()
                .zip(&layout.colors[row.clone()])
                .zip(&guide[row.clone()])
                .zip(&samples[row]);
            for (((statistics, &color), &guide), &sample) in pixels {
                let g = f64::from(guide);
                let t = f64::from(sample);
                *statistics = if color == channel {
                    [g, t, g * g, g * t]
                } else {
                    [0.0; 4]
                };
            }
            // Fit the guided filter at each pixel's window, then average the
            // fits over each window. Both are computed for every pixel and
            // replaced where the window is empty, so the loops vectorise.
            box4.push(line4, |row, sums| {
                let row_counts = &counts[columns(input.top + row)];
                for ((fit, sum), count) in line2.iter_mut().zip(sums).zip(row_counts) {
                    let n = f64::from(count[lane]);
                    let [guide_sum, target_sum, guide_square, product] = *sum;
                    let mean_guide = guide_sum / n;
                    let mean_target = target_sum / n;
                    let variance = guide_square / n - mean_guide * mean_guide;
                    let covariance = product / n - mean_guide * mean_target;
                    let a = covariance / (variance + GUIDED_EPSILON);
                    *fit = if n > 0.0 {
                        [a, mean_target - a * mean_guide]
                    } else {
                        [0.0; 2]
                    };
                }
                box2.push(line2, |row, sums| {
                    let row = columns(input.top + row);
                    let pixels = sums
                        .iter()
                        .zip(&counts[row.clone()])
                        .zip(&guide[row.clone()])
                        .zip(&samples[row.clone()])
                        .zip(&mut output[row.clone()])
                        .zip(&mut residual[row]);
                    for (((((&[slope, intercept], count), &guide), &sample), output), residual) in
                        pixels
                    {
                        let n = f64::from(count[2 + lane]);
                        let fitted = ((slope / n) * f64::from(guide) + intercept / n) as f32;
                        let tentative = if n > 0.0 { fitted } else { guide };
                        // Only read at the channel's sites.
                        *residual = sample - tentative;
                        *output = tentative;
                    }
                });
            });
        }
        for y in span.rows() {
            for x in span.columns() {
                let index = y * width + x;
                let color = layout.colors[index];
                if green_only && color != GREEN {
                    continue;
                }
                output[index] = if color == channel {
                    samples[index]
                } else {
                    output[index] + layout.shell_mean(residual, x, y, channel).unwrap_or(0.0)
                };
            }
        }
    }

    /// Re-estimates green at red and blue sites of `span` from the
    /// channel-minus-green difference at the neighbouring green sites, with
    /// the weights [`Self::initial_green`] recorded on `weighted`.
    fn refine_green(&mut self, layout: &Layout, samples: &[f32], span: Span, weighted: Span) {
        let Self {
            red,
            green,
            blue,
            weights,
            weight_rows,
            ..
        } = self;
        for y in span.rows() {
            let mut weights = weights[weight_rows[y - weighted.top]..].iter();
            for x in weighted.left..span.right {
                let index = y * layout.width + x;
                let plane = match layout.colors[index] {
                    GREEN => continue,
                    0 => &*red,
                    _ => &*blue,
                };
                let weight = weights.next().expect("a weight per non-green site");
                if x < span.left {
                    continue;
                }
                // Only green sites are read, and only non-green ones written.
                let estimate =
                    layout.weighted_directional(|at| plane[at] - green[at], x, y, weight);
                if let Some(estimate) = estimate {
                    green[index] = samples[index] - estimate;
                }
            }
        }
    }
}

/// Values that are summed lane by lane.
trait Lanes: Copy {
    const ZERO: Self;
    fn plus(self, other: Self) -> Self;
}

impl<const L: usize> Lanes for [f64; L] {
    const ZERO: Self = [0.0; L];
    #[inline(always)]
    fn plus(self, other: Self) -> Self {
        std::array::from_fn(|lane| self[lane] + other[lane])
    }
}

/// Window counts, at most 25 per lane, add as one word without carries.
impl Lanes for [u8; 4] {
    const ZERO: Self = [0; 4];
    #[inline(always)]
    fn plus(self, other: Self) -> Self {
        (u32::from_ne_bytes(self) + u32::from_ne_bytes(other)).to_ne_bytes()
    }
}

/// Rows pushed into a box sum before the first sum is emitted, at most.
const WINDOW: usize = 2 * BOX_RADIUS + 1;

/// Streams the sums of rows of values over the 5x5 window around each
/// position, clipped to the buffer. Rows are summed first, then columns,
/// each in ascending order from zero, so a pixel's sum depends only on the
/// values in its window.
#[derive(Default)]
struct BoxSum<T> {
    width: usize,
    height: usize,
    /// The row sums of the last [`WINDOW`] rows, row `y` at `y % WINDOW`.
    rows: Vec<T>,
    sums: Vec<T>,
    pushed: usize,
    emitted: usize,
}

impl<T: Lanes> BoxSum<T> {
    fn start(&mut self, width: usize, height: usize) {
        self.width = width;
        self.height = height;
        self.rows.resize(WINDOW * width, T::ZERO);
        self.sums.resize(width, T::ZERO);
        self.pushed = 0;
        self.emitted = 0;
    }

    /// Adds the next row of values and hands every row whose sums are now
    /// complete (row index and sums) to `emit`.
    fn push(&mut self, line: &[T], mut emit: impl FnMut(usize, &[T])) {
        const RADIUS: usize = BOX_RADIUS;
        let (width, height) = (self.width, self.height);
        let slot = self.pushed % WINDOW;
        let out = &mut self.rows[slot * width..(slot + 1) * width];
        if width > 2 * RADIUS {
            for (sum, window) in out[RADIUS..width - RADIUS]
                .iter_mut()
                .zip(line.windows(WINDOW))
            {
                *sum = T::ZERO
                    .plus(window[0])
                    .plus(window[1])
                    .plus(window[2])
                    .plus(window[3])
                    .plus(window[4]);
            }
        }
        for x in (0..RADIUS.min(width)).chain(width.saturating_sub(RADIUS).max(RADIUS)..width) {
            let start = x.saturating_sub(RADIUS);
            let end = (x + RADIUS).min(width - 1);
            out[x] = line[start..=end]
                .iter()
                .fold(T::ZERO, |sum, &value| sum.plus(value));
        }
        self.pushed += 1;
        while self.emitted < height
            && (self.emitted + RADIUS < self.pushed || self.pushed == height)
        {
            let y = self.emitted;
            let start = y.saturating_sub(RADIUS);
            let end = (y + RADIUS).min(height - 1);
            let row = |source: usize| {
                let slot = source % WINDOW;
                &self.rows[slot * width..(slot + 1) * width]
            };
            if end - start == 2 * RADIUS {
                let (r0, r1, r2, r3, r4) =
                    (row(start), row(start + 1), row(y), row(end - 1), row(end));
                let columns = r0.iter().zip(r1).zip(r2).zip(r3).zip(r4);
                for (sum, ((((&v0, &v1), &v2), &v3), &v4)) in self.sums.iter_mut().zip(columns) {
                    *sum = T::ZERO.plus(v0).plus(v1).plus(v2).plus(v3).plus(v4);
                }
            } else {
                self.sums.fill(T::ZERO);
                for source in start..=end {
                    for (sum, &value) in self.sums.iter_mut().zip(row(source)) {
                        *sum = sum.plus(value);
                    }
                }
            }
            emit(y, &self.sums);
            self.emitted += 1;
        }
    }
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
        let layout = Layout::new(6, 6, &PATTERN, Vec::new());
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
        let mut box_sum = BoxSum::default();
        box_sum.start(5, 4);
        let mut sums = [0.0; 5 * 4];
        for _ in 0..4 {
            box_sum.push(&[[1.0]; 5], |y, row: &[[f64; 1]]| {
                for (sum, value) in sums[y * 5..(y + 1) * 5].iter_mut().zip(row) {
                    *sum = value[0];
                }
            });
        }
        assert_eq!(sums[0], 9.0);
        assert_eq!(sums[2 * 5 + 2], 20.0);
        assert_eq!(sums[5 + 1], 16.0);
    }

    /// Nearest-shell interpolation of the same buffer (the process 2 rule).
    fn nearest_shell(samples: &[f32], width: usize, height: usize) -> Vec<[f32; 3]> {
        let layout = Layout::new(width, height, &PATTERN, Vec::new());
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
