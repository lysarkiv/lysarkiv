//! Binned levels: each k x k block of the CFA mosaic becomes one scene-linear
//! RGB pixel, computed straight from the retained `u16` mosaic.
//!
//! Binning feeds the coarse (fit and overview) levels of a zoom pyramid
//! without demosaicing the full frame. It follows the #33 recommendations:
//!
//! - **Block grid.** For each factor, the block phase is the one where every
//!   block holds all three colours in equal counts, with the smallest
//!   per-colour centroid offset from the block centre. Bayer supports k = 2
//!   and 4; X-Trans supports k = 3 and 6. Partial edge blocks are dropped.
//! - **Bayer kernel (bilinear-registered).** Each channel is the block mean of
//!   that channel's bilinearly interpolated plane, evaluated directly as fixed
//!   weights over the block plus one sample on each side. This registers red
//!   and blue on the block centre and avoids the colour fringes of a plain
//!   per-colour mean.
//! - **X-Trans kernel.** A per-colour mean of the block's samples. The k = 3
//!   and k = 6 grids are centroid-symmetric.
//! - **LinearRaw kernel (#279).** A frame that is demosaiced already has
//!   every colour at every pixel, so a block is the per-channel mean of its
//!   pixels, on the grid at phase `(0, 0)` with k = 2 and 4.
//! - **Highlights.** Means go through the calibration's highlight mode, like
//!   any developed pixel. A per-channel [`ClipMask`] records which colours had
//!   a contributing sample at or above [`CLIP_FRACTION`] of the black-to-white
//!   range, where highlight reconstruction reaches full weight.
//! - **Vignetting.** A source that corrects vignetting (process 5) scales
//!   each block by the gain at the block centre, where a developed region
//!   scales each pixel by the gain at its own centre.
//! - **Gain table map.** A LinearRaw source that applies a DNG's
//!   `ProfileGainTableMap` (process 14, #284) then applies it to each
//!   block at the block centre, on the block's mean.
//! - **Baseline exposure.** A source that compensates the camera's dynamic
//!   range setting (process 8, #174) then applies the baseline and its
//!   highlight roll-off to each block, as a developed region does to each
//!   pixel.
//!
//! Averaged camera RGB goes through the same as-shot calibration as the
//! developer, so binned and developed pixels share one colour path. Every
//! block depends only on the mosaic, so any region of blocks, on any number
//! of threads, reproduces the whole level bit for bit.

use image_domain::{Dimensions, WorkingLinearRgb};

use crate::developer::{DevelopError, WorkingCalibration};
use crate::linear::LinearImage;
use crate::mosaic::{CfaMosaic, SensorRect};
use crate::region::{CfaLayout, MosaicSource, PixelRect};

/// Samples at or above this fraction of the black-to-white range count as
/// clipped. Real sensors saturate a little below the metadata white level
/// (the reviewed GFX 50R green channel at 16382 of 16383, the K10D at 4094 of
/// 4095), so an exact white-level test would miss most clipped samples.
pub const CLIP_FRACTION: f32 = 0.99;

/// The block lattice of one binned level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BinGrid {
    factor: u32,
    origin_x: u32,
    origin_y: u32,
    width: u32,
    height: u32,
}

impl BinGrid {
    /// Developed pixels per block side.
    pub const fn factor(self) -> u32 {
        self.factor
    }

    /// Developed-frame coordinate of block `(0, 0)`'s top-left pixel; each
    /// coordinate is in `0..factor`.
    pub const fn origin(self) -> (u32, u32) {
        (self.origin_x, self.origin_y)
    }

    /// The level size in blocks.
    pub fn dimensions(self) -> Dimensions {
        Dimensions::new(self.width, self.height).expect("a planned grid is never empty")
    }

    /// The developed-frame pixels that block `(x, y)` covers.
    pub const fn block_rect(self, x: u32, y: u32) -> PixelRect {
        PixelRect::new(
            self.origin_x + x * self.factor,
            self.origin_y + y * self.factor,
            self.factor,
            self.factor,
        )
    }
}

/// Which colour channels of a binned pixel had a clipped contributing sample.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ClipMask(u8);

impl ClipMask {
    /// Bit `c` is set when channel `c` (`0` red, `1` green, `2` blue) clipped.
    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn channel(self, channel: usize) -> bool {
        channel < 3 && self.0 & (1 << channel) != 0
    }

