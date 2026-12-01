//! Effects ▸ Grain (#265): film grain as deterministic, classical noise.
//!
//! The grain is a luminance offset on the encoded display values, after
//! the Tone Curve and the painted post-crop vignette and before the 8-bit
//! encoding, so it sits on the finished picture as a print's grain does.
//! It is anchored in the developed (stored) frame, at full sensor
//! resolution: every view of a photo (the Develop view at any zoom, 1:1,
//! the thumbnails and the export) evaluates one field, only filtered for
//! its pixel size, so the grain never swims while panning or zooming and a
//! 1:1 view shows exactly the export's grain.
//!
//! The field is value noise: hashed values on a square lattice, smoothed by
//! a quadratic B-spline. The lattice's pitch is the grain size, in stored
//! pixels; Roughness adds a second, twice as coarse lattice, the clumping
//! that makes grain look irregular. Each lattice's values come from an
//! integer hash of the lattice point and the photo's seed, so a photo
//! always gets the same grain, in any process, on the CPU and the GPU.
//!
//! A drawn pixel larger than a stored pixel shows the average of the 1:1
//! grain under it, which a renderer cannot afford to sum per pixel.
//! Instead each lattice keeps its pattern while the pixels are no larger
//! than its cells and is then replaced, like a mipmap, by coarser lattices
//! of its own (pitch `p·2^k`, blended between the two around the pixel
//! size), always with the RMS the average would have ([`minified`]). At
//! 1:1 and closer the field is evaluated as it is, so a 1:1 view and a
//! full-size export show the same grain.
//!
//! The pixel size is each pixel's own: the map's local scale, `√|det J|`
//! of output (or screen) pixels to stored pixels at the pixel's centre.
//! Under an affine map that is one number for the frame; through a lens
//! or keystone warp it changes across the frame, and each pixel takes its
//! own ([`GrainPlans`]), so the grain at a stored point never depends on
//! what else the view shows: a pan keeps it, and a 1:1 view of a warped
//! photo shows the full-size export's grain.

/// The grain's RMS in encoded display units (`0..=1`) at Amount 100, on
/// mid grey, at 1:1: about 18 of 255 levels. Not calibrated against
/// Lightroom yet (#265).
pub const GRAIN_STRENGTH: f32 = 0.07;

/// The size of Size 0 and the doubling per [`SIZE_PER_OCTAVE`] of Size,
/// in stored pixels: Size 0 is one pixel, the default 25 about 1.5 and 100
/// about 5.7.
pub const SIZE_PER_OCTAVE: f32 = 40.0;

/// The RMS of a lattice's 1:1 field averaged over square pixels
/// `footprint` stored pixels wide tends to this times `pitch / footprint`
/// once the pixels are much larger than the cells, and is about
/// `(1 + (r / MINIFIED_AMPLITUDE)^MINIFIED_KNEE)^(-1 / MINIFIED_KNEE)`
/// of the field's at `r = footprint / pitch` (fitted to box averages of
/// the field: `the_minified_field_has_the_averaged_rms`).
pub const MINIFIED_AMPLITUDE: f32 = 1.7;
/// How sharply that RMS turns from flat to `1 / r`, see
/// [`MINIFIED_AMPLITUDE`].
pub const MINIFIED_KNEE: f32 = 1.8;

/// Floats in [`GrainField::uniform`]: `[strength, pitch, roughness,
/// footprint]`, then `[seed low, seed high, on, 0]`.
pub const GRAIN_UNIFORM_LEN: usize = 8;

/// The lattices a plan may blend: two per octave.
const MAX_LATTICES: usize = 4;

/// Coarser lattices than this many octaves above the grain show nothing a
/// pixel could (their amplitude is below a thousandth). `tiled.wgsl`
/// repeats it.
const MAX_LEVELS: f32 = 12.0;

/// `sqrt(3)`: the hashed values are uniform in `[-1, 1)`, of variance 1/3.
const UNIT_VARIANCE: f32 = 1.732_050_8;

/// The Grain controls in Lightroom's units: Amount `0..=100` (0 is off),
/// Size `0..=100` and Roughness `0..=100`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grain {
    pub amount: f32,
    pub size: f32,
    pub roughness: f32,
}

impl Grain {
    pub const OFF: Self = Self {
        amount: 0.0,
        size: 25.0,
        roughness: 50.0,
    };

    pub fn is_active(&self) -> bool {
        self.amount > 0.0 && self.amount.is_finite()
    }

