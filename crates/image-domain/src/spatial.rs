//! The spatial stage (process 6, #55): luminance sharpening and
//! edge-aware, ISO-scaled chroma noise reduction. The sharpening is the
//! user's Detail ▸ Sharpening controls (#127, [`SharpeningControls`]),
//! whose defaults are process 6's fixed default detail exactly.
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
//!    limited (halos), and the pixel is scaled by `2^(amount · m · D')`.
//!
//! The edge mask `m` (#127's Masking, 1 everywhere while it is off) is the
//! smoothstep of the local contrast `e`: the Gaussian-weighted standard
//! deviation of `ℓ` around the pixel, `√(E[ℓ²] − E[ℓ]²)`. On a ramp `e` is
//! the window's σ times the gradient magnitude, so it is a smoothed
//! gradient magnitude that separates into the same two passes (the row pass
//! keeps the windowed moments `E[ℓ]` and `E[ℓ²]`). Its thresholds are in
//! units of the capture's expected luminance noise, which grows with ISO.
//!
//! Luminance is not changed by the chroma average (each `d` has zero
//! luminance, and so has their weighted mean), and sharpening scales whole
//! pixels, so hue is kept. Taps outside the plane are dropped and the
//! weights renormalised.
//!
//! Texture and Clarity (#128, [`PresenceControls`]) add two bands of local
//! contrast to the same stops. They are off by default, and a kernel
//! without them runs exactly the code above (on the GPU, the same entry
//! points); with either on, the "rich" passes run:
//!
//! - **Texture** is a second difference of Gaussians of `ℓ`: the fine blur
//!   (σ = [`Texture::fine_sigma`]) less the coarse one
//!   (σ = [`Texture::coarse_sigma`], within the 12-pixel reach), so it
//!   leaves the finest detail to sharpening. It is softly limited,
//!   `T' = T / √(1 + (T / limit)²)`, and adds `amount · T'` stops.
//! - **Clarity** compares the coarse blur with the photo's low-resolution
//!   [`ClarityBase`] (radii of tens to hundreds of developed pixels, which
//!   no tile halo carries): `C = coarse − base`, limited the same way and
//!   weighted towards the midtones by `exp(−(base − midtone)² / 2σ²)`. The
//!   base is sampled edge-aware, and Clarity fades where the coarse blur
//!   itself straddles an edge (`ℓ` far from it), so strong edges draw no
//!   halo and are not softened.
//!
//! Both scale whole pixels like sharpening; the masking only applies to
//! sharpening, and the detail preview shows all three.
//!
//! Process 9 (#172, #152, [`SpatialLook::BASE_V9`]) changes the bands, not
//! the passes before them:
//!
//! - The coarse band carries its window's second moment as well as its
//!   mean, and both come from a plane of half the level's resolution
//!   (`2 × 2` cells, a Gaussian there, bilinear back) wherever the coarse
//!   radius is two level pixels or more; the variances add up to the
//!   full-resolution band's ([`CoarseBand::Moments`]). Its local variance
//!   `v = E[ℓ²] − E[ℓ]²` tells detail from noise: `σ_n`, the edge mask's
//!   ISO noise model, scaled by `√level_scale` for planes that averaged
//!   pixels away.
//! - **Texture** is gated like a Wiener (Lee 1980) shrinkage,
//!   `T · v / (v + (k · σ_n)²)` with `k` from Texture ▸ Threshold, so the
//!   band's grain is not amplified where nothing stands out from the noise.
//! - **Clarity** compares a locally adaptive signal with its base,
//!   `coarse + a · (fine − coarse)` with `a = min(a_max, v / (v + (k ·
//!   σ_n)²))`: a one-step Lee (or guided, He et al. 2013) filter, which
//!   follows thin detail instead of smearing it into the coarse blur, so
//!   Clarity no longer paints a ghost beside it. Clarity ▸ Size scales the
//!   base's cells ([`Clarity::size`]).

use crate::brush::RasterKey;
use crate::defringe::{DefringeControls, DefringeKernel};
use crate::local::{MAX_MASKS, MAX_PARTS, MaskField, MaskFields, PART_FLOATS, RangeScene};
use crate::local_contrast::{CLARITY_CELLS_ACROSS, ClarityBase, ClarityPlacement};
use crate::noise_reduction::{
    LuminanceNoiseReduction, NoiseReductionControls, NoiseReductionKernel,
};
use crate::{EditParameters, LUMINANCE, ProcessVersion};

/// The furthest a [`SpatialKernel`] reaches, in level pixels per axis.
pub const MAX_KERNEL_RADIUS: u32 = 12;
/// Tap slots per kernel (radius 0..=12, padded to whole `vec4`s).
pub const KERNEL_TAPS: usize = 16;
/// `f32` values in [`SpatialKernel::uniform`].
pub const SPATIAL_UNIFORM_LEN: usize = 3 * KERNEL_TAPS + 12;
/// `f32` values in [`SpatialKernel::rich_uniform`] (#128).
pub const RICH_UNIFORM_LEN: usize = 2 * KERNEL_TAPS + 16;
/// The narrowest edge-mask window, in level pixels: below one pixel the
/// local contrast of a coarse level would no longer see its edges.
pub const MIN_MASK_LEVEL_SIGMA: f64 = 1.0;
/// Values in [`SpatialLook::key_bits`].
pub const SPATIAL_KEY_BITS: usize = 42;
/// The coarsest a [`CoarseBand::Moments`] band's half-resolution Gaussian
/// reaches, in half-resolution pixels: with the cell and the bilinear
/// read back, `2 · 5 + 2` level pixels, [`MAX_KERNEL_RADIUS`].
pub const HALF_COARSE_RADIUS: u32 = (MAX_KERNEL_RADIUS - 2) / 2;

/// The Detail ▸ Sharpening controls (#127), in slider units. The defaults
/// reproduce [`SpatialLook::BASE_V6`] bit for bit; see
/// [`SpatialLook::with_sharpening`] for what each one sets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SharpeningControls {
    /// `0..=150`: the detail gain, 40 being process 6's default.
    pub amount: f32,
    /// `0.5..=3.0`: the blur radius, in developed (image) pixels.
    pub radius: f32,
    /// `0..=100`: low values suppress halos on strong edges; high values
    /// emphasise fine, low-contrast detail.
    pub detail: f32,
    /// `0..=100`: 0 sharpens everywhere; higher values only sharpen
    /// edges whose local contrast stands out from the noise.
    pub masking: f32,
}

impl SharpeningControls {
    pub const DEFAULT: Self = Self {
        amount: 40.0,
        radius: 1.0,
        detail: 25.0,
        masking: 0.0,
    };
    pub const AMOUNT_MAX: f32 = 150.0;
    pub const RADIUS_MIN: f32 = 0.5;
    pub const RADIUS_MAX: f32 = 3.0;
    pub const DETAIL_MAX: f32 = 100.0;
    pub const MASKING_MAX: f32 = 100.0;

    pub fn is_default(&self) -> bool {
        *self == Self::DEFAULT
    }
}

impl Default for SharpeningControls {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The Detail ▸ Presence controls (#128), in slider units. Texture and
/// Clarity are `-100..=100`: at 0 (the default) each is off and the stage
/// is exactly what it is without them; see [`SpatialLook::with_presence`].
/// Texture ▸ Threshold and Clarity ▸ Size (#172) are `0..=100` and only
/// apply from process 9 on ([`SpatialLook::with_presence_detail`]); their
/// defaults (50) are process 9's own look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PresenceControls {
    /// Medium-scale local contrast: positive brings out surface detail,
    /// negative smooths it (skin) without touching the finest detail.
    pub texture: f32,
    /// Large-scale, midtone-weighted local contrast: positive adds depth
    /// and punch, negative softens.
    pub clarity: f32,
    /// How much of Texture's band counts as noise: 0 enhances all of it
    /// (as before process 9), higher values leave more of the grain alone.
    pub texture_threshold: f32,
    /// How wide Clarity's "local" is: low values work on smaller areas,
    /// high values on larger ones.
    pub clarity_size: f32,
}

impl PresenceControls {
    pub const DEFAULT: Self = Self {
        texture: 0.0,
        clarity: 0.0,
        texture_threshold: 50.0,
        clarity_size: 50.0,
    };
    pub const MIN: f32 = -100.0;
    pub const MAX: f32 = 100.0;
    /// The range of Texture ▸ Threshold and Clarity ▸ Size.
    pub const DETAIL_MIN: f32 = 0.0;
    pub const DETAIL_MAX: f32 = 100.0;

    pub fn is_default(&self) -> bool {
        *self == Self::DEFAULT
    }
}

impl Default for PresenceControls {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// A greyscale view of the sharpening instead of the photo (#127's
/// Alt/Option-drag): a viewport display mode, never exported.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum SpatialPreview {
    #[default]
    Off,
    /// The edge mask: white where pixels are sharpened, black where
    /// Masking protects them.
    Mask,
    /// The sharpening applied, `0.5 + amount · m · D'` (stops) on mid
    /// grey: lighter where pixels are brightened, darker where darkened.
    Detail,
    /// Luminance noise reduction's mask (#321): white where noise is
    /// smoothed, black where detail is kept.
    Noise,
}

impl SpatialPreview {
    pub const fn code(self) -> u32 {
        match self {
            Self::Off => 0,
            Self::Mask => 1,
            Self::Detail => 2,
            Self::Noise => 3,
        }
    }
}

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
    /// Detail ▸ Noise Reduction ▸ Colour (#321) as `C / 25`, 1 before
    /// process 17 and at the default; 0 is off. Below 1 it scales the
    /// automatic radius; above, it widens it linearly towards
    /// [`Self::MAX_SCALED_SIGMA`], reached at 4 (Colour 100), so the whole
    /// slider does something at every ISO.
    pub scale: f32,
    /// Colour ▸ Smoothness (#321): the kernel's shape, `−1..=1`; 0 is the
    /// Gaussian ([`NoiseReductionControls::colour_shape`]).
    pub smoothness: f32,
}

impl ChromaNoiseReduction {
    /// The widest radius Colour (#321) sets, in developed pixels; the taps
    /// stay within [`MAX_KERNEL_RADIUS`] level pixels.
    pub const MAX_SCALED_SIGMA: f32 = 6.0;

    pub const BASE_ISO: u32 = 100;

    /// The radius for a capture `iso` (`None`: unknown, treated as base).
    pub fn sigma_for(&self, iso: Option<u32>) -> f32 {
        let stops = iso.map_or(0.0, |iso| {
            (iso.max(1) as f32 / Self::BASE_ISO as f32).log2().max(0.0)
        });
        let sigma = (self.sigma + self.sigma_per_stop * stops).clamp(0.0, self.max_sigma);
        if self.scale == 1.0 {
            sigma
        } else if self.scale < 1.0 {
            sigma * self.scale.max(0.0)
        } else {
            let t = ((self.scale - 1.0) / 3.0).min(1.0);
            sigma + t * (Self::MAX_SCALED_SIGMA - sigma).max(0.0)
        }
    }

    /// The chroma average's taps at `sigma` level pixels: the Gaussian, or
    /// with [`Self::smoothness`] blended with one twice (or half) as wide.
    pub fn taps(&self, sigma: f64) -> ([f32; KERNEL_TAPS], u32) {
        let (taps, radius) = gaussian_taps(sigma);
        if self.smoothness == 0.0 || radius == 0 {
            return (taps, radius);
        }
        let t = self.smoothness.abs().min(1.0);
        let other = if self.smoothness > 0.0 { 2.0 } else { 0.5 };
        let (wide, wide_radius) = gaussian_taps(sigma * other);
        let mut blended = [0.0; KERNEL_TAPS];
        for (i, tap) in blended.iter_mut().enumerate() {
            *tap = (1.0 - t) * taps[i] + t * wide[i];
        }
        (blended, radius.max(wide_radius))
    }
}

/// The edge mask that keeps sharpening off flat areas and noise (#127).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeMask {
    /// `0` (off: every pixel is sharpened) to `1`.
    pub strength: f32,
    /// The local-contrast window's Gaussian radius in developed pixels.
    pub sigma: f32,
    /// The expected luminance noise, in stops of `log2(Y + floor)`, at
    /// [`ChromaNoiseReduction::BASE_ISO`]; it grows by √2 per ISO stop.
    pub noise: f32,
    /// At full strength, pixels whose local contrast is below
    /// `threshold / 2` noise units are not sharpened and those above
    /// `3 · threshold / 2` are fully; the window scales with `strength`.
    pub threshold: f32,
    /// Process 11's automatic mask (#176): above base ISO, whatever the
    /// strength, the mask is at least the one centred on `auto` times the
    /// noise the ISO adds to base ISO's, `noise · √(2^stops − 1)`, which
    /// on a coarser level averaging pixels away lowers about as
    /// `√level_scale`, as for Texture's gate (#172); 0 is off. At base ISO
    /// it adds nothing.
    pub auto: f32,
}

impl EdgeMask {
    /// The window of the mask at sharpening radius `sigma`: wide enough to
    /// cover the halo the unsharp mask draws beside an edge.
    pub fn sigma_for(sharpen_sigma: f32) -> f32 {
        sharpen_sigma + 0.6
    }

    /// The local contrast (stops) below which nothing is sharpened and
    /// above which everything is, for a capture at `iso`, at 1:1. Both are 0
    /// while the mask is off.
    pub fn thresholds(&self, iso: Option<u32>) -> (f32, f32) {
        self.thresholds_at(iso, 1.0)
    }

    /// [`Self::thresholds`] on a level `level_scale` level pixels per
    /// developed pixel. Only [`Self::auto`] (process 11) follows the level.
    pub fn thresholds_at(&self, iso: Option<u32>, level_scale: f64) -> (f32, f32) {
        let stops = iso_stops(iso);
        let chosen = if self.strength > 0.0 {
            self.strength * self.threshold * self.noise * (0.5 * stops).exp2()
        } else {
            0.0
        };
        let centre = if self.auto > 0.0 {
            let added = (stops.exp2() - 1.0).max(0.0).sqrt();
            let level = (level_scale.clamp(0.0, 1.0) as f32).sqrt();
            chosen.max(self.auto * self.noise * added * level)
        } else {
            chosen
        };
        if centre <= 0.0 {
            return (0.0, 0.0);
        }
        (0.5 * centre, 1.5 * centre)
    }
}

/// Texture (#128): a medium band of log-luminance detail.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Texture {
    /// Gain on the band: `T` stops of it become `(1 + amount) · T`; `-1`
    /// removes it, `0` is off.
    pub amount: f32,
    /// The band's fine and coarse Gaussian radii, in developed pixels.
    pub fine_sigma: f32,
    pub coarse_sigma: f32,
    /// The soft limit on the band, in stops.
    pub limit: f32,
    /// The noise gate (#172): the band is scaled by `v / (v + (threshold ·
    /// σ_n)²)`, `v` the coarse window's variance and `σ_n` the capture's
    /// noise; 0 is ungated. Only a [`CoarseBand::Moments`] look has `v`.
    pub threshold: f32,
}

/// Clarity (#128): large-scale, midtone-weighted local contrast against
/// the photo's [`ClarityBase`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clarity {
    /// Gain on the difference from the base; `0` is off.
    pub amount: f32,
    /// The soft limit on the difference, in stops.
    pub limit: f32,
    /// The midtone weight's Gaussian radius, in stops around the photo's
    /// median `ℓ`.
    pub midtone_sigma: f32,
    /// The edge-aware upsampling's range, in stops.
    pub guide_range: f32,
    /// Clarity fades as `exp(−(ℓ − coarse)² / 2 · edge_range²)`: where the
    /// coarse blur straddles a strong edge, it is not the pixel's tone.
    pub edge_range: f32,
    /// The adaptive signal (#172): Clarity compares `coarse + a · (fine −
    /// coarse)` with the base, `a = min(adaptive_max, v / (v + (adaptive ·
    /// σ_n)²))`; 0 compares the coarse blur itself. Only a
    /// [`CoarseBand::Moments`] look has `v`.
    pub adaptive: f32,
    pub adaptive_max: f32,
    /// The base's scale (#172): about [`CLARITY_CELLS_ACROSS`]` / size`
    /// cells across the photo.
    pub size: f32,
}

impl Clarity {
    /// The cells across the photo's long edge its base has.
    pub fn cells_across(&self) -> u32 {
        (CLARITY_CELLS_ACROSS as f32 / self.size).round().max(1.0) as u32
    }
}

/// How the bands get their coarse blur.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CoarseBand {
    /// Processes 6 and 7: a Gaussian of `ℓ` at the level's resolution, in
    /// the rich passes themselves.
    Full,
    /// Process 9 (#152, #172): the window's mean and second moment of `ℓ`
    /// from their own passes, at half the level's resolution where the
    /// coarse radius allows it.
    Moments,
}

/// The local terms (#198, step 4) a look runs somewhere on the photo:
/// Texture or Clarity from a mask, whatever the global control's value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LocalTerms {
    pub texture: bool,
    pub clarity: bool,
}

impl LocalTerms {
    pub const NONE: Self = Self {
        texture: false,
        clarity: false,
    };

    pub const fn any(&self) -> bool {
        self.texture || self.clarity
    }
}