    pub const fn any(self) -> bool {
        self.0 != 0
    }
}

/// A binned level, or a rectangle of one.
#[derive(Clone, Debug, PartialEq)]
pub struct BinnedLevel {
    grid: BinGrid,
    blocks: PixelRect,
    image: WorkingLinearRgb,
    clip: Vec<ClipMask>,
}

impl BinnedLevel {
    pub fn grid(&self) -> BinGrid {
        self.grid
    }

    /// The blocks this image covers, in block coordinates of [`Self::grid`].
    pub fn blocks(&self) -> PixelRect {
        self.blocks
    }

    /// Scene-linear working RGB, one pixel per block.
    pub fn image(&self) -> &WorkingLinearRgb {
        &self.image
    }

    /// One mask per pixel of [`Self::image`], in the same order.
    pub fn clip_mask(&self) -> &[ClipMask] {
        &self.clip
    }

    pub fn into_parts(self) -> (WorkingLinearRgb, Vec<ClipMask>) {
        (self.image, self.clip)
    }

    /// FNV-1a over the image's channel bits (as [`WorkingLinearRgb::checksum`]
    /// orders them) followed by the mask bytes.
    pub fn checksum(&self) -> u64 {
        let pixels = self
            .image
            .pixels()
            .iter()
            .flat_map(|pixel| pixel.iter())
            .flat_map(|value| value.to_bits().to_le_bytes());
        pixels
            .chain(self.clip.iter().map(|mask| mask.0))
            .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
            })
    }
}

impl MosaicSource {
    /// The block grid for `factor`, which must be one of
    /// [`CfaLayout::bin_factors`].
    pub fn bin_grid(&self, factor: u32) -> Result<BinGrid, DevelopError> {
        let unsupported = DevelopError::UnsupportedBinFactor {
            factor,
            layout: self.layout(),
        };
        if !self.layout().bin_factors().contains(&factor) {
            return Err(unsupported);
        }
        let developed = self.developed_sensor_rect();
        let k = factor as usize;
        let (phase_x, phase_y) = if self.layout() == CfaLayout::Linear {
            (0, 0)
        } else {
            plan_phase(&self.mosaic()?, developed, k).ok_or(unsupported)?
        };
        let width = (developed.width - phase_x.min(developed.width)) / k;
        let height = (developed.height - phase_y.min(developed.height)) / k;
        if width == 0 || height == 0 {
            return Err(DevelopError::InvalidRegion {
                region: PixelRect::new(0, 0, factor, factor),
                frame: self.developed_dimensions(),
            });
        }
        Ok(BinGrid {
            factor,
            origin_x: phase_x as u32,
            origin_y: phase_y as u32,
            width: width as u32,
            height: height as u32,
        })
    }

    /// Bins the whole level for `factor`, in parallel over block rows. The
    /// result does not depend on the thread count.
    pub fn bin(&self, factor: u32) -> Result<BinnedLevel, DevelopError> {
        self.bin_calibrated(factor, self.calibration().clone())
    }

    /// As [`Self::bin`], with the white balance `multipliers` in place of
    /// the as-shot ones (see [`Self::develop_region_with`]).
    pub fn bin_with(
        &self,
        factor: u32,
        multipliers: [f32; 3],
    ) -> Result<BinnedLevel, DevelopError> {
        self.bin_calibrated(
            factor,
            self.calibration()
                .clone()
                .with_multipliers(Some(multipliers)),
        )
    }

    fn bin_calibrated(
        &self,
        factor: u32,
        calibration: WorkingCalibration,
    ) -> Result<BinnedLevel, DevelopError> {
        let grid = self.bin_grid(factor)?;
        let binner = BlockBinner::new(self, grid, calibration)?;
        let (width, height) = (grid.width as usize, grid.height as usize);
        let mut pixels = vec![[0.0_f32; 3]; width * height];
        let mut clip = vec![ClipMask::default(); width * height];
        let threads = std::thread::available_parallelism()
            .map_or(4, |count| count.get())
            .clamp(1, height);
        let rows_per_band = height.div_ceil(threads);
        std::thread::scope(|scope| {
            for (band, (pixel_rows, clip_rows)) in pixels
                .chunks_mut(rows_per_band * width)
                .zip(clip.chunks_mut(rows_per_band * width))
                .enumerate()
            {
                let binner = &binner;
                scope.spawn(move || {
                    let rows = pixel_rows.len() / width;
                    let blocks =
                        PixelRect::new(0, (band * rows_per_band) as u32, grid.width, rows as u32);
                    binner.bin_into(blocks, pixel_rows, clip_rows);
                });
            }
        });
        let image = WorkingLinearRgb::new(grid.dimensions(), pixels)?;
        Ok(BinnedLevel {
            grid,
            blocks: PixelRect::new(0, 0, grid.width, grid.height),
            image,
            clip,
        })
    }