    /// The field over one photo, `seed` its identity; `None` while off.
    pub fn field(&self, seed: u32) -> Option<GrainField> {
        self.is_active().then(|| {
            let size = finite_or(self.size, Self::OFF.size).clamp(0.0, 100.0);
            let roughness = finite_or(self.roughness, Self::OFF.roughness).clamp(0.0, 100.0);
            GrainField {
                strength: self.amount.min(100.0) / 100.0 * GRAIN_STRENGTH,
                pitch: (size / SIZE_PER_OCTAVE).exp2(),
                roughness: roughness / 100.0,
                seed,
            }
        })
    }
}

impl Default for Grain {
    fn default() -> Self {
        Self::OFF
    }
}

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

/// A photo's grain in its developed (stored) frame: the strength in
/// encoded units, the fine lattice's pitch in stored pixels, the coarse
/// lattice's weight (`0..=1`) and the photo's seed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GrainField {
    pub strength: f32,
    pub pitch: f32,
    pub roughness: f32,
    pub seed: u32,
}

impl GrainField {
    /// The field for pixels `footprint` stored pixels wide (1 at 1:1, 4
    /// for an export at a quarter of the photo's width).
    pub fn plan(&self, footprint: f64) -> GrainPlan {
        let footprint = if footprint.is_finite() && footprint > 0.0 {
            footprint as f32
        } else {
            1.0
        };
        let mut lattices = [Lattice::NONE; MAX_LATTICES];
        let mut count = 0;
        let rough = self.roughness;
        let mix = (1.0 + rough * rough).sqrt();
        let octaves = [(self.pitch, 1.0), (self.pitch * 2.0, rough)];
        for (octave, (pitch, weight)) in octaves.into_iter().enumerate() {
            if weight <= 0.0 {
                continue;
            }
            let weight = weight / mix * minified(pitch, footprint);
            if footprint <= pitch {
                lattices[count] = Lattice::new(pitch, weight, self.seed, octave, 0);
                count += 1;
                continue;
            }
            let level = (footprint / pitch).log2().min(MAX_LEVELS);
            let below = level.floor();
            let t = level - below;
            let blend = ((1.0 - t) * (1.0 - t) + t * t).sqrt();
            let below_level = below as u32;
            for (step, share) in [(0, 1.0 - t), (1, t)] {
                let level = below_level + step;
                lattices[count] = Lattice::new(
                    pitch * (level as f32).exp2(),
                    weight * share / blend,
                    self.seed,
                    octave,
                    level,
                );
                count += 1;
            }
        }
        GrainPlan {
            strength: self.strength,
            lattices,
            count,
        }
    }
}

impl GrainField {
    /// The shader's uniform (see [`GRAIN_UNIFORM_LEN`]; all zeros is off),
    /// which plans like [`Self::plan`] at each pixel: for pixels all
    /// `footprint` stored pixels wide, or, with `None`, each pixel's own,
    /// which the shader measures on its map (a warp).
    pub fn uniform(&self, footprint: Option<f64>) -> [f32; GRAIN_UNIFORM_LEN] {
        let footprint = footprint.map_or(0.0, |footprint| {
            if footprint.is_finite() && footprint > 0.0 {
                footprint as f32
            } else {
                1.0
            }
        });
        [
            self.strength,
            self.pitch,
            self.roughness,
            footprint,
            (self.seed & 0xffff) as f32,
            (self.seed >> 16) as f32,
            1.0,
            0.0,
        ]
    }
}

/// A view's grain: one plan when all its pixels have the same footprint
/// (an affine map), else the field, planned at each pixel for its own
/// footprint (a warp).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GrainPlans {
    Uniform(GrainPlan),
    PerPixel(GrainField),
}

impl GrainPlans {
    /// The plans for pixels `footprint` stored pixels wide, or (`None`)
    /// each its own.
    pub fn new(field: GrainField, footprint: Option<f64>) -> Self {
        match footprint {
            Some(footprint) => Self::Uniform(field.plan(footprint)),
            None => Self::PerPixel(field),
        }
    }

    /// The plan at a pixel; `footprint` measures its footprint and is only
    /// called per pixel.
    pub fn at(&self, footprint: impl FnOnce() -> f64) -> GrainPlan {
        match self {
            Self::Uniform(plan) => *plan,
            Self::PerPixel(field) => field.plan(footprint()),
        }
    }
}

/// The RMS of a lattice of `pitch` averaged over pixels `footprint`
/// stored pixels wide, relative to the 1:1 field's: 1 at 1:1 and closer.
fn minified(pitch: f32, footprint: f32) -> f32 {
    let rms = |footprint: f32| {
        let r = footprint / pitch / MINIFIED_AMPLITUDE;
        (1.0 + r.powf(MINIFIED_KNEE)).powf(-1.0 / MINIFIED_KNEE)
    };
    if footprint <= 1.0 {
        1.0
    } else {
        rms(footprint) / rms(1.0)
    }
}