/// What a process's spatial stage does, in developed-frame units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpatialLook {
    pub sharpening: Sharpening,
    pub chroma: ChromaNoiseReduction,
    pub mask: EdgeMask,
    pub texture: Texture,
    pub clarity: Clarity,
    pub coarse: CoarseBand,
    /// Lens ▸ Defringe (#173), the stage's pre-pass; off in every base.
    pub defringe: DefringeControls,
    /// Local Texture and Clarity (#198): the stage computes their bands
    /// even while the global controls are 0 ([`LocalDetail`]).
    pub local: LocalTerms,
    /// Detail ▸ Noise Reduction ▸ Luminance (#321), the stage's first
    /// pre-pass; off in every base.
    pub noise: LuminanceNoiseReduction,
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
            scale: 1.0,
            smoothness: 0.0,
        },
        mask: EdgeMask {
            strength: 0.0,
            sigma: 1.5,
            noise: 0.015,
            threshold: 10.0,
            auto: 0.0,
        },
        texture: Texture {
            amount: 0.0,
            fine_sigma: 1.0,
            coarse_sigma: 4.0,
            limit: 0.35,
            threshold: 0.0,
        },
        clarity: Clarity {
            amount: 0.0,
            limit: 1.0,
            midtone_sigma: 2.5,
            guide_range: 0.5,
            edge_range: 0.5,
            adaptive: 0.0,
            adaptive_max: 0.0,
            size: 1.0,
        },
        coarse: CoarseBand::Full,
        defringe: DefringeControls::OFF,
        local: LocalTerms::NONE,
        noise: LuminanceNoiseReduction::OFF,
    };

    /// Process 9's detail (#172, #152): process 6's, with the coarse band's
    /// moments at half resolution, Texture's noise gate (2 `σ_n` at
    /// Threshold 50) and Clarity's adaptive signal (5 `σ_n`, at most 0.7 of
    /// the fine blur).
    pub const BASE_V9: Self = Self {
        texture: Texture {
            threshold: 2.0,
            ..Self::BASE_V6.texture
        },
        clarity: Clarity {
            adaptive: 5.0,
            adaptive_max: 0.7,
            ..Self::BASE_V6.clarity
        },
        coarse: CoarseBand::Moments,
        ..Self::BASE_V6
    };

    /// Process 11's detail (#176): process 9's, with sharpening masked
    /// above base ISO by the local contrast against twice the noise the ISO
    /// adds, on each level's noise ([`EdgeMask::auto`]). At base ISO and
    /// for unknown ISOs it is process 9's look exactly.
    pub const BASE_V11: Self = Self {
        mask: EdgeMask {
            auto: 2.0,
            ..Self::BASE_V9.mask
        },
        ..Self::BASE_V9
    };

    /// Texture's band gain at slider 100.
    pub const TEXTURE_GAIN: f32 = 1.0;
    /// Clarity's gain at slider 100.
    pub const CLARITY_GAIN: f32 = 1.0;

    /// The look with the user's sharpening controls (#127):
    ///
    /// - Amount scales the gain: `amount = 1.2 · A / 40`.
    /// - Radius scales the blur: `σ = 0.9 · R` developed pixels (the mask
    ///   window follows it, [`EdgeMask::sigma_for`]).
    /// - Detail moves the halo limit and the noise threshold in opposite
    ///   directions: with `f = 2^((D − 25) / 25)`, `limit = 0.3 · f` and
    ///   `threshold = 0.03 / √f`.
    /// - Masking sets the mask strength `M / 100`.
    ///
    /// At [`SharpeningControls::DEFAULT`] every factor is exactly 1 (and
    /// the mask off), so the look is `self` bit for bit.
    pub fn with_sharpening(self, controls: SharpeningControls) -> Self {
        let defaults = SharpeningControls::DEFAULT;
        let base = self.sharpening;
        let detail = ((controls.detail - defaults.detail) / 25.0).exp2();
        let sigma = base.sigma * (controls.radius / defaults.radius);
        Self {
            sharpening: Sharpening {
                amount: base.amount * (controls.amount / defaults.amount),
                sigma,
                threshold: base.threshold / detail.sqrt(),
                limit: base.limit * detail,
                floor: base.floor,
            },
            mask: EdgeMask {
                strength: controls.masking / SharpeningControls::MASKING_MAX,
                sigma: if controls.radius == defaults.radius {
                    self.mask.sigma
                } else {
                    EdgeMask::sigma_for(sigma)
                },
                ..self.mask
            },
            ..self
        }
    }

    /// The look with the user's presence controls (#128): Texture `T` sets
    /// the band gain [`Self::TEXTURE_GAIN`]` · T / 100`, Clarity `C` the
    /// gain [`Self::CLARITY_GAIN`]` · C / 100`. At 0 both are off (exactly
    /// 0, whatever the sign of the zero), so the look is `self` bit for bit.
    pub fn with_presence(self, controls: PresenceControls) -> Self {
        let gain = |value: f32, gain: f32| {
            if value == 0.0 {
                0.0
            } else {
                gain * (value / PresenceControls::MAX)
            }
        };
        Self {
            texture: Texture {
                amount: gain(controls.texture, Self::TEXTURE_GAIN),
                ..self.texture
            },
            clarity: Clarity {
                amount: gain(controls.clarity, Self::CLARITY_GAIN),
                ..self.clarity
            },
            ..self
        }
    }

    /// The look with process 9's Texture ▸ Threshold and Clarity ▸ Size
    /// (#172): with `t = T / 50` and `s = 2^((S − 50) / 50)`, the gate's
    /// threshold is `t` times the look's and the base is `s` times as
    /// coarse (Size 0 has twice the cells across, Size 100 half). At the
    /// defaults both factors are exactly 1, so the look is `self` bit for
    /// bit.
    pub fn with_presence_detail(self, controls: PresenceControls) -> Self {
        let defaults = PresenceControls::DEFAULT;
        let threshold = controls.texture_threshold / defaults.texture_threshold;
        let size = ((controls.clarity_size - defaults.clarity_size) / 50.0).exp2();
        Self {
            texture: Texture {
                threshold: self.texture.threshold * threshold,
                ..self.texture
            },
            clarity: Clarity {
                size: self.clarity.size * size,
                ..self.clarity
            },
            ..self
        }
    }

    /// The spatial stage a process applies; processes 1 to 5 have none.
    #[deny(clippy::wildcard_enum_match_arm)]
    pub const fn for_process(process: ProcessVersion) -> Option<Self> {
        match process {
            ProcessVersion::V1
            | ProcessVersion::V2
            | ProcessVersion::V3
            | ProcessVersion::V4
            | ProcessVersion::V5 => None,
            ProcessVersion::V6 | ProcessVersion::V7 | ProcessVersion::V8 => Some(Self::BASE_V6),
            // Process 10's vignetting is in the final pass (#189).
            ProcessVersion::V9 | ProcessVersion::V10 => Some(Self::BASE_V9),
            // Processes 12 to 16 change only the develop (#167, #213, #284,
            // #290, #288); process 17's noise reduction (#321) is its
            // controls' ([`Self::with_noise_reduction`]), the defaults
            // process 11's look exactly.
            ProcessVersion::V11
            | ProcessVersion::V12
            | ProcessVersion::V13
            | ProcessVersion::V14
            | ProcessVersion::V15
            | ProcessVersion::V16
            | ProcessVersion::V17
            | ProcessVersion::V18
            | ProcessVersion::V19 => Some(Self::BASE_V11),
        }
    }

    /// The look process `process` applies under the user's sharpening and
    /// presence controls; processes 1 to 5 have none. Texture ▸ Threshold
    /// and Clarity ▸ Size only apply from process 9 on.
    pub fn for_edits(
        process: ProcessVersion,
        sharpening: SharpeningControls,
        presence: PresenceControls,
    ) -> Option<Self> {
        Self::for_process(process).map(|look| {
            let look = look.with_sharpening(sharpening).with_presence(presence);
            if process.has_presence_controls() {
                look.with_presence_detail(presence)
            } else {
                look
            }
        })
    }

    /// The look `edits` asks of its process: [`Self::for_edits`] with the
    /// Lens ▸ Defringe pre-pass (#173) and, from process 17 on, Detail ▸
    /// Noise Reduction (#321).
    pub fn for_parameters(edits: &EditParameters) -> Option<Self> {
        Self::for_edits(edits.process, edits.sharpening, edits.presence).map(|look| {
            let look = look.with_defringe(edits.defringe);
            if edits.process.has_noise_reduction_controls() {
                look.with_noise_reduction(edits.noise)
            } else {
                look
            }
        })
    }

    /// The look with Detail ▸ Noise Reduction (#321): Luminance's pre-pass
    /// ([`LuminanceNoiseReduction::for_controls`]), and Colour setting the
    /// chroma average's radius (`C / 25` times the automatic one), its
    /// luminance range (`2^((50 − Detail) / 25)` times) and its shape
    /// (Smoothness). At [`NoiseReductionControls::DEFAULT`] every factor is
    /// exactly 1 and Luminance is off, so the look is `self` bit for bit.
    pub fn with_noise_reduction(self, controls: NoiseReductionControls) -> Self {
        Self {
            chroma: ChromaNoiseReduction {
                scale: self.chroma.scale * controls.colour_scale(),
                range: self.chroma.range * controls.colour_range_scale(),
                smoothness: controls.colour_shape(),
                ..self.chroma
            },
            noise: LuminanceNoiseReduction::for_controls(&controls),
            ..self
        }
    }

    /// The look with Lens ▸ Defringe (#173); at amounts of 0 the look runs
    /// exactly what it did without it.
    pub fn with_defringe(self, defringe: DefringeControls) -> Self {
        Self { defringe, ..self }
    }

    /// The look with local Texture and Clarity (#198) where `local` says
    /// some mask has them.
    pub const fn with_local(self, local: LocalTerms) -> Self {
        Self { local, ..self }
    }

    /// The look without local terms: what a plane no such mask reaches is
    /// filtered with, exactly as without masks.
    pub const fn without_local(self) -> Self {
        self.with_local(LocalTerms::NONE)
    }

    /// Whether Clarity is on, globally or in a mask, so the stage needs a
    /// [`ClarityBase`].
    pub fn has_clarity(&self) -> bool {
        self.clarity.amount != 0.0 || self.local.clarity
    }

    /// The look without Clarity: what a plane is filtered with while its
    /// photo's base is not yet built.
    pub fn without_clarity(self) -> Self {
        Self {
            clarity: Clarity {
                amount: 0.0,
                ..self.clarity
            },
            local: LocalTerms {
                clarity: false,
                ..self.local
            },
            ..self
        }
    }

    /// The exact bits that identify the look (stage keys).
    pub fn key_bits(&self) -> [u32; SPATIAL_KEY_BITS] {
        let s = self.sharpening;
        let c = self.chroma;
        let m = self.mask;
        let t = self.texture;
        let l = self.clarity;
        let detail = [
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
            m.strength,
            m.sigma,
            m.noise,
            m.threshold,
            t.amount,
            t.fine_sigma,
            t.coarse_sigma,
            t.limit,
            l.amount,
            l.limit,
            l.midtone_sigma,
            l.guide_range,
            l.edge_range,
            t.threshold,
            l.adaptive,
            l.adaptive_max,
            l.size,
            match self.coarse {
                CoarseBand::Full => 0.0,
                CoarseBand::Moments => 1.0,
            },
            m.auto,
            f32::from(u8::from(self.local.texture) | (u8::from(self.local.clarity) << 1)),
        ]
        .map(f32::to_bits);
        let mut bits = [0; SPATIAL_KEY_BITS];
        bits[..30].copy_from_slice(&detail);
        bits[30..36].copy_from_slice(&self.defringe.key_bits());
        bits[36] = c.scale.to_bits();
        bits[37] = c.smoothness.to_bits();
        bits[38..].copy_from_slice(&self.noise.key_bits());
        bits
    }

    /// The kernel for one level: `level_scale` level pixels per developed
    /// pixel (1 at 1:1, 0.5 at 1:2, `1/k` for a `k`-binned plane), for a
    /// capture at `iso`.
    pub fn kernel(&self, iso: Option<u32>, level_scale: f64) -> SpatialKernel {
        let scale = level_scale.max(0.0);
        let (chroma_taps, chroma_radius) = self
            .chroma
            .taps(f64::from(self.chroma.sigma_for(iso)) * scale);
        let (sharpen_taps, sharpen_radius) =
            gaussian_taps(f64::from(self.sharpening.sigma) * scale);
        let range = f64::from(self.chroma.range).max(1e-3);
        let (mask_low, mask_high) = self.mask.thresholds_at(iso, scale);
        let (mask_taps, mask_radius) = if mask_high > 0.0 {
            gaussian_taps((f64::from(self.mask.sigma) * scale).max(MIN_MASK_LEVEL_SIGMA))
        } else {
            gaussian_taps(0.0)
        };
        let rich = self.texture.amount != 0.0 || self.clarity.amount != 0.0 || self.local.any();
        let band = |sigma: f32| {
            if rich {
                gaussian_taps(f64::from(sigma) * scale)
            } else {
                gaussian_taps(0.0)
            }
        };
        let (fine_taps, fine_radius) = band(self.texture.fine_sigma);
        // Process 9's coarse band (#152): wherever its radius is two level
        // pixels or more, a Gaussian on `2 × 2` cells whose variance, with
        // the cell's and the bilinear read-back's (1 level pixel² between
        // them), is the full-resolution band's.
        let coarse_sigma = f64::from(self.texture.coarse_sigma) * scale;
        let (coarse_step, (coarse_taps, coarse_radius)) = match self.coarse {
            CoarseBand::Full => (0, band(self.texture.coarse_sigma)),
            CoarseBand::Moments if !rich => (0, gaussian_taps(0.0)),
            CoarseBand::Moments if coarse_sigma >= 2.0 => (
                2,
                gaussian_taps_within(
                    (0.25 * (coarse_sigma * coarse_sigma - 1.0)).sqrt(),
                    HALF_COARSE_RADIUS,
                ),
            ),
            CoarseBand::Moments => (1, gaussian_taps(coarse_sigma)),
        };
        // The capture's noise in `ℓ` at this level: averaging pixels away
        // lowers it about as the square root of the scale (measured on
        // flat patches of demosaiced captures, #172).
        let noise =
            self.mask.noise * (0.5 * iso_stops(iso)).exp2() * (scale.min(1.0) as f32).sqrt();
        let noise_square = |k: f32| {
            let n = k * noise;
            n * n
        };
        let moments = coarse_step > 0;
        let inverse_square = |value: f32| 1.0 / (value * value).max(1e-6);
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
            mask_taps,
            mask_radius,
            mask_low,
            mask_high,
            fine_taps,
            fine_radius,
            coarse_taps,
            coarse_radius,
            texture_amount: self.texture.amount,
            texture_softness: inverse_square(self.texture.limit),
            clarity_amount: self.clarity.amount,
            clarity_softness: inverse_square(self.clarity.limit),
            midtone_scale: 0.5 * inverse_square(self.clarity.midtone_sigma),
            guide_scale: 0.5 * inverse_square(self.clarity.guide_range),
            edge_scale: 0.5 * inverse_square(self.clarity.edge_range),
            coarse_step,
            phase: [0, 0],
            gate_noise: if moments {
                noise_square(self.texture.threshold)
            } else {
                0.0
            },
            adaptive_noise: if moments {
                noise_square(self.clarity.adaptive)
            } else {
                0.0
            },
            adaptive_max: if moments {
                self.clarity.adaptive_max
            } else {
                0.0
            },
            preview: SpatialPreview::Off,
            defringe: self.defringe.kernel(scale),
            local: self.local,
            noise: self.noise.kernel(scale, noise),
        }
    }

    /// The cells across the photo's long edge of the [`ClarityBase`] the
    /// look reads.
    pub fn clarity_cells_across(&self) -> u32 {
        self.clarity.cells_across()
    }
}

/// Stops of ISO above [`ChromaNoiseReduction::BASE_ISO`] (`None`: unknown,
/// treated as base).
fn iso_stops(iso: Option<u32>) -> f32 {
    iso.map_or(0.0, |iso| {
        (iso.max(1) as f32 / ChromaNoiseReduction::BASE_ISO as f32)
            .log2()
            .max(0.0)
    })
}

/// Symmetric taps `w[0..=radius]` of a sampled Gaussian whose discrete
/// variance equals `sigma²` (in level pixels), normalised so the full
/// kernel `w[|t|]` sums to one. A plain sampled Gaussian loses variance
/// below about one pixel and leaves a 1/k-scaled kernel with no effect at
/// all; matching the variance keeps a level's response equal to the
/// developed-frame kernel's to second order, down to the coarsest plane.
pub fn gaussian_taps(sigma: f64) -> ([f32; KERNEL_TAPS], u32) {
    gaussian_taps_within(sigma, MAX_KERNEL_RADIUS)
}