    /// Bins only `blocks` (block coordinates of `grid`) on the calling
    /// thread. Adjacent regions reproduce [`Self::bin`] exactly.
    pub fn bin_region(
        &self,
        grid: BinGrid,
        blocks: PixelRect,
    ) -> Result<BinnedLevel, DevelopError> {
        self.bin_region_calibrated(grid, blocks, self.calibration().clone())
    }

    /// As [`Self::bin_region`], with the white balance `multipliers` in
    /// place of the as-shot ones.
    pub fn bin_region_with(
        &self,
        grid: BinGrid,
        blocks: PixelRect,
        multipliers: [f32; 3],
    ) -> Result<BinnedLevel, DevelopError> {
        self.bin_region_calibrated(
            grid,
            blocks,
            self.calibration()
                .clone()
                .with_multipliers(Some(multipliers)),
        )
    }

    fn bin_region_calibrated(
        &self,
        grid: BinGrid,
        blocks: PixelRect,
        calibration: WorkingCalibration,
    ) -> Result<BinnedLevel, DevelopError> {
        if self.bin_grid(grid.factor)? != grid {
            return Err(DevelopError::UnsupportedBinFactor {
                factor: grid.factor,
                layout: self.layout(),
            });
        }
        if !blocks.fits_in(grid.width, grid.height) {
            return Err(DevelopError::InvalidRegion {
                region: blocks,
                frame: grid.dimensions(),
            });
        }
        let binner = BlockBinner::new(self, grid, calibration)?;
        let count = blocks.width as usize * blocks.height as usize;
        let mut pixels = vec![[0.0_f32; 3]; count];
        let mut clip = vec![ClipMask::default(); count];
        binner.bin_into(blocks, &mut pixels, &mut clip);
        let image = WorkingLinearRgb::new(Dimensions::new(blocks.width, blocks.height)?, pixels)?;
        Ok(BinnedLevel {
            grid,
            blocks,
            image,
            clip,
        })
    }
}

/// Chooses the block phase (offset of block `(0, 0)` inside the developed
/// rectangle) for factor `k`: every block over one common period of the CFA
/// and the grid must hold all three colours in identical counts; among valid
/// phases the smallest worst-case colour-centroid offset wins, and ties keep
/// the first phase in row-major order.
fn plan_phase(mosaic: &CfaMosaic<'_>, developed: SensorRect, k: usize) -> Option<(usize, usize)> {
    let (pattern_width, pattern_height) = mosaic.pattern_size();
    let period_blocks_x = lcm(pattern_width, k) / k;
    let period_blocks_y = lcm(pattern_height, k) / k;
    let centre = (k as f64 - 1.0) / 2.0;
    let mut best: Option<(f64, usize, usize)> = None;
    for phase_y in 0..k {
        for phase_x in 0..k {
            let mut expected: Option<[usize; 3]> = None;
            let mut worst = 0.0_f64;
            let mut valid = true;
            for block_y in 0..period_blocks_y {
                for block_x in 0..period_blocks_x {
                    let x0 = developed.x + phase_x + block_x * k;
                    let y0 = developed.y + phase_y + block_y * k;
                    let mut counts = [0_usize; 3];
                    let mut centroids = [[0.0_f64; 2]; 3];
                    for dy in 0..k {
                        for dx in 0..k {
                            let color = mosaic.color_at(x0 + dx, y0 + dy);
                            counts[color] += 1;
                            centroids[color][0] += dx as f64;
                            centroids[color][1] += dy as f64;
                        }
                    }
                    if counts.contains(&0) || expected.is_some_and(|known| known != counts) {
                        valid = false;
                    }
                    expected = Some(counts);
                    for (color, centroid) in centroids.iter().enumerate() {
                        let count = counts[color].max(1) as f64;
                        worst = worst
                            .max((centroid[0] / count - centre).abs())
                            .max((centroid[1] / count - centre).abs());
                    }
                }
            }
            if valid && best.is_none_or(|(score, ..)| worst < score) {
                best = Some((worst, phase_x, phase_y));
            }
        }
    }
    best.map(|(_, phase_x, phase_y)| (phase_x, phase_y))
}

