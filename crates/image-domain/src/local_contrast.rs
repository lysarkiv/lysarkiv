//! Clarity's low-resolution base (#128): the large-scale log luminance of
//! the whole photo, which a tile's 12-pixel halo cannot carry.
//!
//! A [`ClarityBase`] is built once per photo and white balance from the
//! coarsest binned level (the Develop view's draft plane; a render bins the
//! same level), so the Develop view and every render see the same base:
//!
//! 1. Cells of `B × B` binned blocks, about [`CLARITY_CELLS_ACROSS`] across
//!    the long edge, each holding the mean of `ℓ = log2(Y + floor)` over its
//!    blocks: the *guide*.
//! 2. A bilateral filter of the guide over the cell grid (Tomasi and
//!    Manduchi 1998): a Gaussian of [`BASE_SPATIAL_SIGMA`] cells, with a
//!    range weight of [`BASE_RANGE_STOPS`], so the base does not average
//!    across strong luminance edges.
//!
//! A pixel reads the base by joint bilateral upsampling (Kopf et al. 2007):
//! the bilinear weights of its four nearest cells, each scaled by a range
//! weight on the difference between the cell's guide and the pixel's own
//! smoothed `ℓ` (plus [`CLARITY_GUIDE_FLOOR`], which falls back to plain
//! bilinear where no cell is close). On a strong edge a pixel takes its
//! base from the cells on its own side, so Clarity draws no halo there.
//! `viewport-renderer`'s `spatial_rich.wgsl` mirrors [`ClarityBase::sample`]
//! operation for operation.

use crate::LUMINANCE;

/// Cells across the long edge of the photo (at most).
pub const CLARITY_CELLS_ACROSS: u32 = 160;
/// The base's bilateral Gaussian, in cells.
pub const BASE_SPATIAL_SIGMA: f32 = 1.5;
/// The base's bilateral reach, in cells.
const BASE_RADIUS: i32 = 3;
/// The base's bilateral range, in stops of `ℓ`.
pub const BASE_RANGE_STOPS: f32 = 1.0;
/// Added to every upsampling range weight: where no cell is close in `ℓ`,
/// the base is the plain bilinear one.
pub const CLARITY_GUIDE_FLOOR: f32 = 1e-3;

/// The large-scale log luminance of one photo under one white balance, on a
/// grid of cells over the developed frame.
#[derive(Clone, Debug, PartialEq)]
pub struct ClarityBase {
    width: u32,
    height: u32,
    /// The developed-frame point at cell `(0, 0)`'s top-left corner.
    origin: (f64, f64),
    /// Developed pixels per cell side.
    cell: f64,
    /// Per cell: the guide (mean `ℓ`) and the base (its bilateral filter).
    texels: Vec<[f32; 2]>,
    /// The median guide: the photo's middle tone, where Clarity is fullest.
    midtone: f32,
}

/// Where one plane's pixels fall on a [`ClarityBase`]'s grid: pixel `(x,
/// y)` reads the cell coordinates `(u0 + x · du, v0 + y · dv)` (cell
/// centres on integers).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClarityPlacement {
    pub u0: f32,
    pub du: f32,
    pub v0: f32,
    pub dv: f32,
    /// The base's [`ClarityBase::midtone`].
    pub midtone: f32,
}

impl ClarityPlacement {
    /// `f32` values in [`Self::uniform`].
    pub const UNIFORM_LEN: usize = 8;

    /// The shader's placement uniform: `[u0, du, v0, dv]`, then
    /// `[midtone, 0, 0, 0]`.
    pub fn uniform(&self) -> [f32; Self::UNIFORM_LEN] {
        [
            self.u0,
            self.du,
            self.v0,
            self.dv,
            self.midtone,
            0.0,
            0.0,
            0.0,
        ]
    }
}