/// [`gaussian_taps`] reaching at most `max_radius` (at most
/// [`MAX_KERNEL_RADIUS`]) pixels: a wide `sigma` is cut there, its variance
/// still matched.
pub fn gaussian_taps_within(sigma: f64, max_radius: u32) -> ([f32; KERNEL_TAPS], u32) {
    let max_radius = max_radius.clamp(1, MAX_KERNEL_RADIUS);
    let mut identity = [0.0; KERNEL_TAPS];
    identity[0] = 1.0;
    if !sigma.is_finite() || sigma <= 1e-4 {
        return (identity, 0);
    }
    let target = sigma * sigma;
    let sampled = |s: f64| -> (Vec<f64>, f64) {
        let radius = ((3.0 * s).ceil() as u32).clamp(1, max_radius);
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
    /// The edge mask's window; radius 0 while the mask is off.
    pub mask_taps: [f32; KERNEL_TAPS],
    pub mask_radius: u32,
    /// The mask's smoothstep edges in stops of local contrast; `mask_high`
    /// is 0 while the mask is off.
    pub mask_low: f32,
    pub mask_high: f32,
    /// Texture's fine and coarse blurs of `ℓ` (#128); the coarse one is
    /// also Clarity's guide. Both are radius 0 unless the kernel is
    /// [`Self::is_rich`].
    pub fine_taps: [f32; KERNEL_TAPS],
    pub fine_radius: u32,
    pub coarse_taps: [f32; KERNEL_TAPS],
    pub coarse_radius: u32,
    pub texture_amount: f32,
    /// `1 / limit²` of Texture's soft limit.
    pub texture_softness: f32,
    pub clarity_amount: f32,
    /// `1 / limit²` of Clarity's soft limit.
    pub clarity_softness: f32,
    /// `1 / (2 · midtone_sigma²)`.
    pub midtone_scale: f32,
    /// `1 / (2 · guide_range²)`, the base upsampling's range weight.
    pub guide_scale: f32,
    /// `1 / (2 · edge_range²)`, Clarity's fade near strong edges.
    pub edge_scale: f32,
    /// Process 9's coarse band (#152): 0 for process 6's (the coarse taps
    /// blur `ℓ` in the rich passes); otherwise the cell side, 1 or 2 level
    /// pixels, of the plane its moments are taken on, and the coarse taps
    /// are that plane's.
    pub coarse_step: u32,
    /// Where the plane's pixel `(0, 0)` falls in its cell: `0..coarse_step`
    /// per axis ([`Self::with_origin`]), so planes cut from one level at
    /// different places share its cells.
    pub phase: [u32; 2],
    /// `(threshold · σ_n)²` of Texture's noise gate (#172); 0 is ungated.
    pub gate_noise: f32,
    /// `(adaptive · σ_n)²` of Clarity's adaptive signal (#172); with
    /// `adaptive_max` 0, Clarity compares the coarse blur.
    pub adaptive_noise: f32,
    pub adaptive_max: f32,
    pub preview: SpatialPreview,
    /// Lens ▸ Defringe (#173), run before the passes above; its reach is
    /// not in [`Self::reach`] but in [`Self::full_reach`].
    pub defringe: DefringeKernel,
    /// Local Texture and Clarity (#198): the rich passes run and read a
    /// [`LocalDetail`] per pixel.
    pub local: LocalTerms,
    /// Detail ▸ Noise Reduction ▸ Luminance (#321), run before Defringe;
    /// its reach is in [`Self::full_reach`].
    pub noise: NoiseReductionKernel,
}

/// One plane row after [`SpatialKernel::row`], the first pass.
#[derive(Clone, Debug)]
pub struct SpatialRow {
    prepared: Vec<Prepared>,
    /// Per pixel: the chroma average along the row, then the sharpening
    /// blur of `log2(Y + floor)`.
    rows: Vec<[f32; 4]>,
    /// Per pixel, while the mask is on: the mask window's weighted sums of
    /// `ℓ` and `ℓ²` along the row (normalised).
    moments: Vec<[f32; 2]>,
    /// Per pixel, for a rich kernel (#128): the fine and coarse blurs of
    /// `ℓ` along the row (the coarse one 0 for process 9's bands).
    bands: Vec<[f32; 2]>,
    /// Per cell of the row, for process 9's bands (#152): the mean of `ℓ`
    /// and `ℓ²` over the row's pixels in each cell, blurred along the row
    /// by the coarse taps.
    cells: Vec<[f32; 2]>,
    /// The row's input pixels, kept while the kernel has local terms: a
    /// range mask (#198, step 6) reads them.
    pixels: Vec<[f32; 3]>,
}

impl SpatialRow {
    /// The input pixel at `x`, black where it was not kept.
    fn pixel(&self, x: usize) -> [f32; 3] {
        self.pixels.get(x).copied().unwrap_or([0.0; 3])
    }
}

/// Where a rich kernel reads Clarity's base for one plane (#128).
#[derive(Clone, Copy, Debug)]
pub struct ClaritySampling<'a> {
    pub base: &'a ClarityBase,
    pub placement: ClarityPlacement,
}

/// Floats in [`LocalDetail::uniform`]: three vec4s, five per mask, then
/// [`MAX_PARTS`] further components per mask and the [`RangeScene`] (#198,
/// step 6).
pub const DETAIL_UNIFORM_LEN: usize = DETAIL_SCENE_AT + RangeScene::UNIFORM_LEN;

/// Where the [`RangeScene`] sits in [`LocalDetail::uniform`].
pub const DETAIL_SCENE_AT: usize = DETAIL_PARTS_AT + PART_FLOATS * MAX_PARTS * MAX_MASKS;

/// Where the further components start in [`LocalDetail::uniform`].
pub const DETAIL_PARTS_AT: usize = 12 + DETAIL_MASK_FLOATS * MAX_MASKS;

/// Floats per mask in [`LocalDetail::uniform`]: the first four vec4s of
/// [`crate::MaskField::uniform`] (shape and box) and `[texture, clarity,
/// parts, 0]`.
pub const DETAIL_MASK_FLOATS: usize = 20;

/// Local Texture and Clarity (#198, step 4) over one plane: the masks that
/// have them, resolved in the developed frame like the final pass's, the
/// global controls they add to, and where the plane's pixels are in that
/// frame (pixel `(x, y)` at `first + (x·step.0, y·step.1)`). Range masks
/// (step 6) read the plane's pixel under `scene`, as the final pass reads
/// it.
///
/// At a pixel the masks' summed `s` (in control units) sets the amount
/// `gain · clamp(global + s, ±100) / 100`, the global formula
/// ([`SpatialLook::with_presence`]) on the sum; where `s` is 0 the kernel's
/// own amount is used, so a pixel outside every mask is exactly as without
/// masks.
#[derive(Clone, Copy, Debug)]
pub struct LocalDetail<'a> {
    pub fields: &'a MaskFields,
    pub scene: RangeScene,
    /// The global Texture and Clarity controls (`-100..=100`).
    pub texture: f32,
    pub clarity: f32,
    pub first: (f64, f64),
    pub step: (f64, f64),
}