fn lcm(a: usize, b: usize) -> usize {
    fn gcd(a: usize, b: usize) -> usize {
        if b == 0 { a } else { gcd(b, a % b) }
    }
    a / gcd(a, b) * b
}

/// One weighted mosaic sample relative to a block's top-left sample.
#[derive(Clone, Copy, Debug)]
struct Tap {
    dx: isize,
    dy: isize,
    color: u8,
    weight: f32,
}

/// Per-grid binning state: the kernel taps for every CFA alignment a block
/// can have, the clip thresholds and the sensor geometry.
struct Binner<'a> {
    source: &'a MosaicSource,
    mosaic: CfaMosaic<'a>,
    grid: BinGrid,
    /// Sensor coordinate of block `(0, 0)`.
    origin: (usize, usize),
    /// Blocks per CFA alignment cycle in x and y.
    classes: (usize, usize),
    /// Taps per alignment class, indexed `class_y * classes.0 + class_x`.
    taps: Vec<Vec<Tap>>,
    clip_threshold: [u16; 4],
    bounds: SensorRect,
    calibration: WorkingCalibration,
}

impl<'a> Binner<'a> {
    fn new(
        source: &'a MosaicSource,
        grid: BinGrid,
        calibration: WorkingCalibration,
    ) -> Result<Self, DevelopError> {
        let mosaic = source.mosaic()?;
        let developed = source.developed_sensor_rect();
        let origin = (
            developed.x + grid.origin_x as usize,
            developed.y + grid.origin_y as usize,
        );
        let k = grid.factor as usize;
        let (pattern_width, pattern_height) = mosaic.pattern_size();
        let classes = (lcm(pattern_width, k) / k, lcm(pattern_height, k) / k);
        let mut taps = Vec::with_capacity(classes.0 * classes.1);
        for class_y in 0..classes.1 {
            for class_x in 0..classes.0 {
                let block = (origin.0 + class_x * k, origin.1 + class_y * k);
                taps.push(match source.layout() {
                    CfaLayout::Bayer => bilinear_taps(&mosaic, block, k),
                    CfaLayout::XTrans => box_taps(&mosaic, block, k),
                    CfaLayout::Linear => return Err(DevelopError::UnsupportedComponents),
                });
            }
        }
        let black = mosaic.black_levels();
        let white = mosaic.white_levels();
        let clip_threshold = std::array::from_fn(|parity| {
            (black[parity] + CLIP_FRACTION * (white[parity] - black[parity]))
                .ceil()
                .clamp(0.0, f32::from(u16::MAX)) as u16
        });
        Ok(Self {
            source,
            mosaic,
            grid,
            origin,
            classes,
            taps,
            clip_threshold,
            bounds: source.interpolation_sensor_rect(),
            calibration,
        })
    }