/// A whole binned level in the spatial stage's log, `ℓ = log2(Y + floor)`
/// per block: what a [`ClarityBase`] is built from, kept so process 9's
/// Clarity ▸ Size (#172) can build a base at another scale without binning
/// the photo again.
#[derive(Clone, Debug, PartialEq)]
pub struct ClarityLevel {
    width: u32,
    height: u32,
    factor: u32,
    origin: (u32, u32),
    logs: Vec<f32>,
}

impl ClarityLevel {
    /// The level of `width × height` blocks of scene-linear RGB
    /// (row-major), each `factor` developed pixels on a side, block `(0,
    /// 0)` starting at developed pixel `origin`. `floor` is the sharpening
    /// log's floor, so `ℓ` is the spatial stage's own.
    pub fn from_binned(
        width: u32,
        height: u32,
        pixels: &[[f32; 3]],
        factor: u32,
        origin: (u32, u32),
        floor: f32,
    ) -> Self {
        assert_eq!(
            pixels.len(),
            width as usize * height as usize,
            "binned level size"
        );
        assert!(width > 0 && height > 0 && factor > 0, "empty binned level");
        let logs = pixels
            .iter()
            .map(|rgb| {
                let luma = rgb[0] * LUMINANCE[0] + rgb[1] * LUMINANCE[1] + rgb[2] * LUMINANCE[2];
                (luma.max(0.0) + floor).log2()
            })
            .collect();
        Self {
            width,
            height,
            factor,
            origin,
            logs,
        }
    }

    /// The base with about `cells_across` cells across the long edge
    /// ([`CLARITY_CELLS_ACROSS`] for every process before 9): cells of
    /// whole blocks, so nearby counts can give the same grid.
    pub fn base(&self, cells_across: u32) -> ClarityBase {
        ClarityBase::from_logs(
            self,
            Self::blocks_for(self.width, self.height, cells_across),
        )
    }

    /// The level's size in memory.
    pub fn bytes(&self) -> u64 {
        self.logs.len() as u64 * 4
    }

    /// The blocks per cell side a base of about `cells_across` cells uses:
    /// two counts with the same blocks build the same base.
    pub fn blocks(&self, cells_across: u32) -> u32 {
        Self::blocks_for(self.width, self.height, cells_across)
    }

    fn blocks_for(width: u32, height: u32, cells_across: u32) -> u32 {
        width.max(height).div_ceil(cells_across.max(1)).max(1)
    }
}

impl ClarityBase {
    /// Builds the base from a whole binned level: `width × height` blocks
    /// of scene-linear RGB (row-major), each `factor` developed pixels on a
    /// side, block `(0, 0)` starting at developed pixel `origin`. `floor`
    /// is the sharpening log's floor, so `ℓ` is the spatial stage's own.
    /// It has about [`CLARITY_CELLS_ACROSS`] cells across; see
    /// [`ClarityLevel::base`] for other sizes.
    pub fn from_binned(
        width: u32,
        height: u32,
        pixels: &[[f32; 3]],
        factor: u32,
        origin: (u32, u32),
        floor: f32,
    ) -> Self {
        ClarityLevel::from_binned(width, height, pixels, factor, origin, floor)
            .base(CLARITY_CELLS_ACROSS)
    }