impl LocalDetail<'_> {
    /// The developed-frame point of plane pixel `(x, y)`.
    pub fn point(&self, x: usize, y: usize) -> (f64, f64) {
        (
            self.first.0 + x as f64 * self.step.0,
            self.first.1 + y as f64 * self.step.1,
        )
    }

    /// Texture's and Clarity's amounts at plane pixel `(x, y)` for
    /// `kernel`, whose input pixel is `rgb` (which range masks read under
    /// [`Self::scene`]): its own where its [`LocalTerms`] leave a term off
    /// or the masks sum to 0 there.
    pub fn amounts(&self, kernel: &SpatialKernel, x: usize, y: usize, rgb: [f32; 3]) -> (f32, f32) {
        let point = self.point(x, y);
        let (texture, clarity) = self.fields.detail_at(point, self.scene.pixel(rgb, point));
        let amount = |on: bool, sum: f32, global: f32, own: f32, gain: f32| {
            if !on || sum == 0.0 {
                own
            } else {
                gain * ((global + sum).clamp(PresenceControls::MIN, PresenceControls::MAX)
                    / PresenceControls::MAX)
            }
        };
        (
            amount(
                kernel.local.texture,
                texture,
                self.texture,
                kernel.texture_amount,
                SpatialLook::TEXTURE_GAIN,
            ),
            amount(
                kernel.local.clarity,
                clarity,
                self.clarity,
                kernel.clarity_amount,
                SpatialLook::CLARITY_GAIN,
            ),
        )
    }

    /// The GPU's local uniform for `kernel` (`spatial_local.wgsl`'s
    /// `Local`): `[first, step]`, `[count, texture, clarity, terms]` (bit 0
    /// Texture, bit 1 Clarity, as `kernel`'s [`LocalTerms`]), `[TEXTURE_GAIN,
    /// CLARITY_GAIN, MAX, 0]`, then [`DETAIL_MASK_FLOATS`] per mask, then
    /// from [`DETAIL_PARTS_AT`] each mask's [`crate::PartFields::uniform`],
    /// and at [`DETAIL_SCENE_AT`] the [`RangeScene`]'s.
    pub fn uniform(&self, kernel: &SpatialKernel) -> [f32; DETAIL_UNIFORM_LEN] {
        let mut values = [0.0_f32; DETAIL_UNIFORM_LEN];
        values[..4].copy_from_slice(&[
            self.first.0 as f32,
            self.first.1 as f32,
            self.step.0 as f32,
            self.step.1 as f32,
        ]);
        values[4..12].copy_from_slice(&[
            self.fields.len() as f32,
            self.texture,
            self.clarity,
            f32::from(u8::from(kernel.local.texture) | (u8::from(kernel.local.clarity) << 1)),
            SpatialLook::TEXTURE_GAIN,
            SpatialLook::CLARITY_GAIN,
            PresenceControls::MAX,
            0.0,
        ]);
        for (index, field) in self.fields.as_slice().iter().enumerate() {
            let start = 12 + index * DETAIL_MASK_FLOATS;
            let uniform = field.uniform();
            values[start..start + 16].copy_from_slice(&uniform[..16]);
            values[start + 16] = field.edits.texture;
            values[start + 17] = field.edits.clarity;
            values[start + 18] = uniform[MaskField::PARTS_AT];
            if !field.parts.is_empty() {
                let start = DETAIL_PARTS_AT + index * MAX_PARTS * PART_FLOATS;
                values[start..start + MAX_PARTS * PART_FLOATS]
                    .copy_from_slice(&field.parts.uniform());
            }
        }
        values[DETAIL_SCENE_AT..].copy_from_slice(&self.scene.uniform());
        values
    }

    /// Where each brush's raster layer sits in [`Self::uniform`].
    pub fn brushes(&self) -> Vec<(usize, RasterKey)> {
        self.fields.brush_floats(
            |index| 12 + index * DETAIL_MASK_FLOATS,
            |index, part| DETAIL_PARTS_AT + (index * MAX_PARTS + part) * PART_FLOATS,
        )
    }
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
        let mut reach = self.chroma_radius;
        if self.sharpen_radius > reach {
            reach = self.sharpen_radius;
        }
        if self.is_masked() && self.mask_radius > reach {
            reach = self.mask_radius;
        }
        if self.is_rich() {
            if self.fine_radius > reach {
                reach = self.fine_radius;
            }
            if self.coarse_reach() > reach {
                reach = self.coarse_reach();
            }
        }
        reach
    }

    /// Level pixels the whole stage reads beyond each output pixel, per
    /// axis: the noise reduction (#321) and defringe (#173) pre-passes'
    /// reaches and then the passes'.
    pub const fn full_reach(&self) -> u32 {
        self.reach() + self.defringe.reach() + self.noise.reach()
    }

    /// Level pixels the coarse band reads beyond each output pixel: for
    /// cells of two, the cell and the bilinear read-back add two.
    pub const fn coarse_reach(&self) -> u32 {
        match self.coarse_step {
            0 | 1 => self.coarse_radius,
            step => step * self.coarse_radius + 2 * (step - 1),
        }
    }

    /// Whether the coarse band is process 9's moments (#152), from their
    /// own passes.
    pub const fn has_moments(&self) -> bool {
        self.is_rich() && self.coarse_step > 0
    }

    /// The size of the moments' plane for a `width × height` plane: its
    /// cells, the first one holding `coarse_step − phase` pixels per axis.
    pub const fn cells(&self, width: u32, height: u32) -> (u32, u32) {
        let step = if self.coarse_step == 0 {
            1
        } else {
            self.coarse_step
        };
        (
            (width + self.phase[0]).div_ceil(step),
            (height + self.phase[1]).div_ceil(step),
        )
    }

    /// The same kernel for a plane whose pixel `(0, 0)` is level pixel
    /// `(x0, y0)`: its moments' cells line up with the level's, as every
    /// tile's do (tile halos keep their origins even).
    pub const fn with_origin(mut self, x0: u32, y0: u32) -> Self {
        if self.coarse_step > 1 {
            self.phase = [x0 % self.coarse_step, y0 % self.coarse_step];
        }
        self
    }

    /// Whether Texture or Clarity is on (#128), globally or in a mask
    /// (#198): the stage runs its rich passes. Otherwise it runs exactly
    /// the passes it had before them.
    pub const fn is_rich(&self) -> bool {
        self.texture_amount != 0.0 || self.clarity_amount != 0.0 || self.local.any()
    }

    /// Whether Clarity is on, globally or in a mask, so a
    /// [`ClaritySampling`] is read.
    pub const fn has_clarity(&self) -> bool {
        self.clarity_amount != 0.0 || self.local.clarity
    }

    /// Whether local Texture or Clarity (#198) is read per pixel.
    pub const fn is_local(&self) -> bool {
        self.local.any()
    }

    /// The same kernel without Clarity, global or local: what runs while
    /// the photo's base is not built.
    pub const fn without_clarity(mut self) -> Self {
        self.clarity_amount = 0.0;
        self.local.clarity = false;
        self
    }

    /// Whether the edge mask is on.
    pub const fn is_masked(&self) -> bool {
        self.mask_high > 0.0
    }

    /// The same kernel drawing `preview` instead of the photo.
    pub const fn with_preview(mut self, preview: SpatialPreview) -> Self {
        self.preview = preview;
        self
    }

    /// The shader's uniform: chroma taps, sharpening taps, then
    /// `[range_scale, chroma_floor, sharpen_floor, amount]`,
    /// `[threshold, limit, chroma_radius, sharpen_radius]`, the mask taps
    /// and `[mask_radius, mask_low, mask_high, preview]`.
    pub fn uniform(&self) -> [f32; SPATIAL_UNIFORM_LEN] {
        let mut values = [0.0; SPATIAL_UNIFORM_LEN];
        values[..KERNEL_TAPS].copy_from_slice(&self.chroma_taps);
        values[KERNEL_TAPS..2 * KERNEL_TAPS].copy_from_slice(&self.sharpen_taps);
        values[2 * KERNEL_TAPS..2 * KERNEL_TAPS + 8].copy_from_slice(&[
            self.range_scale,
            self.chroma_floor,
            self.sharpen_floor,
            self.amount,
            self.threshold,
            self.limit,
            self.chroma_radius as f32,
            self.sharpen_radius as f32,
        ]);
        values[2 * KERNEL_TAPS + 8..3 * KERNEL_TAPS + 8].copy_from_slice(&self.mask_taps);
        values[3 * KERNEL_TAPS + 8..].copy_from_slice(&[
            self.mask_radius as f32,
            self.mask_low,
            self.mask_high,
            self.preview.code() as f32,
        ]);
        values
    }

    /// The rich passes' second uniform (#128): the fine and coarse taps,
    /// `[fine_radius, coarse_radius, texture_amount, texture_softness]`,
    /// `[clarity_amount, clarity_softness, midtone_scale, guide_scale]`,
    /// `[edge_scale, phase_x, phase_y, coarse_step]` and (#172)
    /// `[gate_noise, adaptive_noise, adaptive_max, 0]`.
    pub fn rich_uniform(&self) -> [f32; RICH_UNIFORM_LEN] {
        let mut values = [0.0; RICH_UNIFORM_LEN];
        values[..KERNEL_TAPS].copy_from_slice(&self.fine_taps);
        values[KERNEL_TAPS..2 * KERNEL_TAPS].copy_from_slice(&self.coarse_taps);
        values[2 * KERNEL_TAPS..].copy_from_slice(&[
            self.fine_radius as f32,
            self.coarse_radius as f32,
            self.texture_amount,
            self.texture_softness,
            self.clarity_amount,
            self.clarity_softness,
            self.midtone_scale,
            self.guide_scale,
            self.edge_scale,
            self.phase[0] as f32,
            self.phase[1] as f32,
            self.coarse_step as f32,
            self.gate_noise,
            self.adaptive_noise,
            self.adaptive_max,
            0.0,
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
        self.apply_with(width, height, pixels, None)
    }

    /// [`Self::apply`], reading Clarity's base through `clarity` (#128).
    /// Without one, Clarity is skipped.
    pub fn apply_with(
        &self,
        width: usize,
        height: usize,
        pixels: &[[f32; 3]],
        clarity: Option<ClaritySampling<'_>>,
    ) -> Vec<[f32; 3]> {
        self.apply_local(width, height, pixels, clarity, None)
    }

    /// [`Self::apply_with`] under local Texture and Clarity `local`
    /// (#198), whose pixel `(0, 0)` is the plane's.
    pub fn apply_local(
        &self,
        width: usize,
        height: usize,
        pixels: &[[f32; 3]],
        clarity: Option<ClaritySampling<'_>>,
        local: Option<LocalDetail<'_>>,
    ) -> Vec<[f32; 3]> {
        assert_eq!(pixels.len(), width * height, "plane size");
        if pixels.is_empty() {
            return Vec::new();
        }
        // The noise mask (#321) is the noise reduction pre-pass's alone.
        if self.preview == SpatialPreview::Noise {
            return self.noise.with_preview(true).apply(width, height, pixels);
        }
        let denoised;
        let pixels = if self.noise.is_active() {
            denoised = self.noise.apply(width, height, pixels);
            &denoised[..]
        } else {
            pixels
        };
        let defringed;
        let pixels = if self.defringe.is_active() {
            defringed = self.defringe.apply(width, height, pixels);
            &defringed[..]
        } else {
            pixels
        };
        let rows = par_map(height, |y| self.row(pixels[y * width..][..width].to_vec()));
        let reach = self.reach() as usize;
        par_map(height, |y| {
            let first = y.saturating_sub(reach);
            let window: Vec<&SpatialRow> =
                rows[first..(y + reach + 1).min(height)].iter().collect();
            self.finish_row_local(&window, y - first, y, clarity, local)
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
        let moments = if self.is_masked() {
            let radius = self.mask_radius as isize;
            (0..pixels.len())
                .map(|x| {
                    let (mut tap_sum, mut mean, mut square) = (0.0_f32, 0.0_f32, 0.0_f32);
                    for t in -radius..=radius {
                        let q = x as isize + t;
                        if q < 0 || q >= width {
                            continue;
                        }
                        let log = prepared[q as usize].sharpen_log;
                        let tap = self.mask_taps[t.unsigned_abs()];
                        tap_sum += tap;
                        mean += tap * log;
                        square += tap * (log * log);
                    }
                    [mean / tap_sum, square / tap_sum]
                })
                .collect()
        } else {
            Vec::new()
        };
        let bands = if self.has_moments() {
            let fine_radius = self.fine_radius as isize;
            (0..pixels.len())
                .map(|x| {
                    let (mut fine_sum, mut fine) = (0.0_f32, 0.0_f32);
                    for t in -fine_radius..=fine_radius {
                        let q = x as isize + t;
                        if q < 0 || q >= width {
                            continue;
                        }
                        let tap = self.fine_taps[t.unsigned_abs()];
                        fine_sum += tap;
                        fine += tap * prepared[q as usize].sharpen_log;
                    }
                    [fine / fine_sum, 0.0]
                })
                .collect()
        } else if self.is_rich() {
            let reach = self.fine_radius.max(self.coarse_radius) as isize;
            let (fine_radius, coarse_radius) =
                (self.fine_radius as isize, self.coarse_radius as isize);
            (0..pixels.len())
                .map(|x| {
                    let (mut fine_sum, mut fine) = (0.0_f32, 0.0_f32);
                    let (mut coarse_sum, mut coarse) = (0.0_f32, 0.0_f32);
                    for t in -reach..=reach {
                        let q = x as isize + t;
                        if q < 0 || q >= width {
                            continue;
                        }
                        let log = prepared[q as usize].sharpen_log;
                        let distance = t.unsigned_abs();
                        if t.abs() <= fine_radius {
                            let tap = self.fine_taps[distance];
                            fine_sum += tap;
                            fine += tap * log;
                        }
                        if t.abs() <= coarse_radius {
                            let tap = self.coarse_taps[distance];
                            coarse_sum += tap;
                            coarse += tap * log;
                        }
                    }
                    [fine / fine_sum, coarse / coarse_sum]
                })
                .collect()
        } else {
            Vec::new()
        };
        let cells = if self.has_moments() {
            self.row_cells(&prepared)
        } else {
            Vec::new()
        };
        let pixels = if self.local.texture || self.local.clarity {
            pixels
        } else {
            Vec::new()
        };
        SpatialRow {
            prepared,
            rows,
            moments,
            bands,
            cells,
            pixels,
        }
    }

    /// Process 9's coarse moments along one row (#152): per cell, the mean
    /// of `ℓ` and `ℓ²` over the row's pixels in it, then the coarse taps
    /// along the row of cells. `spatial_presence.wgsl`'s `cell_rows_main`
    /// mirrors it.
    fn row_cells(&self, prepared: &[Prepared]) -> Vec<[f32; 2]> {
        let width = prepared.len() as isize;
        let step = self.coarse_step as isize;
        let phase = self.phase[0] as isize;
        let count = (width + phase + step - 1) / step;
        let means: Vec<[f32; 2]> = (0..count)
            .map(|cell| {
                let (mut sum, mut square, mut pixels) = (0.0_f32, 0.0_f32, 0.0_f32);
                for d in 0..step {
                    let x = cell * step - phase + d;
                    if x < 0 || x >= width {
                        continue;
                    }
                    let log = prepared[x as usize].sharpen_log;
                    sum += log;
                    square += log * log;
                    pixels += 1.0;
                }
                [sum / pixels, square / pixels]
            })
            .collect();
        let radius = self.coarse_radius as isize;
        (0..count)
            .map(|cell| {
                let (mut tap_sum, mut mean, mut square) = (0.0_f32, 0.0_f32, 0.0_f32);
                for t in -radius..=radius {
                    let q = cell + t;
                    if q < 0 || q >= count {
                        continue;
                    }
                    let tap = self.coarse_taps[t.unsigned_abs()];
                    let value = means[q as usize];
                    tap_sum += tap;
                    mean += tap * value[0];
                    square += tap * value[1];
                }
                [mean / tap_sum, square / tap_sum]
            })
            .collect()
    }

    /// Process 9's coarse moments at every pixel of plane row `y`, the
    /// row `centre` of `window` (#152): the cell rows' moments blurred down
    /// the column by the coarse taps, read back bilinearly.
    /// `spatial_presence.wgsl`'s `cell_columns_main` and `coarse_moments`
    /// mirror it.
    fn coarse_moments(&self, window: &[&SpatialRow], centre: usize, y: usize) -> Vec<[f32; 2]> {
        let step = self.coarse_step as isize;
        let phase = self.phase[1] as isize;
        // The plane rows the window holds; rows beyond them are beyond the
        // plane wherever a cell this row reads needs them.
        let first = y as isize - centre as isize;
        let last = first + window.len() as isize - 1;
        let cell_of = |row: isize| (row + phase).div_euclid(step);
        let (low, high) = (cell_of(first), cell_of(last));
        let cells = window[centre].cells.len();
        // A cell's moments: the mean of its rows' (those in the plane).
        let cell = |j: isize, i: usize| {
            let (mut mean, mut square, mut rows) = (0.0_f32, 0.0_f32, 0.0_f32);
            for d in 0..step {
                let q = j * step - phase + d - first;
                if q < 0 || q >= window.len() as isize {
                    continue;
                }
                let value = window[q as usize].cells[i];
                mean += value[0];
                square += value[1];
                rows += 1.0;
            }
            [mean / rows, square / rows]
        };
        let radius = self.coarse_radius as isize;
        let column = |j: isize| -> Vec<[f32; 2]> {
            (0..cells)
                .map(|i| {
                    let (mut tap_sum, mut mean, mut square) = (0.0_f32, 0.0_f32, 0.0_f32);
                    for t in -radius..=radius {
                        let q = j + t;
                        if q < low || q > high {
                            continue;
                        }
                        let tap = self.coarse_taps[t.unsigned_abs()];
                        let value = cell(q, i);
                        tap_sum += tap;
                        mean += tap * value[0];
                        square += tap * value[1];
                    }
                    [mean / tap_sum, square / tap_sum]
                })
                .collect()
        };
        let v = ((y as isize + phase) as f32 + 0.5) / step as f32 - 0.5;
        let vc = v.clamp(low as f32, high as f32);
        let j0 = vc.floor() as isize;
        let j1 = (j0 + 1).min(high);
        let fv = vc - j0 as f32;
        let upper = column(j0);
        // A row on a cell row reads nothing of the next one.
        let lower = if fv > 0.0 {
            column(j1)
        } else {
            vec![[0.0; 2]; cells]
        };
        let (step, phase) = (self.coarse_step as f32, self.phase[0] as f32);
        let last_cell = (cells - 1) as f32;
        (0..window[centre].rows.len())
            .map(|x| {
                let u = ((x as f32 + phase) + 0.5) / step - 0.5;
                let uc = u.clamp(0.0, last_cell);
                let i0 = uc.floor() as usize;
                let i1 = (i0 + 1).min(cells - 1);
                let fu = uc - i0 as f32;
                let weights = [
                    (1.0 - fu) * (1.0 - fv),
                    fu * (1.0 - fv),
                    (1.0 - fu) * fv,
                    fu * fv,
                ];
                let corners = [upper[i0], upper[i1], lower[i0], lower[i1]];
                let mut moments = [0.0_f32; 2];
                for (weight, corner) in weights.iter().zip(corners) {
                    moments[0] += weight * corner[0];
                    moments[1] += weight * corner[1];
                }
                moments
            })
            .collect()
    }

    /// The second (column) pass for plane row `y`. `window` holds, in
    /// order, every plane row within [`Self::reach`] of it (fewer at the
    /// plane's top and bottom edges), and `centre` is the output row's
    /// index in `window`. Rows outside the window count as outside the
    /// plane.
    pub fn finish_row(&self, window: &[&SpatialRow], centre: usize, y: usize) -> Vec<[f32; 3]> {
        self.finish_row_with(window, centre, y, None)
    }

    /// [`Self::finish_row`] for a plane whose Clarity base `clarity`
    /// places (#128). Without one, Clarity is skipped; a kernel that is not
    /// [`Self::is_rich`] runs exactly [`Self::finish_row`]'s operations.
    pub fn finish_row_with(
        &self,
        window: &[&SpatialRow],
        centre: usize,
        y: usize,
        clarity: Option<ClaritySampling<'_>>,
    ) -> Vec<[f32; 3]> {
        self.finish_row_local(window, centre, y, clarity, None)
    }

    /// [`Self::finish_row_with`] under local Texture and Clarity `local`
    /// (#198): plane row `y`'s pixels read their amounts from it
    /// ([`LocalDetail::amounts`]). A kernel that is not [`Self::is_rich`]
    /// ignores it.
    pub fn finish_row_local(
        &self,
        window: &[&SpatialRow],
        centre: usize,
        y: usize,
        clarity: Option<ClaritySampling<'_>>,
        local: Option<LocalDetail<'_>>,
    ) -> Vec<[f32; 3]> {
        if self.has_moments() {
            return self.finish_moments_row(window, centre, y, clarity, local);
        }
        if self.is_rich() {
            return self.finish_rich_row(window, centre, y, clarity, local);
        }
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
                let detail = pixel.sharpen_log - blurred / tap_sum;
                let mask = self.is_masked().then(|| self.mask(window, centre, x));
                let stops = self.stops(detail, mask);
                // The noise mask (#321) never reaches these passes
                // ([`Self::apply_local`] and the GPU stage draw it alone).
                match self.preview {
                    SpatialPreview::Off | SpatialPreview::Noise => {
                        let gain = stops.exp2();
                        chroma.map(|sum| (pixel.luma + sum / weight_sum) * gain)
                    }
                    SpatialPreview::Mask => [preview_linear(mask.unwrap_or(1.0)); 3],
                    SpatialPreview::Detail => [preview_linear(0.5 + stops); 3],
                }
            })
            .collect()
    }

    /// The rich column pass (#128): [`Self::finish_row`]'s sums, the band
    /// blurs down the column, Texture and Clarity. `spatial_rich.wgsl`'s
    /// `columns_rich_main` mirrors it.
    fn finish_rich_row(
        &self,
        window: &[&SpatialRow],
        centre: usize,
        y: usize,
        clarity: Option<ClaritySampling<'_>>,
        local: Option<LocalDetail<'_>>,
    ) -> Vec<[f32; 3]> {
        let reach = self.reach() as isize;
        let (chroma_radius, sharpen_radius) =
            (self.chroma_radius as isize, self.sharpen_radius as isize);
        let (fine_radius, coarse_radius) = (self.fine_radius as isize, self.coarse_radius as isize);
        let clarity = clarity.filter(|_| self.has_clarity());
        let middle = window[centre];
        (0..middle.rows.len())
            .map(|x| {
                let pixel = middle.prepared[x];
                let (mut weight_sum, mut chroma) = (0.0_f32, [0.0_f32; 3]);
                let (mut tap_sum, mut blurred) = (0.0_f32, 0.0_f32);
                let (mut fine_sum, mut fine) = (0.0_f32, 0.0_f32);
                let (mut coarse_sum, mut coarse) = (0.0_f32, 0.0_f32);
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
                    let bands = other.bands[x];
                    if t.abs() <= fine_radius {
                        let tap = self.fine_taps[distance];
                        fine_sum += tap;
                        fine += tap * bands[0];
                    }
                    if t.abs() <= coarse_radius {
                        let tap = self.coarse_taps[distance];
                        coarse_sum += tap;
                        coarse += tap * bands[1];
                    }
                }
                let detail = pixel.sharpen_log - blurred / tap_sum;
                let mask = self.is_masked().then(|| self.mask(window, centre, x));
                let sharpening = self.stops(detail, mask);
                let (fine, coarse) = (fine / fine_sum, coarse / coarse_sum);
                let band = fine - coarse;
                let (texture_amount, clarity_amount) = local
                    .map_or((self.texture_amount, self.clarity_amount), |local| {
                        local.amounts(self, x, y, middle.pixel(x))
                    });
                let texture = texture_amount * soft_limit(band, self.texture_softness);
                let clarity = clarity.filter(|_| clarity_amount != 0.0);
                let clarity = clarity.map_or(0.0, |sampling| {
                    let placement = sampling.placement;
                    let u = placement.u0 + x as f32 * placement.du;
                    let v = placement.v0 + y as f32 * placement.dv;
                    let base = sampling.base.sample(u, v, coarse, self.guide_scale);
                    let difference = base - placement.midtone;
                    let straddle = pixel.sharpen_log - coarse;
                    let weight = (-(difference * difference) * self.midtone_scale).exp()
                        * (-(straddle * straddle) * self.edge_scale).exp();
                    clarity_amount * (weight * soft_limit(coarse - base, self.clarity_softness))
                });
                let stops = sharpening + texture + clarity;
                // The noise mask (#321) never reaches these passes
                // ([`Self::apply_local`] and the GPU stage draw it alone).
                match self.preview {
                    SpatialPreview::Off | SpatialPreview::Noise => {
                        let gain = stops.exp2();
                        chroma.map(|sum| (pixel.luma + sum / weight_sum) * gain)
                    }
                    SpatialPreview::Mask => [preview_linear(mask.unwrap_or(1.0)); 3],
                    SpatialPreview::Detail => [preview_linear(0.5 + stops); 3],
                }
            })
            .collect()
    }

    /// Process 9's rich column pass (#172, #152): [`Self::finish_row`]'s
    /// sums, the fine band down the column, the coarse moments
    /// ([`Self::coarse_moments`]), Texture's noise gate and Clarity's
    /// adaptive signal. `spatial_presence.wgsl`'s `columns_presence_main`
    /// mirrors it.
    fn finish_moments_row(
        &self,
        window: &[&SpatialRow],
        centre: usize,
        y: usize,
        clarity: Option<ClaritySampling<'_>>,
        local: Option<LocalDetail<'_>>,
    ) -> Vec<[f32; 3]> {
        let reach = self.reach() as isize;
        let (chroma_radius, sharpen_radius) =
            (self.chroma_radius as isize, self.sharpen_radius as isize);
        let fine_radius = self.fine_radius as isize;
        let clarity = clarity.filter(|_| self.has_clarity());
        let middle = window[centre];
        let moments = self.coarse_moments(window, centre, y);
        (0..middle.rows.len())
            .map(|x| {
                let pixel = middle.prepared[x];
                let (mut weight_sum, mut chroma) = (0.0_f32, [0.0_f32; 3]);
                let (mut tap_sum, mut blurred) = (0.0_f32, 0.0_f32);
                let (mut fine_sum, mut fine) = (0.0_f32, 0.0_f32);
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
                    if t.abs() <= fine_radius {
                        let tap = self.fine_taps[distance];
                        fine_sum += tap;
                        fine += tap * other.bands[x][0];
                    }
                }
                let detail = pixel.sharpen_log - blurred / tap_sum;
                let mask = self.is_masked().then(|| self.mask(window, centre, x));
                let sharpening = self.stops(detail, mask);
                let fine = fine / fine_sum;
                let [coarse, square] = moments[x];
                let variance = (square - coarse * coarse).max(0.0);
                let band = fine - coarse;
                let gated = if self.gate_noise > 0.0 {
                    band * (variance / (variance + self.gate_noise))
                } else {
                    band
                };
                let (texture_amount, clarity_amount) = local
                    .map_or((self.texture_amount, self.clarity_amount), |local| {
                        local.amounts(self, x, y, middle.pixel(x))
                    });
                let texture = texture_amount * soft_limit(gated, self.texture_softness);
                let clarity = clarity.filter(|_| clarity_amount != 0.0);
                let clarity = clarity.map_or(0.0, |sampling| {
                    let adaptive = if self.adaptive_noise > 0.0 {
                        (variance / (variance + self.adaptive_noise)).min(self.adaptive_max)
                    } else {
                        self.adaptive_max
                    };
                    let signal = coarse + adaptive * (fine - coarse);
                    let placement = sampling.placement;
                    let u = placement.u0 + x as f32 * placement.du;
                    let v = placement.v0 + y as f32 * placement.dv;
                    let base = sampling.base.sample(u, v, coarse, self.guide_scale);
                    let difference = base - placement.midtone;
                    let straddle = pixel.sharpen_log - coarse;
                    let weight = (-(difference * difference) * self.midtone_scale).exp()
                        * (-(straddle * straddle) * self.edge_scale).exp();
                    clarity_amount * (weight * soft_limit(signal - base, self.clarity_softness))
                });
                let stops = sharpening + texture + clarity;
                // The noise mask (#321) never reaches these passes
                // ([`Self::apply_local`] and the GPU stage draw it alone).
                match self.preview {
                    SpatialPreview::Off | SpatialPreview::Noise => {
                        let gain = stops.exp2();
                        chroma.map(|sum| (pixel.luma + sum / weight_sum) * gain)
                    }
                    SpatialPreview::Mask => [preview_linear(mask.unwrap_or(1.0)); 3],
                    SpatialPreview::Detail => [preview_linear(0.5 + stops); 3],
                }
            })
            .collect()
    }

    /// The edge mask at column `x` of row `centre` of `window`: the
    /// smoothstep of the local contrast between [`Self::mask_low`] and
    /// [`Self::mask_high`].
    fn mask(&self, window: &[&SpatialRow], centre: usize, x: usize) -> f32 {
        let radius = self.mask_radius as isize;
        let (mut tap_sum, mut mean, mut square) = (0.0_f32, 0.0_f32, 0.0_f32);
        for t in -radius..=radius {
            let q = centre as isize + t;
            if q < 0 || q >= window.len() as isize {
                continue;
            }
            let moments = window[q as usize].moments[x];
            let tap = self.mask_taps[t.unsigned_abs()];
            tap_sum += tap;
            mean += tap * moments[0];
            square += tap * moments[1];
        }
        let (mean, square) = (mean / tap_sum, square / tap_sum);
        let contrast = (square - mean * mean).max(0.0).sqrt();
        let t = ((contrast - self.mask_low) / (self.mask_high - self.mask_low)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// The sharpening in stops, `amount · m · D'`, for detail `D` in stops
    /// and the edge mask `m` (`None`: off). Off, it is exactly process 6's
    /// `amount · D'`.
    fn stops(&self, detail: f32, mask: Option<f32>) -> f32 {
        let magnitude = (detail.abs() - self.threshold).clamp(0.0, self.limit);
        let signed = if detail < 0.0 { -magnitude } else { magnitude };
        match mask {
            None => self.amount * signed,
            Some(mask) => self.amount * (signed * mask),
        }
    }
}

/// `x / √(1 + x² · softness)`: about `x` while small, approaching
/// `±1 / √softness` (the limit) while large, without the corner of a clamp.
fn soft_limit(x: f32, softness: f32) -> f32 {
    x / (1.0 + (x * x) * softness).sqrt()
}

/// The scene-linear value a preview grey `g` (display-referred, clamped to
/// `0..=1`) is drawn as: the inverse sRGB encoding, so a neutral final pass
/// (no exposure, tone or curve) shows `g`.
pub fn preview_linear(grey: f32) -> f32 {
    let grey = grey.clamp(0.0, 1.0);
    if grey <= 0.040_45 {
        grey / 12.92
    } else {
        ((grey + 0.055) / 1.055).powf(2.4)
    }
}

/// `(0..count).map(item)` split over the available threads, in order.
pub(crate) fn par_map<T: Send>(count: usize, item: impl Fn(usize) -> T + Sync) -> Vec<T> {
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
    use crate::local_contrast::ClarityLevel;
    use crate::{LocalEdits, LocalMask, LocalMasks, LocalParts, LocalShape};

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

    fn noise(x: usize, y: usize) -> f32 {
        let n =
            (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)).wrapping_mul(2_246_822_519);
        ((n >> 8) % 10_000) as f32 / 10_000.0 - 0.5
    }

    fn controls(amount: f32, radius: f32, detail: f32, masking: f32) -> SharpeningControls {
        SharpeningControls {
            amount,
            radius,
            detail,
            masking,
        }
    }

    #[test]
    fn default_controls_are_process_six_bit_for_bit() {
        let look = SpatialLook::BASE_V6.with_sharpening(SharpeningControls::DEFAULT);
        assert_eq!(look, SpatialLook::BASE_V6);
        assert_eq!(look.key_bits(), SpatialLook::BASE_V6.key_bits());
        assert_eq!(
            SpatialLook::for_edits(
                ProcessVersion::V6,
                SharpeningControls::DEFAULT,
                PresenceControls::DEFAULT
            ),
            SpatialLook::for_process(ProcessVersion::V6)
        );
        assert_eq!(
            SpatialLook::for_edits(
                ProcessVersion::V5,
                controls(150.0, 3.0, 100.0, 100.0),
                presence(50.0, 50.0)
            ),
            None
        );
        for iso in [None, Some(100), Some(3200)] {
            for scale in [1.0, 0.5, 0.125] {
                let kernel = look.kernel(iso, scale);
                assert!(!kernel.is_masked());
                assert_eq!(
                    kernel.reach(),
                    kernel.chroma_radius.max(kernel.sharpen_radius)
                );
            }
        }
    }

    #[test]
    fn controls_map_onto_the_operator() {
        let base = SpatialLook::BASE_V6.sharpening;
        let look = SpatialLook::BASE_V6.with_sharpening(controls(120.0, 2.0, 75.0, 50.0));
        assert!((look.sharpening.amount - 3.0 * base.amount).abs() < 1e-6);
        assert!((look.sharpening.sigma - 2.0 * base.sigma).abs() < 1e-6);
        assert!((look.sharpening.limit - 4.0 * base.limit).abs() < 1e-6);
        assert!((look.sharpening.threshold - 0.5 * base.threshold).abs() < 1e-6);
        assert_eq!(look.mask.strength, 0.5);
        assert!((look.mask.sigma - (2.0 * base.sigma + 0.6)).abs() < 1e-6);
        let (low, high) = look.mask.thresholds(Some(100));
        assert!(low > 0.0 && high == 3.0 * low);
        let (noisy_low, _) = look.mask.thresholds(Some(400));
        assert!((noisy_low / low - 2.0).abs() < 1e-5, "√2 per ISO stop");
        // Every setting stays within the tile halo, at any ISO.
        for radius in [
            SharpeningControls::RADIUS_MIN,
            SharpeningControls::RADIUS_MAX,
        ] {
            let look = SpatialLook::BASE_V6.with_sharpening(controls(150.0, radius, 0.0, 100.0));
            for scale in [1.0, 0.5, 0.25, 1.0 / 16.0] {
                let kernel = look.kernel(Some(102_400), scale);
                assert!(kernel.is_masked());
                assert!(kernel.reach() <= MAX_KERNEL_RADIUS, "{radius} {scale}");
                assert!(
                    kernel.mask_radius >= 1,
                    "the mask window is at least a pixel"
                );
            }
        }
        let zero = SpatialLook::BASE_V6.with_sharpening(controls(0.0, 1.0, 25.0, 0.0));
        let input = plane(24, 8, |x, _| if x < 12 { [0.1; 3] } else { [0.4; 3] });
        let kernel = zero.kernel(Some(100), 1.0);
        let unsharpened = SpatialLook {
            sharpening: Sharpening {
                amount: 0.0,
                ..base
            },
            ..SpatialLook::BASE_V6
        };
        assert_eq!(
            kernel.apply(24, 8, &input),
            unsharpened.kernel(Some(100), 1.0).apply(24, 8, &input),
            "Amount 0 only reduces chroma noise"
        );
    }

    /// A flat noisy patch beside a strong edge: Masking 100 leaves the
    /// patch nearly untouched and sharpens the edge almost as much as
    /// Masking 0 does.
    #[test]
    fn masking_spares_flat_noise_and_keeps_sharpening_edges() {
        let (width, height) = (96, 48);
        let input = plane(width, height, |x, y| {
            let base = if x < 72 {
                0.18
            } else if x < 84 {
                0.05
            } else {
                0.4
            };
            // About 0.06 stops (rms) of luminance noise.
            [base * (0.2 * noise(x, y)).exp2(); 3]
        });
        let render = |masking| {
            SpatialLook::BASE_V6
                .with_sharpening(controls(100.0, 1.0, 25.0, masking))
                .kernel(Some(100), 1.0)
                .apply(width, height, &input)
        };
        let (open, masked) = (render(0.0), render(100.0));
        let flat_change = |output: &[[f32; 3]]| -> f32 {
            let (mut sum, mut count) = (0.0, 0);
            for y in 8..40 {
                for x in 8..60 {
                    let i = y * width + x;
                    sum += (output[i][1] / input[i][1]).log2().abs();
                    count += 1;
                }
            }
            sum / count as f32
        };
        let (open_flat, masked_flat) = (flat_change(&open), flat_change(&masked));
        assert!(
            open_flat > 0.01,
            "unmasked sharpening amplifies the noise: {open_flat}"
        );
        assert!(
            masked_flat < 0.1 * open_flat && masked_flat < 1e-3,
            "masked {masked_flat} vs open {open_flat}"
        );
        // The step at x = 84: contrast across it, averaged down the edge.
        let edge = |output: &[[f32; 3]]| -> f32 {
            (8..40)
                .map(|y| (output[y * width + 84][1] / output[y * width + 83][1]).log2())
                .sum::<f32>()
                / 32.0
        };
        let plain = edge(&input);
        let (open_edge, masked_edge) = (edge(&open) - plain, edge(&masked) - plain);
        assert!(open_edge > 0.2, "{open_edge}");
        assert!(
            masked_edge > 0.9 * open_edge,
            "{masked_edge} vs {open_edge}"
        );
    }

    #[test]
    fn masked_results_stay_within_reach_and_previews_are_grey() {
        let look = SpatialLook::BASE_V6.with_sharpening(controls(90.0, 2.5, 60.0, 70.0));
        let kernel = look.kernel(Some(100), 1.0);
        assert!(kernel.reach() > kernel.chroma_radius.max(kernel.sharpen_radius));
        let reach = kernel.reach() as usize;
        let input = plane(90, 70, |x, y| {
            let edge = if (x + y / 3) % 37 < 18 { 0.05 } else { 0.3 };
            [
                edge * (0.2 * noise(x, y)).exp2(),
                0.1 + 0.02 * noise(y, x),
                0.08,
            ]
        });
        let whole = kernel.apply(90, 70, &input);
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
        for preview in [SpatialPreview::Mask, SpatialPreview::Detail] {
            let shown = kernel.with_preview(preview).apply(90, 70, &input);
            assert!(shown.iter().all(|p| p[0] == p[1] && p[1] == p[2]));
            assert!(shown.iter().all(|p| (0.0..=1.0).contains(&p[0])));
            let distinct = shown
                .iter()
                .map(|p| p[0].to_bits())
                .collect::<std::collections::HashSet<_>>();
            assert!(distinct.len() > 2, "{preview:?} shows structure");
        }
        // Mask: white on the edges, black on the flat noise.
        let mask = kernel.with_preview(SpatialPreview::Mask);
        let flat = plane(40, 40, |x, y| [0.2 * (0.05 * noise(x, y)).exp2(); 3]);
        assert!(mask.apply(40, 40, &flat).iter().all(|p| p[0] < 1e-3));
        let step = plane(40, 40, |x, _| if x < 20 { [0.02; 3] } else { [0.5; 3] });
        let shown = mask.apply(40, 40, &step);
        assert_eq!(shown[20 * 40 + 20][0], 1.0);
        assert_eq!(shown[20 * 40 + 2][0], 0.0);
        // Unmasked, the mask preview is white and the detail preview is
        // mid grey where nothing is sharpened.
        let open = SpatialLook::BASE_V6.kernel(Some(100), 1.0);
        let shown = open.with_preview(SpatialPreview::Mask).apply(40, 40, &step);
        assert!(shown.iter().all(|p| p[0] == 1.0));
        let shown = open
            .with_preview(SpatialPreview::Detail)
            .apply(40, 40, &step);
        assert_eq!(shown[20 * 40 + 2][0], preview_linear(0.5));
        assert!(shown[20 * 40 + 20][0] > preview_linear(0.5));
        assert!(shown[20 * 40 + 19][0] < preview_linear(0.5));
        assert!((preview_linear(1.0) - 1.0).abs() < 1e-6 && preview_linear(-1.0) == 0.0);
    }

    #[test]
    fn radius_and_detail_change_the_sharpening() {
        let input = plane(48, 4, |x, _| if x < 24 { [0.1; 3] } else { [0.4; 3] });
        let at = |c: SharpeningControls, x: usize| {
            SpatialLook::BASE_V6
                .with_sharpening(c)
                .kernel(Some(100), 1.0)
                .apply(48, 4, &input)[2 * 48 + x][1]
        };
        let base = SharpeningControls::DEFAULT;
        // A wider radius reaches further from the edge.
        assert_eq!(at(base, 20), 0.1);
        assert!(at(controls(40.0, 3.0, 25.0, 0.0), 20) < 0.1);
        // Higher Detail lifts the halo limit on a strong edge.
        assert!(at(controls(40.0, 1.0, 100.0, 0.0), 24) > at(base, 24));
        assert!(at(controls(40.0, 1.0, 0.0, 0.0), 24) < at(base, 24));
    }

    fn presence(texture: f32, clarity: f32) -> PresenceControls {
        PresenceControls {
            texture,
            clarity,
            ..PresenceControls::DEFAULT
        }
    }

    fn log_luma(rgb: [f32; 3]) -> f32 {
        let luma = rgb[0] * LUMINANCE[0] + rgb[1] * LUMINANCE[1] + rgb[2] * LUMINANCE[2];
        (luma.max(0.0) + SpatialLook::BASE_V6.sharpening.floor).log2()
    }

    /// The `k × k` box-binned level of a plane, as a pyramid level holds it.
    fn binned(width: usize, height: usize, pixels: &[[f32; 3]], k: usize) -> Vec<[f32; 3]> {
        let (w, h) = (width / k, height / k);
        (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .map(|(x, y)| {
                let mut sum = [0.0_f32; 3];
                for dy in 0..k {
                    for dx in 0..k {
                        let rgb = pixels[(y * k + dy) * width + x * k + dx];
                        for c in 0..3 {
                            sum[c] += rgb[c];
                        }
                    }
                }
                sum.map(|v| v / (k * k) as f32)
            })
            .collect()
    }

    fn base_of(width: usize, height: usize, pixels: &[[f32; 3]], k: usize) -> ClarityBase {
        let level = binned(width, height, pixels, k);
        ClarityBase::from_binned(
            (width / k) as u32,
            (height / k) as u32,
            &level,
            k as u32,
            (0, 0),
            SpatialLook::BASE_V6.sharpening.floor,
        )
    }

    #[test]
    fn default_presence_is_process_six_bit_for_bit() {
        let look = SpatialLook::BASE_V6;
        assert_eq!(look.with_presence(PresenceControls::DEFAULT), look);
        let negative_zero = look.with_presence(presence(-0.0, -0.0));
        assert_eq!(negative_zero.key_bits(), look.key_bits());
        assert_eq!(
            SpatialLook::for_edits(
                ProcessVersion::V6,
                SharpeningControls::DEFAULT,
                PresenceControls::DEFAULT
            ),
            Some(look)
        );
        let kernel = look.kernel(Some(400), 0.5);
        assert!(!kernel.is_rich() && !kernel.has_clarity());
        assert_eq!(kernel.fine_radius + kernel.coarse_radius, 0);
        let rich = look
            .with_presence(presence(30.0, 0.0))
            .kernel(Some(400), 0.5);
        assert!(rich.is_rich() && !rich.has_clarity());
        // The rich kernel's own passes are unchanged; only the bands join.
        assert_eq!(rich.uniform(), kernel.uniform());
        assert!(rich.reach() >= kernel.reach() && rich.reach() <= MAX_KERNEL_RADIUS);
        assert_ne!(rich.rich_uniform(), kernel.rich_uniform());
        // Each control is its own key.
        let keys = [
            look.with_presence(presence(30.0, 0.0)).key_bits(),
            look.with_presence(presence(0.0, 30.0)).key_bits(),
            look.with_presence(presence(-30.0, 0.0)).key_bits(),
        ];
        assert!(keys.iter().all(|key| *key != look.key_bits()));
        assert!(keys[0] != keys[1] && keys[0] != keys[2]);
        let clarity = look.with_presence(presence(30.0, 50.0));
        assert!(clarity.has_clarity());
        assert_eq!(
            clarity.without_clarity(),
            look.with_presence(presence(30.0, 0.0))
        );
    }

    /// The peak-to-peak log luminance of row 20, columns 24..72.
    fn swing(shown: &[[f32; 3]], width: usize) -> f32 {
        let row = &shown[20 * width..][24..72];
        let logs: Vec<f32> = row.iter().map(|p| log_luma(*p)).collect();
        logs.iter().copied().fold(f32::MIN, f32::max)
            - logs.iter().copied().fold(f32::MAX, f32::min)
    }

    #[test]
    fn texture_scales_medium_detail_and_spares_the_finest() {
        let width = 96;
        let at = |texture: f32, period: f32| {
            let input = plane(width, 40, |x, _| {
                let phase = std::f32::consts::TAU * x as f32 / period;
                [0.18 * (0.3 * phase.cos()).exp2(); 3]
            });
            let kernel = SpatialLook::BASE_V6
                .with_presence(presence(texture, 0.0))
                .kernel(Some(100), 1.0);
            swing(&kernel.apply(width, 40, &input), width)
        };
        // Medium detail (a 12-pixel period) grows with Texture and fades
        // against it.
        let (neutral, more, less) = (at(0.0, 12.0), at(100.0, 12.0), at(-100.0, 12.0));
        assert!(more > 1.2 * neutral, "{more} vs {neutral}");
        assert!(less < 0.8 * neutral, "{less} vs {neutral}");
        assert!(at(50.0, 12.0) > neutral && at(50.0, 12.0) < more);
        // The finest detail (a 2-pixel period) is sharpening's: Texture
        // barely touches it.
        let fine = at(0.0, 2.0);
        assert!((at(100.0, 2.0) - fine).abs() < 0.1 * fine);
        // Large-scale tone (a 90-pixel period) is not Texture's either.
        let broad = at(0.0, 90.0);
        assert!((at(100.0, 90.0) - broad).abs() < 0.1 * broad);
        // A flat plane stays flat.
        let flat = plane(30, 30, |_, _| [0.4, 0.2, 0.1]);
        let kernel = SpatialLook::BASE_V6
            .with_presence(presence(100.0, 0.0))
            .kernel(Some(800), 1.0);
        for (a, b) in kernel.apply(30, 30, &flat).iter().zip(&flat) {
            for channel in 0..3 {
                assert!((a[channel] - b[channel]).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn clarity_scales_large_scale_contrast_and_keeps_hue() {
        let (width, height) = (320, 192);
        let input = plane(width, height, |x, y| {
            let phase = std::f32::consts::TAU * x as f32 / 96.0;
            let grey = 0.18 * (0.8 * phase.sin() + 0.1 * noise(x, y)).exp2();
            [grey * 1.2, grey, grey * 0.7]
        });
        let base = base_of(width, height, &input, 16);
        let placement = base.placement((0.5, 0.5), (1.0, 1.0));
        let sampling = ClaritySampling {
            base: &base,
            placement,
        };
        let plain = SpatialLook::BASE_V6
            .kernel(Some(100), 1.0)
            .apply(width, height, &input);
        let spread = |clarity: f32| {
            let kernel = SpatialLook::BASE_V6
                .with_presence(presence(0.0, clarity))
                .kernel(Some(100), 1.0);
            let shown = kernel.apply_with(width, height, &input, Some(sampling));
            let row = &shown[96 * width..][64..256];
            // Hue is kept: every pixel is scaled as a whole.
            for (out, plain) in row.iter().zip(&plain[96 * width..][64..256]) {
                let ratio = out[0] / plain[0];
                assert!((out[2] / plain[2] - ratio).abs() < 1e-4 * ratio);
            }
            let logs: Vec<f32> = row.iter().map(|p| log_luma(*p)).collect();
            logs.iter().copied().fold(f32::MIN, f32::max)
                - logs.iter().copied().fold(f32::MAX, f32::min)
        };
        let (neutral, more, less) = (spread(0.0), spread(100.0), spread(-100.0));
        assert!(more > 1.15 * neutral, "{more} vs {neutral}");
        assert!(less < 0.85 * neutral, "{less} vs {neutral}");
        // Without a base, Clarity is skipped: the stage is the texture-free
        // kernel's.
        let kernel = SpatialLook::BASE_V6
            .with_presence(presence(0.0, 100.0))
            .kernel(Some(100), 1.0);
        let skipped = kernel.apply(width, height, &input);
        for (a, b) in skipped.iter().zip(&plain) {
            assert!((log_luma(*a) - log_luma(*b)).abs() < 1e-5);
        }
    }

    #[test]
    fn clarity_draws_no_halo_on_a_strong_edge() {
        let (width, height) = (320, 64);
        let input = plane(
            width,
            height,
            |x, _| if x < 152 { [0.02; 3] } else { [0.4; 3] },
        );
        let base = base_of(width, height, &input, 16);
        let placement = base.placement((0.5, 0.5), (1.0, 1.0));
        let look = SpatialLook::BASE_V6.with_presence(presence(0.0, 100.0));
        let plain = SpatialLook::BASE_V6
            .kernel(Some(100), 1.0)
            .apply(width, height, &input);
        let halo = |aware: bool| {
            let mut kernel = look.kernel(Some(100), 1.0);
            if !aware {
                (kernel.guide_scale, kernel.edge_scale) = (0.0, 0.0);
            }
            let shown = kernel.apply_with(
                width,
                height,
                &input,
                Some(ClaritySampling {
                    base: &base,
                    placement,
                }),
            );
            let profile: Vec<f32> = (0..width)
                .map(|x| {
                    let i = 32 * width + x;
                    log_luma(shown[i]) - log_luma(plain[i])
                })
                .collect();
            profile.iter().map(|d| d.abs()).fold(0.0, f32::max)
        };
        // Plain bilinear upsampling against the coarse blur softens this
        // 4.3-stop edge by over half a stop at +100; the edge-aware Clarity
        // leaves it alone, but for a faint glow where the cell straddling
        // the edge (one 16-pixel block here, the worst case) leans the
        // base.
        let (aware, naive) = (halo(true), halo(false));
        assert!(naive > 0.5, "naive Clarity halos: {naive}");
        assert!(aware < 0.2 && aware < 0.35 * naive, "{aware} vs {naive}");
    }

    #[test]
    fn rich_results_stay_within_reach() {
        let input = plane(96, 80, |x, y| {
            let edge = if (x + y / 3) % 37 < 18 { 0.05 } else { 0.3 };
            [
                edge * (0.4 * noise(x, y)).exp2(),
                0.1 + 0.02 * noise(y, x),
                0.08,
            ]
        });
        let base = base_of(96, 80, &input, 8);
        let look = SpatialLook::BASE_V6
            .with_sharpening(controls(90.0, 2.5, 60.0, 70.0))
            .with_presence(presence(-60.0, 80.0));
        for scale in [1.0, 0.5] {
            let kernel = look.kernel(Some(400), scale);
            assert!(kernel.reach() <= MAX_KERNEL_RADIUS);
            let reach = kernel.reach() as usize;
            let step = 1.0 / scale;
            let sampling = |x0: usize, y0: usize| ClaritySampling {
                base: &base,
                placement: base.placement(
                    ((x0 as f64 + 0.5) * step, (y0 as f64 + 0.5) * step),
                    (step, step),
                ),
            };
            let whole = kernel.apply_with(96, 80, &input, Some(sampling(0, 0)));
            let (x0, y0, w, h) = (20, 15, 60, 50);
            let window: Vec<[f32; 3]> = (y0..y0 + h)
                .flat_map(|y| (x0..x0 + w).map(move |x| (x, y)))
                .map(|(x, y)| input[y * 96 + x])
                .collect();
            let part = kernel.apply_with(w, h, &window, Some(sampling(x0, y0)));
            for y in reach..h - reach {
                for x in reach..w - reach {
                    let (a, b) = (part[y * w + x], whole[(y + y0) * 96 + x + x0]);
                    for channel in 0..3 {
                        assert!(
                            (a[channel] - b[channel]).abs() <= 1e-5 * b[channel].abs().max(1e-3),
                            "{x},{y}: {a:?} vs {b:?}"
                        );
                    }
                }
            }
            // Texture alone reads no base, so the halo carries it exactly.
            let texture = look.without_clarity().kernel(Some(400), scale);
            let whole = texture.apply(96, 80, &input);
            let part = texture.apply(w, h, &window);
            let reach = texture.reach() as usize;
            for y in reach..h - reach {
                for x in reach..w - reach {
                    assert_eq!(part[y * w + x], whole[(y + y0) * 96 + x + x0], "{x},{y}");
                }
            }
            // The detail preview shows the bands too.
            let shown = kernel.with_preview(SpatialPreview::Detail).apply_with(
                96,
                80,
                &input,
                Some(sampling(0, 0)),
            );
            assert!(shown.iter().all(|p| p[0] == p[1] && p[1] == p[2]));
            assert!(shown.iter().all(|p| (0.0..=1.0).contains(&p[0])));
        }
    }

    fn v9(texture: f32, clarity: f32) -> SpatialLook {
        SpatialLook::BASE_V9.with_presence(presence(texture, clarity))
    }

    /// The base of a plane's `k`-binned level with cells of about `cell`
    /// developed pixels.
    fn base_with_cells(
        width: usize,
        height: usize,
        pixels: &[[f32; 3]],
        k: usize,
        cell: usize,
    ) -> ClarityBase {
        let level = binned(width, height, pixels, k);
        ClarityLevel::from_binned(
            (width / k) as u32,
            (height / k) as u32,
            &level,
            k as u32,
            (0, 0),
            SpatialLook::BASE_V6.sharpening.floor,
        )
        .base((width.max(height) / cell) as u32)
    }

    #[test]
    fn process_nine_detail_controls_map_onto_the_look() {
        let look = SpatialLook::BASE_V9;
        assert_eq!(look.with_presence_detail(PresenceControls::DEFAULT), look);
        assert_eq!(look.clarity_cells_across(), CLARITY_CELLS_ACROSS);
        let detail = |texture_threshold: f32, clarity_size: f32| {
            look.with_presence_detail(PresenceControls {
                texture_threshold,
                clarity_size,
                ..PresenceControls::DEFAULT
            })
        };
        // Threshold 0 is ungated Texture; Size spans twice to half the
        // cells across.
        assert_eq!(detail(0.0, 50.0).texture.threshold, 0.0);
        assert_eq!(detail(100.0, 50.0).texture.threshold, 4.0);
        assert_eq!(detail(50.0, 0.0).clarity_cells_across(), 320);
        assert_eq!(detail(50.0, 100.0).clarity_cells_across(), 80);
        let keys = [detail(25.0, 50.0).key_bits(), detail(50.0, 25.0).key_bits()];
        assert!(keys.iter().all(|key| *key != look.key_bits()) && keys[0] != keys[1]);
        // Older processes have no detail controls: they keep their look.
        let odd = PresenceControls {
            texture: 40.0,
            clarity: 40.0,
            texture_threshold: 10.0,
            clarity_size: 90.0,
        };
        for process in [ProcessVersion::V6, ProcessVersion::V7, ProcessVersion::V8] {
            assert_eq!(
                SpatialLook::for_edits(process, SharpeningControls::DEFAULT, odd),
                SpatialLook::for_edits(
                    process,
                    SharpeningControls::DEFAULT,
                    PresenceControls {
                        texture_threshold: 50.0,
                        clarity_size: 50.0,
                        ..odd
                    }
                )
            );
        }
        assert_ne!(
            SpatialLook::for_edits(ProcessVersion::V9, SharpeningControls::DEFAULT, odd),
            SpatialLook::for_edits(
                ProcessVersion::V9,
                SharpeningControls::DEFAULT,
                PresenceControls {
                    texture_threshold: 50.0,
                    clarity_size: 50.0,
                    ..odd
                }
            )
        );
        // Without Texture or Clarity, process 9 runs process 6's passes.
        let input = plane(64, 48, |x, y| {
            [0.1 + 0.05 * noise(x, y), 0.12, 0.08 + 0.02 * noise(y, x)]
        });
        for scale in [1.0, 0.5] {
            let (old, new) = (
                SpatialLook::BASE_V6.kernel(Some(800), scale),
                look.kernel(Some(800), scale),
            );
            assert!(!new.is_rich() && !new.has_moments());
            assert_eq!(new.uniform(), old.uniform());
            assert_eq!(new.rich_uniform(), old.rich_uniform());
            assert_eq!(new.apply(64, 48, &input), old.apply(64, 48, &input));
        }
    }

    #[test]
    fn process_nine_coarse_band_runs_on_cells_where_it_is_wide() {
        // σ 4 at 1:1 and σ 2 at 1:2 run on `2 × 2` cells; σ 1 at 1:4 does
        // not.
        let look = v9(50.0, 50.0);
        let steps = [1.0, 0.5, 0.25].map(|scale| look.kernel(Some(100), scale).coarse_step);
        assert_eq!(steps, [2, 2, 1]);
        let kernel = look.kernel(Some(100), 1.0);
        assert!(kernel.coarse_radius <= HALF_COARSE_RADIUS);
        assert!(kernel.reach() <= MAX_KERNEL_RADIUS);
        assert_eq!(kernel.cells(9, 4), (5, 2));
        assert_eq!(kernel.with_origin(3, 2).cells(9, 4), (5, 2));
        assert_eq!(kernel.with_origin(3, 2).cells(10, 5), (6, 3));
        // The moments' mean follows smooth tone as the full-resolution
        // band does: on a broad ramp Texture and Clarity see no band.
        let ramp = plane(96, 64, |x, y| [0.05 * (0.03 * (x + y) as f32).exp2(); 3]);
        let plain = SpatialLook::BASE_V6
            .kernel(Some(100), 1.0)
            .apply(96, 64, &ramp);
        let shown = v9(100.0, 0.0).kernel(Some(100), 1.0).apply(96, 64, &ramp);
        for y in 12..52 {
            for x in 12..84 {
                let i = y * 96 + x;
                assert!((log_luma(shown[i]) - log_luma(plain[i])).abs() < 2e-3);
            }
        }
    }

    #[test]
    fn process_nine_results_stay_within_reach_from_any_origin() {
        let input = plane(96, 80, |x, y| {
            let edge = if (x + y / 3) % 37 < 18 { 0.05 } else { 0.3 };
            [
                edge * (0.4 * noise(x, y)).exp2(),
                0.1 + 0.02 * noise(y, x),
                0.08,
            ]
        });
        let base = base_of(96, 80, &input, 8);
        for look in [
            v9(-60.0, 80.0).with_sharpening(controls(90.0, 2.5, 60.0, 70.0)),
            v9(70.0, -40.0),
            v9(70.0, 0.0),
        ] {
            for scale in [1.0, 0.5, 0.25] {
                let kernel = look.kernel(Some(1600), scale);
                assert!(kernel.has_moments() && kernel.reach() <= MAX_KERNEL_RADIUS);
                let reach = kernel.reach() as usize;
                let step = 1.0 / scale;
                let sampling = |x0: usize, y0: usize| ClaritySampling {
                    base: &base,
                    placement: base.placement(
                        ((x0 as f64 + 0.5) * step, (y0 as f64 + 0.5) * step),
                        (step, step),
                    ),
                };
                let whole = kernel.apply_with(96, 80, &input, Some(sampling(0, 0)));
                for (x0, y0, w, h) in [(20, 15, 60, 50), (13, 16, 63, 41), (0, 7, 96, 73)] {
                    let window: Vec<[f32; 3]> = (y0..y0 + h)
                        .flat_map(|y| (x0..x0 + w).map(move |x| (x, y)))
                        .map(|(x, y)| input[y * 96 + x])
                        .collect();
                    let part = kernel.with_origin(x0 as u32, y0 as u32).apply_with(
                        w,
                        h,
                        &window,
                        Some(sampling(x0, y0)),
                    );
                    let inner = |at: usize, from: usize, len: usize, all: usize| {
                        (from == 0 || at >= reach) && (from + len == all || at + reach < len)
                    };
                    for y in (0..h).filter(|&y| inner(y, y0, h, 80)) {
                        for x in (0..w).filter(|&x| inner(x, x0, w, 96)) {
                            let (a, b) = (part[y * w + x], whole[(y + y0) * 96 + x + x0]);
                            assert_eq!(a, b, "{scale} {x0},{y0} at {x},{y}");
                        }
                    }
                }
            }
        }
    }

    /// The C+100 thin-line regression (#172): process 6's Clarity lowers a
    /// thin line's contrast against its surround and draws a dark ghost
    /// beside it; process 9's keeps the line and all but drops the ghost.
    #[test]
    fn process_nine_clarity_keeps_thin_line_contrast() {
        let (width, height) = (512, 96);
        let input = plane(width, height, |x, _| {
            if (256..258).contains(&x) {
                [0.075; 3]
            } else {
                [0.3; 3]
            }
        });
        let base = base_with_cells(width, height, &input, 4, 32);
        let sampling = ClaritySampling {
            base: &base,
            placement: base.placement((0.5, 0.5), (1.0, 1.0)),
        };
        let logs = |look: SpatialLook| -> Vec<f32> {
            look.kernel(Some(100), 1.0)
                .apply_with(width, height, &input, Some(sampling))[48 * width..][..width]
                .iter()
                .map(|p| log_luma(*p))
                .collect()
        };
        let plain = logs(SpatialLook::BASE_V6);
        let contrast = |row: &[f32]| row[261] - row[257];
        // Three pixels and more beside the line, clear of its sharpening.
        let ghost = |row: &[f32]| {
            (236..254)
                .chain(260..278)
                .map(|x| row[x] - plain[x])
                .fold(
                    0.0_f32,
                    |worst, d| if d.abs() > worst.abs() { d } else { worst },
                )
        };
        let before = contrast(&plain);
        let old = logs(SpatialLook::BASE_V6.with_presence(presence(0.0, 100.0)));
        let new = logs(v9(0.0, 100.0));
        assert!((before - 1.96).abs() < 0.03, "{before}");
        // The defect process 6 keeps, bit for bit.
        assert!(
            contrast(&old) < before - 0.08,
            "{} vs {before}",
            contrast(&old)
        );
        assert!(ghost(&old) < -0.15, "{}", ghost(&old));
        // Process 9.
        assert!(
            contrast(&new) > before - 0.03,
            "{} vs {before}",
            contrast(&new)
        );
        assert!(ghost(&new).abs() < 0.06, "{}", ghost(&new));
    }

    #[test]
    fn process_nine_texture_spares_flat_noise_and_keeps_real_texture() {
        let width = 160;
        let log_std = |shown: &[[f32; 3]]| {
            let logs: Vec<f32> = (16..64)
                .flat_map(|y| (16..144).map(move |x| (x, y)))
                .map(|(x, y)| log_luma(shown[y * width + x]))
                .collect();
            let mean = logs.iter().sum::<f32>() / logs.len() as f32;
            (logs.iter().map(|l| (l - mean) * (l - mean)).sum::<f32>() / logs.len() as f32).sqrt()
        };
        // ISO 800 grain, about the noise model's, correlated over a couple
        // of pixels as demosaicing leaves it.
        let grain_at = |x: usize, y: usize| {
            0.08 * (noise(x, y) + noise(x + 1, y) + noise(x, y + 1) + noise(x + 1, y + 1))
        };
        let grain = plane(width, 80, |x, y| [0.18 * grain_at(x, y).exp2(); 3]);
        let render = |look: SpatialLook, input: &[[f32; 3]]| {
            look.kernel(Some(800), 1.0).apply(width, 80, input)
        };
        let flat = log_std(&render(SpatialLook::BASE_V6, &grain));
        let gain = |look: SpatialLook| log_std(&render(look, &grain)) / flat;
        let old = gain(SpatialLook::BASE_V6.with_presence(presence(100.0, 0.0)));
        let new = gain(v9(100.0, 0.0));
        assert!(old > 1.15, "{old}");
        assert!(new < 1.08, "{new} vs {old}");
        // Threshold 0 is process 6's ungated band; a higher one gates more.
        let threshold = |texture_threshold: f32| {
            gain(v9(100.0, 0.0).with_presence_detail(PresenceControls {
                texture_threshold,
                ..PresenceControls::DEFAULT
            }))
        };
        assert!(
            (threshold(0.0) - old).abs() < 0.05 * old,
            "{} vs {old}",
            threshold(0.0)
        );
        assert!(threshold(100.0) < new && new < threshold(25.0));
        // Medium detail well above the grain still grows.
        let texture = plane(width, 80, |x, y| {
            let phase = std::f32::consts::TAU * x as f32 / 12.0;
            [0.18 * (0.3 * phase.cos() + grain_at(x, y)).exp2(); 3]
        });
        let detail = |look: SpatialLook| log_std(&render(look, &texture));
        let neutral = detail(SpatialLook::BASE_V6);
        let (old, new) = (
            detail(SpatialLook::BASE_V6.with_presence(presence(100.0, 0.0))),
            detail(v9(100.0, 0.0)),
        );
        assert!(
            new > 1.15 * neutral,
            "{new} vs {neutral} (process 6: {old})"
        );
    }

    #[test]
    fn process_nine_clarity_size_widens_the_base() {
        let (width, height) = (512, 128);
        let input = plane(width, height, |x, y| {
            let phase = std::f32::consts::TAU * x as f32 / 160.0;
            [0.18 * (0.8 * phase.sin() + 0.05 * noise(x, y)).exp2(); 3]
        });
        let render = |cell: usize| {
            let base = base_with_cells(width, height, &input, 4, cell);
            v9(0.0, 100.0).kernel(Some(100), 1.0).apply_with(
                width,
                height,
                &input,
                Some(ClaritySampling {
                    base: &base,
                    placement: base.placement((0.5, 0.5), (1.0, 1.0)),
                }),
            )
        };
        let (narrow, wide) = (render(16), render(64));
        let changed = narrow
            .iter()
            .zip(&wide)
            .filter(|(a, b)| (log_luma(**a) - log_luma(**b)).abs() > 0.01)
            .count();
        assert!(changed > narrow.len() / 4, "{changed}");
    }

    /// `ℓ = log2(Y + floor)` of a grey with `log` stops of it.
    fn grey_of(log: f32) -> [f32; 3] {
        [log.exp2() - SpatialLook::BASE_V6.sharpening.floor; 3]
    }

    /// The noise model's luminance noise at `iso`, in stops of `ℓ`.
    fn model_noise(iso: u32) -> f32 {
        0.015 * (0.5 * (iso as f32 / 100.0).log2()).exp2()
    }

    /// Gaussian white noise of standard deviation 1 (Box and Muller).
    fn white(x: usize, y: usize) -> f32 {
        let u = (noise(x, y) + 0.5).max(1e-6);
        let v = noise(y + 7_919, x + 104_729) + 0.5;
        (-2.0 * u.ln()).sqrt() * (std::f32::consts::TAU * v).cos()
    }

    fn v11(sharpening: SharpeningControls) -> SpatialLook {
        SpatialLook::for_edits(ProcessVersion::V11, sharpening, PresenceControls::DEFAULT)
            .expect("process 11 has a look")
    }

    #[test]
    fn process_eleven_is_process_nine_at_base_iso() {
        let v9 = SpatialLook::BASE_V9;
        assert_eq!(
            SpatialLook::for_process(ProcessVersion::V10),
            Some(SpatialLook::BASE_V9)
        );
        assert_eq!(v11(SharpeningControls::DEFAULT), SpatialLook::BASE_V11);
        assert_ne!(SpatialLook::BASE_V11.key_bits(), v9.key_bits());
        // Base ISO, below it and unknown: no mask, the same kernel bit for
        // bit, at every level.
        for iso in [None, Some(50), Some(100)] {
            for scale in [1.0, 0.5, 0.125] {
                let kernel = SpatialLook::BASE_V11.kernel(iso, scale);
                assert!(!kernel.is_masked(), "{iso:?} {scale}");
                assert_eq!(kernel, v9.kernel(iso, scale), "{iso:?} {scale}");
            }
        }
        // Masking is process 9's at every level: only the automatic mask
        // follows the level.
        let masking = SharpeningControls {
            masking: 60.0,
            ..SharpeningControls::DEFAULT
        };
        let (v9_masked, v11_masked) = (v9.with_sharpening(masking), v11(masking));
        for scale in [1.0, 0.25] {
            assert_eq!(
                v11_masked.kernel(Some(100), scale),
                v9_masked.kernel(Some(100), scale)
            );
        }
    }

    #[test]
    fn process_eleven_masks_sharpening_against_the_noise_the_iso_adds() {
        let mask = SpatialLook::BASE_V11.mask;
        // Twice the added noise: 0.015 · √(2^stops − 1) stops.
        for (iso, added) in [
            (200, 0.015_f32),
            (400, 0.015 * 3.0_f32.sqrt()),
            (1600, 0.015 * 15.0_f32.sqrt()),
        ] {
            let (low, high) = mask.thresholds(Some(iso));
            assert!(
                (low - added).abs() < 1e-6 && (high - 3.0 * added).abs() < 1e-6,
                "{iso}"
            );
            let (coarse_low, _) = mask.thresholds_at(Some(iso), 1.0 / 16.0);
            assert!((coarse_low - 0.25 * added).abs() < 1e-6, "{iso}");
        }
        // Masking above the automatic mask takes over; below it, not.
        let strong = v11(SharpeningControls {
            masking: 100.0,
            ..SharpeningControls::DEFAULT
        });
        let weak = v11(SharpeningControls {
            masking: 5.0,
            ..SharpeningControls::DEFAULT
        });
        assert!(strong.mask.thresholds(Some(1600)).0 > mask.thresholds(Some(1600)).0);
        assert_eq!(
            weak.mask.thresholds(Some(1600)),
            mask.thresholds(Some(1600))
        );
        // Every level of every ISO stays within the tile halo.
        for iso in [Some(200), Some(1600), Some(102_400)] {
            for scale in [1.0, 0.5, 0.25, 1.0 / 16.0] {
                let kernel = SpatialLook::BASE_V11.kernel(iso, scale);
                assert!(kernel.is_masked() && kernel.reach() <= MAX_KERNEL_RADIUS);
            }
        }
    }

    /// The flat-patch noise and the edge acutance of default sharpening
    /// (#176), on white luminance noise at the noise model's level: process
    /// 10 lifts the noise by up to about ×1.5, process 11 by at most ×1.1,
    /// and keeps the acutance of 1- and 3-stop edges.
    #[test]
    fn process_eleven_spares_high_iso_noise_and_keeps_edges() {
        let (width, height) = (96, 64);
        let middle = (0.18_f32 + 0.025).log2();
        let std_of = |shown: &[[f32; 3]]| {
            let logs: Vec<f32> = (12..height - 12)
                .flat_map(|y| (12..width - 12).map(move |x| (x, y)))
                .map(|(x, y)| log_luma(shown[y * width + x]))
                .collect();
            let mean = logs.iter().sum::<f32>() / logs.len() as f32;
            (logs.iter().map(|l| (l - mean) * (l - mean)).sum::<f32>() / logs.len() as f32).sqrt()
        };
        // Higgins and Jones's acutance along a row: the sum of squared
        // gradients of `ℓ` across the edge.
        let acutance = |shown: &[[f32; 3]]| -> f32 {
            let y = height / 2;
            (30..66)
                .map(|x| log_luma(shown[y * width + x + 1]) - log_luma(shown[y * width + x]))
                .map(|d| d * d)
                .sum()
        };
        let v10 = SpatialLook::for_process(ProcessVersion::V10).expect("look");
        let v11 = SpatialLook::BASE_V11;
        for iso in [100, 400, 1600, 3200] {
            let sigma = model_noise(iso);
            let flat = plane(width, height, |x, y| grey_of(middle + sigma * white(x, y)));
            let before = std_of(&flat);
            let ratio = |look: SpatialLook| {
                std_of(&look.kernel(Some(iso), 1.0).apply(width, height, &flat)) / before
            };
            let (old, new) = (ratio(v10), ratio(v11));
            if iso == 100 {
                assert_eq!(old, new);
                assert!(new < 1.05, "{new}");
            } else {
                assert!(old > 1.15, "ISO {iso}: process 10 {old}");
                assert!(new < 1.1, "ISO {iso}: process 11 {new} (process 10 {old})");
            }
            for stops in [1.0_f32, 3.0] {
                // A step blurred like a lens's, about 0.7 px.
                let edge = plane(width, height, |x, _| {
                    let z = (x as f32 + 0.5 - 48.0) / 0.7;
                    grey_of(middle - 0.5 * stops + stops / (1.0 + (-1.702 * z).exp()))
                });
                let at = |look: SpatialLook| {
                    acutance(&look.kernel(Some(iso), 1.0).apply(width, height, &edge))
                };
                let (plain, old, new) = (acutance(&edge), at(v10), at(v11));
                assert!(old > 1.3 * plain, "{stops} stops: {old} vs {plain}");
                assert!(new > 0.97 * old, "ISO {iso}, {stops} stops: {new} vs {old}");
            }
        }
    }

    /// Defringe (#173) is the stage's pre-pass: off, the look's key and
    /// output are unchanged; on, the stage filters the defringed plane and
    /// its reach grows by the pre-pass's.
    #[test]
    fn defringe_is_a_keyed_pre_pass_of_the_stage() {
        use crate::defringe::DefringeControls;
        let base = SpatialLook::BASE_V6;
        assert_eq!(base.with_defringe(DefringeControls::OFF), base);
        assert_eq!(
            base.with_defringe(DefringeControls::OFF).key_bits(),
            base.key_bits()
        );
        let controls = DefringeControls {
            purple_amount: 12.0,
            green_amount: 6.0,
            ..DefringeControls::OFF
        };
        let look = base.with_defringe(controls);
        assert_ne!(look.key_bits(), base.key_bits());
        let (width, height) = (24, 20);
        let pixels: Vec<[f32; 3]> = (0..width * height)
            .map(|i| {
                let (x, y) = (i % width, i / width);
                if (6..12).contains(&x) && (6..12).contains(&y) {
                    [4.0, 3.9, 3.8]
                } else if (12..15).contains(&x) && (6..12).contains(&y) {
                    [0.2, 0.05, 0.35]
                } else {
                    [0.04, 0.04, 0.04]
                }
            })
            .collect();
        let kernel = look.kernel(Some(200), 1.0);
        let plain = base.kernel(Some(200), 1.0);
        assert_eq!(kernel.reach(), plain.reach());
        assert_eq!(
            kernel.full_reach(),
            plain.reach() + controls.kernel(1.0).reach()
        );
        let pre = controls.kernel(1.0).apply(width, height, &pixels);
        assert_ne!(pre, pixels);
        assert_eq!(
            kernel.apply(width, height, &pixels),
            plain.apply(width, height, &pre)
        );
    }

    /// Process 17 (#321): at the defaults the look is process 16's bit for
    /// bit, earlier processes ignore the controls, and Luminance is a keyed
    /// pre-pass before Defringe.
    #[test]
    fn noise_reduction_defaults_are_process_16_and_luminance_is_a_pre_pass() {
        use crate::defringe::DefringeControls;
        use crate::noise_reduction::NoiseReductionControls;
        let edits = |process, noise| EditParameters {
            noise,
            ..EditParameters::with_process(process, crate::ExposureEv::new(0.0).unwrap())
        };
        let defaults = NoiseReductionControls::DEFAULT;
        let v16 = SpatialLook::for_parameters(&edits(ProcessVersion::V16, defaults));
        let v17 = SpatialLook::for_parameters(&edits(ProcessVersion::V17, defaults));
        assert_eq!(v16, v17);
        assert_eq!(v16.map(|l| l.key_bits()), v17.map(|l| l.key_bits()));
        for iso in [None, Some(100), Some(3200), Some(25_600)] {
            for scale in [1.0, 0.5, 0.25] {
                let (a, b) = (
                    v16.unwrap().kernel(iso, scale),
                    v17.unwrap().kernel(iso, scale),
                );
                assert_eq!(a, b);
            }
        }
        let controls = NoiseReductionControls {
            luminance: 60.0,
            luminance_contrast: 20.0,
            colour: 50.0,
            colour_detail: 80.0,
            colour_smoothness: 90.0,
            ..defaults
        };
        assert_eq!(
            SpatialLook::for_parameters(&edits(ProcessVersion::V16, controls)),
            v16,
            "process 16 ignores the controls"
        );
        let look = SpatialLook::for_parameters(&edits(ProcessVersion::V17, controls))
            .expect("process 17 has a stage")
            .with_defringe(DefringeControls {
                purple_amount: 10.0,
                ..DefringeControls::OFF
            });
        assert_ne!(look.key_bits(), v17.unwrap().key_bits());
        let kernel = look.kernel(Some(3200), 1.0);
        assert!(kernel.noise.is_active());
        assert_eq!(
            kernel.full_reach(),
            kernel.reach() + kernel.defringe.reach() + kernel.noise.reach()
        );
        // Colour: twice the automatic radius (up to its cap), a narrower
        // luminance range, a heavier tail.
        let automatic = v17.unwrap().kernel(Some(400), 1.0);
        let coloured = look.kernel(Some(400), 1.0);
        assert!(coloured.chroma_radius > automatic.chroma_radius);
        assert!(coloured.range_scale > automatic.range_scale);
        let (width, height) = (40, 36);
        let pixels = textured(width, height);
        let denoised = kernel.noise.apply(width, height, &pixels);
        let defringed = kernel.defringe.apply(width, height, &denoised);
        let mut rest = kernel;
        rest.noise = NoiseReductionKernel::OFF;
        rest.defringe = crate::defringe::DefringeKernel::OFF;
        assert_eq!(
            kernel.apply(width, height, &pixels),
            rest.apply(width, height, &defringed)
        );
        // The noise preview is the pre-pass's mask alone.
        assert_eq!(
            kernel
                .with_preview(SpatialPreview::Noise)
                .apply(width, height, &pixels),
            kernel
                .noise
                .with_preview(true)
                .apply(width, height, &pixels)
        );
        // Colour 0 turns the chroma average off.
        let off = SpatialLook::BASE_V11
            .with_noise_reduction(NoiseReductionControls {
                colour: 0.0,
                ..defaults
            })
            .kernel(Some(6400), 1.0);
        assert_eq!(off.chroma_radius, 0);
    }

    /// Colour (#321) widens the chroma average over the whole slider at
    /// every ISO, up to its cap, and 25 is the automatic radius exactly.
    #[test]
    fn colour_widens_the_chroma_radius_over_the_whole_slider() {
        use crate::noise_reduction::NoiseReductionControls;
        let base = SpatialLook::BASE_V11;
        for iso in [Some(100), Some(800), Some(3200), Some(25_600)] {
            let sigma = |colour: f32| {
                base.with_noise_reduction(NoiseReductionControls {
                    colour,
                    ..NoiseReductionControls::DEFAULT
                })
                .chroma
                .sigma_for(iso)
            };
            assert_eq!(sigma(25.0), base.chroma.sigma_for(iso), "{iso:?}");
            assert_eq!(sigma(0.0), 0.0);
            let steps: Vec<f32> = (0..=10).map(|step| sigma(10.0 * step as f32)).collect();
            assert!(
                steps.windows(2).all(|pair| pair[1] > pair[0]),
                "{iso:?}: {steps:?}"
            );
            assert_eq!(sigma(100.0), ChromaNoiseReduction::MAX_SCALED_SIGMA);
        }
    }

    #[test]
    fn colour_smoothness_reshapes_the_chroma_taps_within_the_reach() {
        let chroma = SpatialLook::BASE_V6.chroma;
        for smoothness in [-1.0, -0.4, 0.0, 0.5, 1.0] {
            for sigma in [0.3, 1.0, 2.5, 4.0, 6.0] {
                let shaped = ChromaNoiseReduction {
                    smoothness,
                    ..chroma
                };
                let (taps, radius) = shaped.taps(sigma);
                assert!(radius <= MAX_KERNEL_RADIUS);
                assert!(
                    (sum(&taps, radius) - 1.0).abs() < 1e-5,
                    "{smoothness} {sigma}"
                );
                let plain = variance(&gaussian_taps(sigma).0, gaussian_taps(sigma).1);
                let ours = variance(&taps, radius);
                if smoothness > 0.0 {
                    assert!(ours > plain, "{smoothness} {sigma}");
                } else if smoothness < 0.0 {
                    assert!(ours < plain, "{smoothness} {sigma}");
                } else {
                    assert_eq!(taps, gaussian_taps(sigma).0);
                }
            }
        }
    }

    const IDENTITY: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

    fn detail_mask(shape: LocalShape, texture: f32, clarity: f32) -> LocalMask {
        LocalMask {
            parts: LocalParts::NONE,
            shape,
            invert: false,
            edits: LocalEdits {
                texture,
                clarity,
                ..LocalEdits::NONE
            },
        }
    }

    /// A linear mask at full weight over the whole frame.
    const EVERYWHERE: LocalShape = LocalShape::Linear {
        start: (0.0, 2.0),
        end: (0.0, 3.0),
    };

    /// A radial mask in the top-left part of the frame.
    const CORNER: LocalShape = LocalShape::Radial {
        centre: (0.25, 0.3),
        radius: (0.15, 0.15),
        angle: 0.0,
        feather: 0.5,
        roundness: 1.0,
    };

    fn textured(width: usize, height: usize) -> Vec<[f32; 3]> {
        plane(width, height, |x, y| {
            let edge = if (x + y / 3) % 37 < 18 { 0.05 } else { 0.3 };
            let phase = std::f32::consts::TAU * x as f32 / 12.0;
            [
                edge * (0.4 * noise(x, y) + 0.3 * phase.cos()).exp2(),
                0.1 + 0.02 * noise(y, x),
                0.08,
            ]
        })
    }

    /// `look` with the local terms of `masks`, and their fields over a
    /// `width × height` developed frame.
    fn local_of(
        look: SpatialLook,
        masks: &LocalMasks,
        size: (usize, usize),
    ) -> (SpatialLook, MaskFields) {
        let (texture, clarity) = masks.detail_terms();
        (
            look.with_local(LocalTerms { texture, clarity }),
            masks.detail_fields((size.0 as f64, size.1 as f64), IDENTITY),
        )
    }

    /// The detail of a plane at `scale` whose pixel `(0, 0)` is level
    /// pixel `origin`.
    fn detail(
        fields: &MaskFields,
        global: (f32, f32),
        scale: f64,
        origin: (usize, usize),
    ) -> LocalDetail<'_> {
        let step = 1.0 / scale;
        LocalDetail {
            fields,
            scene: RangeScene::IDENTITY,
            texture: global.0,
            clarity: global.1,
            first: (
                (origin.0 as f64 + 0.5) * step,
                (origin.1 as f64 + 0.5) * step,
            ),
            step: (step, step),
        }
    }

    #[test]
    fn local_terms_are_their_own_key_and_turn_the_rich_passes_on() {
        for look in [SpatialLook::BASE_V6, SpatialLook::BASE_V9] {
            assert_eq!(look.without_local(), look);
            let texture = look.with_local(LocalTerms {
                texture: true,
                clarity: false,
            });
            let clarity = look.with_local(LocalTerms {
                texture: false,
                clarity: true,
            });
            let keys = [look.key_bits(), texture.key_bits(), clarity.key_bits()];
            assert!(keys[0] != keys[1] && keys[0] != keys[2] && keys[1] != keys[2]);
            assert!(!texture.has_clarity() && clarity.has_clarity());
            assert_eq!(clarity.without_clarity(), look);
            // The local kernel's bands are the global Texture's.
            let kernel = texture.kernel(Some(400), 0.5);
            let global = look
                .with_presence(presence(30.0, 0.0))
                .kernel(Some(400), 0.5);
            assert!(kernel.is_rich() && kernel.is_local() && !kernel.has_clarity());
            assert_eq!(kernel.texture_amount, 0.0);
            assert_eq!(
                (kernel.fine_taps, kernel.coarse_taps, kernel.coarse_step),
                (global.fine_taps, global.coarse_taps, global.coarse_step)
            );
            assert_eq!(
                (kernel.reach(), kernel.gate_noise),
                (global.reach(), global.gate_noise)
            );
            let clarity = clarity.kernel(Some(400), 0.5);
            assert!(clarity.has_clarity() && !clarity.without_clarity().has_clarity());
            // Without its base, a Clarity-only kernel is the plain one.
            assert!(!clarity.without_clarity().is_rich());
        }
    }

    /// A pixel outside every mask is exactly as without masks, and one
    /// under a full mask exactly as under the global controls at the sum,
    /// whatever the global controls and the process.
    #[test]
    fn local_detail_is_exact_outside_masks_and_global_under_a_full_one() {
        let (width, height) = (128, 96);
        let input = textured(width, height);
        let base = base_of(width, height, &input, 8);
        let sampling = ClaritySampling {
            base: &base,
            placement: base.placement((0.5, 0.5), (1.0, 1.0)),
        };
        for look in [SpatialLook::BASE_V6, SpatialLook::BASE_V9] {
            for global in [(0.0, 0.0), (20.0, -30.0), (0.0, 45.0)] {
                let plain = look.with_presence(presence(global.0, global.1));
                let render = |masks: &LocalMasks| {
                    let (local, fields) = local_of(plain, masks, (width, height));
                    let detail = detail(&fields, global, 1.0, (0, 0));
                    local.kernel(Some(400), 1.0).apply_local(
                        width,
                        height,
                        &input,
                        Some(sampling),
                        Some(detail),
                    )
                };
                let expected = |texture: f32, clarity: f32| {
                    look.with_presence(presence(texture, clarity))
                        .kernel(Some(400), 1.0)
                        .apply_with(width, height, &input, Some(sampling))
                };
                let full = LocalMasks::new([detail_mask(EVERYWHERE, 40.0, -50.0)]);
                assert_eq!(
                    render(&full),
                    expected(global.0 + 40.0, global.1 - 50.0),
                    "{global:?}"
                );
                // The sums clamp to the controls' range.
                let twice = LocalMasks::new([
                    detail_mask(EVERYWHERE, 80.0, -90.0),
                    detail_mask(EVERYWHERE, 80.0, -90.0),
                ]);
                assert_eq!(render(&twice), expected(100.0, -100.0), "{global:?}");
                // Texture only: Clarity stays the global one.
                let texture = LocalMasks::new([detail_mask(EVERYWHERE, 40.0, 0.0)]);
                assert_eq!(render(&texture), expected(global.0 + 40.0, global.1));
                // Outside a corner mask, exactly the global look.
                let corner = LocalMasks::new([detail_mask(CORNER, 60.0, 70.0)]);
                let (_, fields) = local_of(plain, &corner, (width, height));
                let shown = render(&corner);
                let without = expected(global.0, global.1);
                let (mut inside, mut changed) = (0, 0);
                for y in 0..height {
                    for x in 0..width {
                        let point = (x as f64 + 0.5, y as f64 + 0.5);
                        let (a, b) = (shown[y * width + x], without[y * width + x]);
                        if fields.detail_at(point, [0.18; 3]) == (0.0, 0.0) {
                            assert_eq!(a, b, "{global:?} at {x},{y}");
                        } else {
                            inside += 1;
                            changed += usize::from(a != b);
                        }
                    }
                }
                assert!(inside > 500 && changed > inside / 2, "{inside} {changed}");
            }
        }
    }

    /// A region of a plane, at any level, is the whole plane's there:
    /// the masks are placed by the plane's first pixel and step.
    #[test]
    fn local_detail_stays_exact_over_regions_and_levels() {
        let (width, height) = (96, 80);
        let input = textured(width, height);
        let base = base_of(width, height, &input, 8);
        let masks = LocalMasks::new([
            detail_mask(CORNER, 70.0, 60.0),
            detail_mask(
                LocalShape::Linear {
                    start: (0.9, 0.0),
                    end: (0.5, 0.0),
                },
                -50.0,
                -40.0,
            ),
        ]);
        for look in [SpatialLook::BASE_V6, SpatialLook::BASE_V9] {
            for scale in [1.0, 0.5, 0.25] {
                // The developed frame is the plane at full size.
                let developed = (
                    (width as f64 / scale) as usize,
                    (height as f64 / scale) as usize,
                );
                let global = (10.0, 20.0);
                let (local, fields) =
                    local_of(look.with_presence(presence(10.0, 20.0)), &masks, developed);
                let kernel = local.kernel(Some(1600), scale);
                let reach = kernel.reach() as usize;
                let step = 1.0 / scale;
                let sampling = |x0: usize, y0: usize| ClaritySampling {
                    base: &base,
                    placement: base.placement(
                        ((x0 as f64 + 0.5) * step, (y0 as f64 + 0.5) * step),
                        (step, step),
                    ),
                };
                let whole = kernel.apply_local(
                    width,
                    height,
                    &input,
                    Some(sampling(0, 0)),
                    Some(detail(&fields, global, scale, (0, 0))),
                );
                for (x0, y0, w, h) in [(20, 15, 60, 50), (13, 16, 63, 41), (0, 7, 96, 73)] {
                    let window: Vec<[f32; 3]> = (y0..y0 + h)
                        .flat_map(|y| (x0..x0 + w).map(move |x| (x, y)))
                        .map(|(x, y)| input[y * width + x])
                        .collect();
                    let part = kernel.with_origin(x0 as u32, y0 as u32).apply_local(
                        w,
                        h,
                        &window,
                        Some(sampling(x0, y0)),
                        Some(detail(&fields, global, scale, (x0, y0))),
                    );
                    let inner = |at: usize, from: usize, len: usize, all: usize| {
                        (from == 0 || at >= reach) && (from + len == all || at + reach < len)
                    };
                    for y in (0..h).filter(|&y| inner(y, y0, h, height)) {
                        for x in (0..w).filter(|&x| inner(x, x0, w, width)) {
                            let (a, b) = (part[y * w + x], whole[(y + y0) * width + x + x0]);
                            assert_eq!(a, b, "{scale} {x0},{y0} at {x},{y}");
                        }
                    }
                }
            }
        }
    }

    /// Defringe (#173) and local Texture and Clarity (#198) compose: both
    /// key the stage, a plane no mask reaches keeps Defringe, and under a
    /// mask the stage filters the defringed plane with the mask's detail.
    #[test]
    fn defringe_runs_before_local_detail() {
        use crate::defringe::DefringeControls;
        let controls = DefringeControls {
            purple_amount: 15.0,
            green_amount: 10.0,
            ..DefringeControls::OFF
        };
        let (width, height) = (96, 80);
        let mut input = textured(width, height);
        for y in 20..60 {
            for x in 40..44 {
                input[y * width + x] = [0.3, 0.06, 0.45];
            }
            for x in 44..60 {
                input[y * width + x] = [3.0, 3.0, 2.9];
            }
        }
        let base = base_of(width, height, &input, 8);
        let sampling = ClaritySampling {
            base: &base,
            placement: base.placement((0.5, 0.5), (1.0, 1.0)),
        };
        let masks = LocalMasks::new([detail_mask(EVERYWHERE, 40.0, 30.0)]);
        for look in [SpatialLook::BASE_V6, SpatialLook::BASE_V9] {
            let defringed = look.with_defringe(controls);
            let (local, fields) = local_of(defringed, &masks, (width, height));
            assert_eq!(local.without_local(), defringed);
            let (plain_local, _) = local_of(look, &masks, (width, height));
            let keys = [
                look.key_bits(),
                defringed.key_bits(),
                plain_local.key_bits(),
                local.key_bits(),
            ];
            for (i, a) in keys.iter().enumerate() {
                for b in &keys[i + 1..] {
                    assert_ne!(a, b);
                }
            }
            let kernel = local.kernel(Some(400), 1.0);
            assert!(kernel.defringe.is_active() && kernel.is_local());
            assert_eq!(
                kernel.full_reach(),
                kernel.reach() + controls.kernel(1.0).reach()
            );
            let pre = controls.kernel(1.0).apply(width, height, &input);
            assert_ne!(pre, input);
            let detail = detail(&fields, (0.0, 0.0), 1.0, (0, 0));
            assert_eq!(
                kernel.apply_local(width, height, &input, Some(sampling), Some(detail)),
                plain_local.kernel(Some(400), 1.0).apply_local(
                    width,
                    height,
                    &pre,
                    Some(sampling),
                    Some(detail)
                )
            );
        }
    }

    #[test]
    fn local_ranges_read_the_plane_under_the_scene() {
        // Texture on L* 60 and up: mid grey (L* 49.5) is outside, but the
        // same plane pixel at +1 EV (L* 66) is inside, as the final pass,
        // which reads it after exposure, selects it.
        let bright = LocalShape::Luminance {
            low: 60.0,
            high: 100.0,
            feather: 0.0,
        };
        let masks = LocalMasks::new([detail_mask(bright, 70.0, 0.0)]);
        let (local, fields) = local_of(SpatialLook::BASE_V9, &masks, (64, 64));
        let kernel = local.kernel(Some(100), 1.0);
        let plain = detail(&fields, (0.0, 0.0), 1.0, (0, 0));
        let grey = [0.18_f32; 3];
        let own = (kernel.texture_amount, kernel.clarity_amount);
        assert_eq!(plain.amounts(&kernel, 10, 10, grey), own);
        let exposed = LocalDetail {
            scene: RangeScene {
                exposure: 2.0,
                ..RangeScene::IDENTITY
            },
            ..plain
        };
        assert_ne!(exposed.amounts(&kernel, 10, 10, grey), own);
        assert_eq!(
            exposed.amounts(&kernel, 10, 10, grey),
            plain.amounts(&kernel, 10, 10, [0.36; 3]),
            "the scene is the pixel the ranges read"
        );
    }

    /// The one difference left between where the stage's ranges and the
    /// final pass's sample (#198, step 6): the stage reads its input, the
    /// final pass the stage's output. At Texture ±100 on a strongly
    /// textured plane, a narrow luminance range (4 L*) moves by 0.03 on
    /// average and 0.31 at worst, at texture scale; the bounds pin that.
    #[test]
    fn the_stage_s_own_output_is_the_one_difference_in_a_range_s_sample() {
        let (width, height) = (96, 64);
        let input = textured(width, height);
        let range = LocalShape::Luminance {
            low: 36.0,
            high: 40.0,
            feather: 1.0,
        };
        for amount in [100.0, -100.0] {
            let masks = LocalMasks::new([detail_mask(range, amount, 0.0)]);
            let (local, fields) = local_of(SpatialLook::BASE_V9, &masks, (width, height));
            let kernel = local.kernel(Some(100), 1.0);
            let detail = detail(&fields, (0.0, 0.0), 1.0, (0, 0));
            let output = kernel.apply_local(width, height, &input, None, Some(detail));
            assert_ne!(output, input);
            let field = &fields.as_slice()[0];
            let (mut sum, mut worst, mut fading) = (0.0_f64, 0.0_f32, 0);
            for y in 0..height {
                for x in 0..width {
                    let (i, point) = (y * width + x, detail.point(x, y));
                    let before = field.weight(point, input[i]);
                    let difference = (field.weight(point, output[i]) - before).abs();
                    sum += f64::from(difference);
                    worst = worst.max(difference);
                    fading += usize::from(before > 0.0 && before < 1.0);
                }
            }
            let mean = sum / (width * height) as f64;
            assert!(fading > width * height / 2, "the range fades the plane");
            assert!(mean > 0.005 && mean < 0.04, "texture {amount}: mean {mean}");
            assert!(worst < 0.4, "texture {amount}: worst {worst}");
        }
    }

    #[test]
    fn local_detail_uniform_carries_the_masks_and_terms() {
        let masks = LocalMasks::new([
            detail_mask(CORNER, 70.0, 0.0),
            detail_mask(EVERYWHERE, 0.0, -40.0),
        ]);
        let (local, fields) = local_of(SpatialLook::BASE_V9, &masks, (300, 200));
        assert_eq!(fields.len(), 2);
        let kernel = local.kernel(Some(100), 1.0);
        let detail = detail(&fields, (5.0, -6.0), 0.5, (3, 4));
        let uniform = detail.uniform(&kernel);
        assert_eq!(uniform[..4], [7.0, 9.0, 2.0, 2.0]);
        assert_eq!(uniform[4..12], [2.0, 5.0, -6.0, 3.0, 1.0, 1.0, 100.0, 0.0]);
        for (index, field) in fields.as_slice().iter().enumerate() {
            let start = 12 + index * DETAIL_MASK_FLOATS;
            assert_eq!(uniform[start..start + 16], field.uniform()[..16]);
            assert_eq!(
                uniform[start + 16..start + 20],
                [field.edits.texture, field.edits.clarity, 0.0, 0.0]
            );
        }
        assert!(
            uniform[12 + 2 * DETAIL_MASK_FLOATS..DETAIL_SCENE_AT]
                .iter()
                .all(|v| *v == 0.0)
        );
        assert_eq!(uniform[DETAIL_SCENE_AT..], RangeScene::IDENTITY.uniform());
        // A kernel without Clarity (no base yet) tells the GPU so.
        assert_eq!(detail.uniform(&kernel.without_clarity())[7], 1.0);
        // The scene the ranges read under rides at the end.
        let scene = RangeScene {
            exposure: 2.0,
            ..RangeScene::IDENTITY
        };
        let under = LocalDetail { scene, ..detail };
        assert_eq!(under.uniform(&kernel)[DETAIL_SCENE_AT + 12], 2.0);
    }
}