    /// Fills `pixels`/`clip` (row-major, `blocks.width` wide) for `blocks`.
    fn bin_into(&self, blocks: PixelRect, pixels: &mut [[f32; 3]], clip: &mut [ClipMask]) {
        let k = self.grid.factor as usize;
        let samples = self.mosaic.samples();
        let stride = self.mosaic.width();
        let (x_min, y_min) = (self.bounds.x as isize, self.bounds.y as isize);
        let x_max = (self.bounds.x + self.bounds.width) as isize;
        let y_max = (self.bounds.y + self.bounds.height) as isize;
        let calibration = &self.calibration;
        let vignetting = self.source.vignetting();
        let baseline = self.source.baseline();
        let half_block = k as f64 / 2.0;
        let mut index = 0;
        for block_y in blocks.y as usize..(blocks.y + blocks.height) as usize {
            let y0 = (self.origin.1 + block_y * k) as isize;
            for block_x in blocks.x as usize..(blocks.x + blocks.width) as usize {
                let x0 = (self.origin.0 + block_x * k) as isize;
                let class = (block_y % self.classes.1) * self.classes.0 + block_x % self.classes.0;
                let mut sums = [0.0_f32; 3];
                let mut weights = [0.0_f32; 3];
                let mut flags = 0_u8;
                for tap in &self.taps[class] {
                    let (x, y) = (x0 + tap.dx, y0 + tap.dy);
                    if x < x_min || x >= x_max || y < y_min || y >= y_max {
                        continue;
                    }
                    let (x, y) = (x as usize, y as usize);
                    let color = usize::from(tap.color);
                    sums[color] += tap.weight * self.mosaic.scaled(x, y);
                    weights[color] += tap.weight;
                    if samples[y * stride + x] >= self.clip_threshold[(y & 1) * 2 + (x & 1)] {
                        flags |= 1 << color;
                    }
                }
                let camera = std::array::from_fn(|color| sums[color] / weights[color]);
                let mut pixel = calibration.apply(camera);
                if let Some(vignetting) = vignetting {
                    // The gain at the block centre, in developed-frame pixels.
                    let gain = vignetting.at(
                        f64::from(self.grid.origin_x) + (block_x * k) as f64 + half_block,
                        f64::from(self.grid.origin_y) + (block_y * k) as f64 + half_block,
                    );
                    pixel = pixel.map(|channel| channel * gain);
                }
                if let Some(baseline) = baseline {
                    pixel = baseline.apply_pixel(pixel);
                }
                pixels[index] = pixel;
                clip[index] = ClipMask(flags);
                index += 1;
            }
        }
    }
}

/// The binner for a source's layout.
enum BlockBinner<'a> {
    Cfa(Binner<'a>),
    Linear(LinearBinner<'a>),
}

impl<'a> BlockBinner<'a> {
    fn new(
        source: &'a MosaicSource,
        grid: BinGrid,
        calibration: WorkingCalibration,
    ) -> Result<Self, DevelopError> {
        Ok(if source.layout() == CfaLayout::Linear {
            Self::Linear(LinearBinner {
                source,
                image: source.camera().linear_image()?,
                grid,
                calibration,
            })
        } else {
            Self::Cfa(Binner::new(source, grid, calibration)?)
        })
    }

    fn bin_into(&self, blocks: PixelRect, pixels: &mut [[f32; 3]], clip: &mut [ClipMask]) {
        match self {
            Self::Cfa(binner) => binner.bin_into(blocks, pixels, clip),
            Self::Linear(binner) => binner.bin_into(blocks, pixels, clip),
        }
    }
}

/// Bins a LinearRaw frame: the per-channel mean of each block's pixels.
struct LinearBinner<'a> {
    source: &'a MosaicSource,
    image: LinearImage<'a>,
    grid: BinGrid,
    calibration: WorkingCalibration,
}

impl LinearBinner<'_> {
    /// As [`Binner::bin_into`]. A channel's clip flag is set when one of the
    /// block's samples feeding it reaches [`CLIP_FRACTION`] of its range; a
    /// monochrome sample feeds all three.
    fn bin_into(&self, blocks: PixelRect, pixels: &mut [[f32; 3]], clip: &mut [ClipMask]) {
        let k = self.grid.factor as usize;
        let developed = self.source.developed_sensor_rect();
        let origin = (
            developed.x + self.grid.origin_x as usize,
            developed.y + self.grid.origin_y as usize,
        );
        let threshold = self.image.clip_thresholds();
        let area = (k * k) as f32;
        let vignetting = self.source.vignetting();
        let gain_map = self.source.gain_map();
        let baseline = self.source.baseline();
        let half_block = k as f64 / 2.0;
        let mut index = 0;
        for block_y in blocks.y as usize..(blocks.y + blocks.height) as usize {
            let y0 = origin.1 + block_y * k;
            for block_x in blocks.x as usize..(blocks.x + blocks.width) as usize {
                let x0 = origin.0 + block_x * k;
                let mut sums = [0.0_f32; 3];
                let mut flags = 0_u8;
                for y in y0..y0 + k {
                    for x in x0..x0 + k {
                        let scaled = self.image.scaled(x, y);
                        for channel in 0..3 {
                            sums[channel] += scaled[channel];
                            if self.image.sample(x, y, channel) >= threshold[channel] {
                                flags |= 1 << channel;
                            }
                        }
                    }
                }
                let mut pixel = self.calibration.apply(sums.map(|sum| sum / area));
                let centre = (
                    f64::from(self.grid.origin_x) + (block_x * k) as f64 + half_block,
                    f64::from(self.grid.origin_y) + (block_y * k) as f64 + half_block,
                );
                if let Some(vignetting) = vignetting {
                    let gain = vignetting.at(centre.0, centre.1);
                    pixel = pixel.map(|channel| channel * gain);
                }
                if let Some(gain_map) = gain_map {
                    pixel = gain_map.apply_pixel(centre.0, centre.1, pixel);
                }
                if let Some(baseline) = baseline {
                    pixel = baseline.apply_pixel(pixel);
                }
                pixels[index] = pixel;
                clip[index] = ClipMask(flags);
                index += 1;
            }
        }
    }
}