    fn from_logs(level: &ClarityLevel, blocks: u32) -> Self {
        let (width, height) = (level.width, level.height);
        let (factor, origin, logs) = (level.factor, level.origin, &level.logs);
        let (cells_x, cells_y) = (width.div_ceil(blocks), height.div_ceil(blocks));
        // One cell row per task: each sums its own `blocks` level rows.
        let guide: Vec<f32> = crate::spatial::par_map(cells_y as usize, |cell_y| {
            let mut sums = vec![(0.0_f64, 0_u32); cells_x as usize];
            let rows =
                cell_y * blocks as usize..((cell_y + 1) * blocks as usize).min(height as usize);
            for row in logs[rows.start * width as usize..rows.end * width as usize]
                .chunks_exact(width as usize)
            {
                for (x, log) in row.iter().enumerate() {
                    let sum = &mut sums[x / blocks as usize];
                    sum.0 += f64::from(*log);
                    sum.1 += 1;
                }
            }
            sums.into_iter()
                .map(|(sum, count)| (sum / f64::from(count)) as f32)
                .collect::<Vec<f32>>()
        })
        .concat();
        let spatial: Vec<f32> = (0..=BASE_RADIUS)
            .map(|t| (-((t * t) as f32) / (2.0 * BASE_SPATIAL_SIGMA * BASE_SPATIAL_SIGMA)).exp())
            .collect();
        let range_scale = 0.5 / (BASE_RANGE_STOPS * BASE_RANGE_STOPS);
        let (w, h) = (cells_x as i32, cells_y as i32);
        let texels = crate::spatial::par_map(h as usize, |y| {
            let y = y as i32;
            (0..w)
                .map(move |x| (x, y))
                .map(|(x, y)| {
                    let centre = guide[(y * w + x) as usize];
                    let (mut weight_sum, mut sum) = (0.0_f32, 0.0_f32);
                    for dy in -BASE_RADIUS..=BASE_RADIUS {
                        let q = y + dy;
                        if q < 0 || q >= h {
                            continue;
                        }
                        for dx in -BASE_RADIUS..=BASE_RADIUS {
                            let p = x + dx;
                            if p < 0 || p >= w {
                                continue;
                            }
                            let other = guide[(q * w + p) as usize];
                            let difference = other - centre;
                            let weight = spatial[dx.unsigned_abs() as usize]
                                * spatial[dy.unsigned_abs() as usize]
                                * (-(difference * difference) * range_scale).exp();
                            weight_sum += weight;
                            sum += weight * other;
                        }
                    }
                    [centre, sum / weight_sum]
                })
                .collect::<Vec<[f32; 2]>>()
        })
        .concat();
        let mut sorted = guide.clone();
        sorted.sort_by(f32::total_cmp);
        let midtone = sorted[sorted.len() / 2];
        let cell = f64::from(blocks * factor);
        Self {
            width: cells_x,
            height: cells_y,
            origin: (f64::from(origin.0), f64::from(origin.1)),
            cell,
            texels,
            midtone,
        }
    }

    /// The grid size in cells.
    pub const fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Developed pixels per cell side.
    pub const fn cell(&self) -> f64 {
        self.cell
    }

    /// Per cell, row-major: the guide and the base, in stops of `ℓ`.
    pub fn texels(&self) -> &[[f32; 2]] {
        &self.texels
    }

    /// The median guide, in stops of `ℓ`.
    pub const fn midtone(&self) -> f32 {
        self.midtone
    }

    /// The placement of a plane whose pixel `(0, 0)` has its centre at
    /// developed-frame point `first`, with `step` developed pixels between
    /// neighbouring pixel centres on each axis.
    pub fn placement(&self, first: (f64, f64), step: (f64, f64)) -> ClarityPlacement {
        ClarityPlacement {
            u0: ((first.0 - self.origin.0) / self.cell - 0.5) as f32,
            du: (step.0 / self.cell) as f32,
            v0: ((first.1 - self.origin.1) / self.cell - 0.5) as f32,
            dv: (step.1 / self.cell) as f32,
            midtone: self.midtone,
        }
    }