/// One hashed lattice: its pitch in stored pixels, its weight in the sum
/// and its own seed.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Lattice {
    pitch: f32,
    weight: f32,
    seed: u32,
}

impl Lattice {
    const NONE: Self = Self {
        pitch: 1.0,
        weight: 0.0,
        seed: 0,
    };

    fn new(pitch: f32, weight: f32, seed: u32, octave: usize, level: u32) -> Self {
        Self {
            pitch,
            weight,
            seed: mix32(seed ^ mix32(octave as u32 * 64 + level + 1)),
        }
    }

    /// The smoothed, unit-variance value noise at a stored point.
    fn at(&self, stored: (f64, f64)) -> f32 {
        let pitch = f64::from(self.pitch);
        let (x, tx) = cell(stored.0 / pitch);
        let (y, ty) = cell(stored.1 / pitch);
        let (wx, wy) = (weights(tx), weights(ty));
        let mut sum = 0.0;
        for (row, wy) in wy.iter().enumerate() {
            let mut along = 0.0;
            for (column, wx) in wx.iter().enumerate() {
                along += wx * value(x + column as i32 - 1, y + row as i32 - 1, self.seed);
            }
            sum += wy * along;
        }
        sum * UNIT_VARIANCE / (squares(wx) * squares(wy)).sqrt()
    }
}

/// The lattice node nearest `u` and where `u` is between the midpoints
/// around it, `0..1`.
fn cell(u: f64) -> (i32, f32) {
    let shifted = u + 0.5;
    let node = shifted.floor();
    (node as i32, (shifted - node) as f32)
}

/// The quadratic B-spline's weights of the nodes before, at and after the
/// nearest one.
fn weights(t: f32) -> [f32; 3] {
    let centre = t - 0.5;
    [
        (1.0 - t) * (1.0 - t) * 0.5,
        0.75 - centre * centre,
        t * t * 0.5,
    ]
}

/// The weights' sum of squares: the smoothed field's variance where the
/// values have variance 1, which [`Lattice::at`] divides out so the
/// variance is the same everywhere, not lower between the nodes.
fn squares(weights: [f32; 3]) -> f32 {
    weights.iter().map(|weight| weight * weight).sum()
}

/// MurmurHash3's 32-bit finaliser (public domain): every input bit flips
/// each output bit with probability about one half.
pub const fn mix32(mut hash: u32) -> u32 {
    hash ^= hash >> 16;
    hash = hash.wrapping_mul(0x85eb_ca6b);
    hash ^= hash >> 13;
    hash = hash.wrapping_mul(0xc2b2_ae35);
    hash ^ (hash >> 16)
}

/// The lattice value at node `(x, y)`: uniform in `[-1, 1)`, from the
/// hash's top 24 bits, so it is exact in `f32` on the CPU and the GPU.
fn value(x: i32, y: i32, seed: u32) -> f32 {
    let hash =
        mix32(seed ^ (x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841));
    (hash >> 8) as f32 * (2.0 / 16_777_216.0) - 1.0
}

/// The grain at one pixel size: the lattices to sum and their weights.
/// The CPU twin of `grain_noise` and `grain` in `tiled.wgsl`, which plan
/// from [`GrainField::uniform`] at each pixel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GrainPlan {
    strength: f32,
    lattices: [Lattice; MAX_LATTICES],
    count: usize,
}

impl GrainPlan {
    /// The noise at a stored point, before the strength: RMS 1 at 1:1.
    pub fn noise_at(&self, stored: (f64, f64)) -> f32 {
        self.lattices[..self.count]
            .iter()
            .map(|lattice| lattice.weight * lattice.at(stored))
            .sum()
    }

    /// The grain on encoded display values: one offset on every channel,
    /// at full strength on mid grey and fading towards black and white,
    /// where film's grain is not seen either.
    pub fn apply(&self, shown: [f32; 3], stored: (f64, f64)) -> [f32; 3] {
        let luma = (crate::LUMINANCE[0] * shown[0]
            + crate::LUMINANCE[1] * shown[1]
            + crate::LUMINANCE[2] * shown[2])
            .clamp(0.0, 1.0);
        let offset = self.strength * tonal_weight(luma) * self.noise_at(stored);
        shown.map(|channel| (channel + offset).clamp(0.0, 1.0))
    }
}