/// Plain per-colour mean over the block.
fn box_taps(mosaic: &CfaMosaic<'_>, block: (usize, usize), k: usize) -> Vec<Tap> {
    let mut taps = Vec::with_capacity(k * k);
    for dy in 0..k {
        for dx in 0..k {
            taps.push(Tap {
                dx: dx as isize,
                dy: dy as isize,
                color: mosaic.color_at(block.0 + dx, block.1 + dy) as u8,
                weight: 1.0,
            });
        }
    }
    taps
}

/// Block mean of the bilinearly interpolated plane of each colour, as weights
/// on the block's samples plus one sample on each side.
///
/// Red and blue lie on a lattice of spacing 2, where bilinear interpolation
/// weights a sample `1` at its own site and `1/2` per axis one site away; the
/// block mean of those weights is separable. Green is quincunx: a green
/// sample counts fully at its own site and `1/4` at each of its four
/// non-green neighbours, so its weight is `(inside + adjacent / 4) / k^2`.
fn bilinear_taps(mosaic: &CfaMosaic<'_>, block: (usize, usize), k: usize) -> Vec<Tap> {
    let k_i = k as isize;
    let inside = |dx: isize, dy: isize| (0..k_i).contains(&dx) && (0..k_i).contains(&dy);
    // Block mean, along one axis, of the bilinear weight of a sample at `d`.
    let spread = |d: isize| -> f32 {
        (0..k_i)
            .map(|t| match (t - d).abs() {
                0 => 1.0,
                1 => 0.5,
                _ => 0.0,
            })
            .sum::<f32>()
            / k as f32
    };
    let area = (k * k) as f32;
    let mut taps = Vec::with_capacity((k + 2) * (k + 2));
    for dy in -1..=k_i {
        for dx in -1..=k_i {
            // Only the CFA phase matters for the colour, so wrap into the
            // first period (the left/top tap of a block at sensor 0 is -1).
            let (pattern_width, pattern_height) = mosaic.pattern_size();
            let x = (block.0 as isize + dx).rem_euclid(pattern_width as isize);
            let y = (block.1 as isize + dy).rem_euclid(pattern_height as isize);
            let color = mosaic.color_at(x as usize, y as usize);
            let weight = if color == 1 {
                let adjacent = [(-1, 0), (1, 0), (0, -1), (0, 1)]
                    .into_iter()
                    .filter(|(ox, oy)| inside(dx + ox, dy + oy))
                    .count();
                (f32::from(u8::from(inside(dx, dy))) + 0.25 * adjacent as f32) / area
            } else {
                spread(dx) * spread(dy)
            };
            if weight > 0.0 {
                taps.push(Tap {
                    dx,
                    dy,
                    color: color as u8,
                    weight,
                });
            }
        }
    }
    taps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lcm_matches_cfa_periods() {
        assert_eq!(lcm(2, 4), 4);
        assert_eq!(lcm(6, 4), 12);
        assert_eq!(lcm(6, 3), 6);
    }

    #[test]
    fn clip_mask_reports_channels() {
        let mask = ClipMask(0b101);
        assert!(mask.channel(0) && !mask.channel(1) && mask.channel(2));
        assert!(mask.any() && !ClipMask::default().any());
        assert!(!mask.channel(3));
    }
}