    /// The base at cell coordinates `(u, v)` for a pixel whose smoothed
    /// `ℓ` is `guide`: the joint bilateral upsampling of the four nearest
    /// cells, with range weights `exp(−Δ² · guide_scale)`. Coordinates
    /// beyond the outer cell centres clamp to them.
    pub fn sample(&self, u: f32, v: f32, guide: f32, guide_scale: f32) -> f32 {
        let (w, h) = (self.width as i32, self.height as i32);
        let uc = u.clamp(0.0, (w - 1) as f32);
        let vc = v.clamp(0.0, (h - 1) as f32);
        let (i0, j0) = (uc.floor() as i32, vc.floor() as i32);
        let (i1, j1) = ((i0 + 1).min(w - 1), (j0 + 1).min(h - 1));
        let (fu, fv) = (uc - i0 as f32, vc - j0 as f32);
        let corners = [
            (i0, j0, (1.0 - fu) * (1.0 - fv)),
            (i1, j0, fu * (1.0 - fv)),
            (i0, j1, (1.0 - fu) * fv),
            (i1, j1, fu * fv),
        ];
        let (mut weight_sum, mut sum) = (0.0_f32, 0.0_f32);
        for (i, j, bilinear) in corners {
            let [cell_guide, base] = self.texels[(j * w + i) as usize];
            let difference = cell_guide - guide;
            let weight =
                bilinear * ((-(difference * difference) * guide_scale).exp() + CLARITY_GUIDE_FLOOR);
            weight_sum += weight;
            sum += weight * base;
        }
        sum / weight_sum
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level(width: u32, height: u32, f: impl Fn(u32, u32) -> f32) -> Vec<[f32; 3]> {
        (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .map(|(x, y)| [f(x, y); 3])
            .collect()
    }

    #[test]
    fn cells_cover_the_level_and_place_planes_in_developed_pixels() {
        let pixels = level(500, 300, |_, _| 0.18);
        let base = ClarityBase::from_binned(500, 300, &pixels, 4, (1, 2), 0.025);
        // 500 blocks across: 4 blocks per cell, 125 × 75 cells of 16 px.
        assert_eq!(base.dimensions(), (125, 75));
        assert_eq!(base.cell(), 16.0);
        let flat = (0.18_f32 + 0.025).log2();
        assert!((base.midtone() - flat).abs() < 1e-6);
        assert!(
            base.texels()
                .iter()
                .all(|t| (t[0] - flat).abs() < 1e-5 && (t[1] - flat).abs() < 1e-5)
        );
        // Cell (0, 0) spans developed pixels 1..17 × 2..18; its centre is
        // grid coordinate 0.
        let placement = base.placement((9.0, 10.0), (1.0, 2.0));
        assert!(placement.u0.abs() < 1e-6 && placement.v0.abs() < 1e-6);
        assert_eq!((placement.du, placement.dv), (1.0 / 16.0, 2.0 / 16.0));
        assert_eq!(placement.uniform()[4], base.midtone());
        assert!((base.sample(-3.0, 200.0, flat, 1.0) - flat).abs() < 1e-5);
    }

    #[test]
    fn the_base_keeps_to_its_side_of_a_strong_edge() {
        // Dark left half, bright right half (5 stops apart).
        let pixels = level(320, 160, |x, _| if x < 160 { 0.01 } else { 0.32 });
        let base = ClarityBase::from_binned(320, 160, &pixels, 4, (0, 0), 0.025);
        let (w, _) = base.dimensions();
        let dark = (0.01_f32 + 0.025).log2();
        let bright = (0.32_f32 + 0.025).log2();
        // The bilateral filter does not average across the edge.
        let row = &base.texels()[40 * w as usize..][..w as usize];
        assert!((row[w as usize / 2 - 1][1] - dark).abs() < 0.05);
        assert!((row[w as usize / 2][1] - bright).abs() < 0.05);
        // Halfway between the two cells at the edge, a dark pixel reads
        // the dark base and a bright one the bright base.
        let u = w as f32 / 2.0 - 0.5;
        let scale = 0.5 / (0.75 * 0.75);
        assert!((base.sample(u, 40.0, dark, scale) - dark).abs() < 0.05);
        assert!((base.sample(u, 40.0, bright, scale) - bright).abs() < 0.05);
        // With no range weight it is plain bilinear: the mean.
        let mean = base.sample(u, 40.0, dark, 0.0);
        assert!((mean - 0.5 * (dark + bright)).abs() < 0.05, "{mean}");
    }
}