/// How much of the grain a luma shows: 1 on mid grey, 0 on black and
/// white.
fn tonal_weight(luma: f32) -> f32 {
    (4.0 * luma * (1.0 - luma)).max(0.0).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEED: u32 = 0x5eed_1234;

    fn field(size: f32, roughness: f32) -> GrainField {
        Grain {
            amount: 50.0,
            size,
            roughness,
        }
        .field(SEED)
        .expect("on")
    }

    fn rms(values: &[f32]) -> f32 {
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        (values.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / values.len() as f32).sqrt()
    }

    /// The noise on a `size`² grid of pixels `footprint` stored pixels
    /// wide, at their centres.
    fn grid(plan: &GrainPlan, size: usize, footprint: f64, origin: (f64, f64)) -> Vec<f32> {
        (0..size * size)
            .map(|index| {
                let (x, y) = ((index % size) as f64, (index / size) as f64);
                plan.noise_at((
                    origin.0 + (x + 0.5) * footprint,
                    origin.1 + (y + 0.5) * footprint,
                ))
            })
            .collect()
    }

    #[test]
    fn off_has_no_field() {
        assert!(Grain::OFF.field(SEED).is_none());
        assert!(
            Grain {
                amount: f32::NAN,
                ..Grain::OFF
            }
            .field(SEED)
            .is_none()
        );
    }

    #[test]
    fn the_hash_is_exact_in_f32_and_spread() {
        let mut sum = 0.0_f64;
        let mut squares = 0.0_f64;
        let count = 200_000;
        for index in 0..count {
            let value = value(index % 400 - 200, index / 400 - 250, SEED);
            assert!((-1.0..1.0).contains(&value));
            sum += f64::from(value);
            squares += f64::from(value) * f64::from(value);
        }
        let mean = sum / f64::from(count);
        let variance = squares / f64::from(count) - mean * mean;
        assert!(mean.abs() < 0.01, "{mean}");
        assert!((variance - 1.0 / 3.0).abs() < 0.01, "{variance}");
        // Neighbouring nodes are uncorrelated.
        let pairs: f64 = (0..count)
            .map(|index| {
                let (x, y) = (index % 400, index / 400);
                f64::from(value(x, y, SEED)) * f64::from(value(x + 1, y, SEED))
            })
            .sum::<f64>()
            / f64::from(count);
        assert!(pairs.abs() < 0.005, "{pairs}");
    }

    #[test]
    fn the_noise_is_deterministic_per_seed() {
        let plan = field(25.0, 50.0).plan(1.0);
        let again = field(25.0, 50.0).plan(1.0);
        let other = GrainField {
            seed: SEED + 1,
            ..field(25.0, 50.0)
        }
        .plan(1.0);
        let a = grid(&plan, 32, 1.0, (100.0, 200.0));
        assert_eq!(a, grid(&again, 32, 1.0, (100.0, 200.0)));
        let b = grid(&other, 32, 1.0, (100.0, 200.0));
        assert_ne!(a, b);
    }

    #[test]
    fn the_noise_has_unit_rms_at_one_to_one_for_every_size_and_roughness() {
        for size in [0.0, 25.0, 50.0, 100.0] {
            for roughness in [0.0, 50.0, 100.0] {
                let plan = field(size, roughness).plan(1.0);
                let rms = rms(&grid(&plan, 256, 1.0, (0.0, 0.0)));
                assert!((rms - 1.0).abs() < 0.08, "{size} {roughness} {rms}");
            }
        }
    }

    /// The variance is the same between the lattice's nodes as on them:
    /// no grid shows in the grain's strength.
    #[test]
    fn the_variance_does_not_follow_the_lattice() {
        let plan = field(100.0, 0.0).plan(1.0);
        let pitch = f64::from(field(100.0, 0.0).pitch);
        let at = |phase: f64| {
            let values: Vec<f32> = (0..40_000)
                .map(|index| {
                    let (x, y) = (f64::from(index % 200), f64::from(index / 200));
                    plan.noise_at(((x + phase) * pitch, (y + phase) * pitch))
                })
                .collect();
            rms(&values)
        };
        let (node, between) = (at(0.0), at(0.5));
        assert!((node - between).abs() < 0.03, "{node} {between}");
    }

    /// Larger sizes are coarser: the correlation between neighbouring
    /// pixels grows with Size.
    #[test]
    fn size_coarsens_the_grain() {
        let correlation = |size: f32| {
            let plan = field(size, 0.0).plan(1.0);
            let values = grid(&plan, 200, 1.0, (0.0, 0.0));
            let pairs: f32 = values
                .chunks(200)
                .flat_map(|row| row.windows(2).map(|pair| pair[0] * pair[1]))
                .sum::<f32>()
                / (200.0 * 199.0);
            pairs / rms(&values).powi(2)
        };
        let (fine, default, coarse) = (correlation(0.0), correlation(25.0), correlation(100.0));
        assert!(
            fine < default && default < coarse,
            "{fine} {default} {coarse}"
        );
        assert!(coarse > 0.8, "{coarse}");
    }

    /// A pixel larger than the grain shows the average of the 1:1 grain
    /// under it: the minified field's RMS is the box-averaged field's.
    #[test]
    fn the_minified_field_has_the_averaged_rms() {
        for (size, roughness) in [(0.0, 0.0), (25.0, 50.0), (60.0, 100.0)] {
            let grain = field(size, roughness);
            let fine = grain.plan(1.0);
            for factor in [2_usize, 4, 8, 16] {
                let side = 48;
                let averaged: Vec<f32> = (0..side * side)
                    .map(|block| {
                        let (bx, by) = (block % side, block / side);
                        let mut sum = 0.0;
                        for j in 0..factor {
                            for i in 0..factor {
                                sum += fine.noise_at((
                                    (bx * factor + i) as f64 + 0.5,
                                    (by * factor + j) as f64 + 0.5,
                                ));
                            }
                        }
                        sum / (factor * factor) as f32
                    })
                    .collect();
                let minified = grain.plan(factor as f64);
                let drawn = grid(&minified, 96, factor as f64, (0.0, 0.0));
                let (want, got) = (rms(&averaged), rms(&drawn));
                assert!(
                    (got / want - 1.0).abs() < 0.15,
                    "size {size} roughness {roughness} ×{factor}: averaged {want}, minified {got}"
                );
            }
        }
    }

    /// Zooming changes the minified field continuously, so it fades
    /// between levels rather than jumping, and at 1:1 and closer it is the
    /// full-resolution field itself.
    #[test]
    fn the_field_is_continuous_in_the_footprint() {
        let grain = field(25.0, 50.0);
        let at = (1234.5, 987.25);
        assert_eq!(grain.plan(0.25).noise_at(at), grain.plan(1.0).noise_at(at));
        let mut last = grain.plan(1.0).noise_at(at);
        for step in 1..=400 {
            let footprint = 1.0 + f64::from(step) * 0.05;
            let now = grain.plan(footprint).noise_at(at);
            assert!((now - last).abs() < 0.15, "{footprint}: {last} → {now}");
            last = now;
        }
    }

    #[test]
    fn grain_spares_black_and_white_and_offsets_every_channel_alike() {
        let plan = field(25.0, 50.0).plan(1.0);
        for stored in [(10.5, 20.5), (11.5, 20.5), (300.5, 7.5)] {
            assert_eq!(plan.apply([0.0; 3], stored), [0.0; 3]);
            assert_eq!(plan.apply([1.0; 3], stored), [1.0; 3]);
            let grey = plan.apply([0.4, 0.5, 0.6], stored);
            let offset = grey[1] - 0.5;
            assert!((grey[0] - 0.4 - offset).abs() < 1e-6);
            assert!((grey[2] - 0.6 - offset).abs() < 1e-6);
        }
    }

    #[test]
    fn the_uniform_carries_the_field_and_the_footprint() {
        let grain = field(25.0, 50.0);
        let uniform = grain.uniform(Some(4.0));
        assert_eq!(uniform[..4], [0.5 * GRAIN_STRENGTH, grain.pitch, 0.5, 4.0]);
        assert_eq!(uniform[4] as u32 | ((uniform[5] as u32) << 16), SEED);
        assert_eq!(uniform[6], 1.0);
        // Each pixel its own: 0; a nonsensical footprint is 1:1.
        assert_eq!(grain.uniform(None)[3], 0.0);
        assert_eq!(grain.uniform(Some(f64::NAN))[3], 1.0);
    }

    /// A view's plans: one for every pixel, or each pixel's own, which is
    /// the 1:1 plan wherever the pixels are no larger than stored pixels.
    #[test]
    fn per_pixel_plans_follow_each_footprint() {
        let grain = field(0.0, 50.0);
        let uniform = GrainPlans::new(grain, Some(2.0));
        assert_eq!(uniform.at(|| unreachable!()), grain.plan(2.0));
        let each = GrainPlans::new(grain, None);
        assert_eq!(each.at(|| 3.0), grain.plan(3.0));
        for footprint in [0.0, 0.4, 0.999, 1.0] {
            assert_eq!(each.at(|| footprint), grain.plan(1.0));
        }
        assert_ne!(each.at(|| 1.5), grain.plan(1.0));
    }
}
