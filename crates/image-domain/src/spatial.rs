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

use crate::local_contrast::{ClarityBase, ClarityPlacement};
use crate::{LUMINANCE, ProcessVersion};

/// The furthest a [`SpatialKernel`] reaches, in level pixels per axis.
pub const MAX_KERNEL_RADIUS: u32 = 12;
/// Tap slots per kernel (radius 0..=12, padded to whole `vec4`s).
pub const KERNEL_TAPS: usize = 16;
/// `f32` values in [`SpatialKernel::uniform`].
pub const SPATIAL_UNIFORM_LEN: usize = 3 * KERNEL_TAPS + 12;
/// `f32` values in [`SpatialKernel::rich_uniform`] (#128).
pub const RICH_UNIFORM_LEN: usize = 2 * KERNEL_TAPS + 12;
/// The narrowest edge-mask window, in level pixels: below one pixel the
/// local contrast of a coarse level would no longer see its edges.
pub const MIN_MASK_LEVEL_SIGMA: f64 = 1.0;
/// Values in [`SpatialLook::key_bits`].
pub const SPATIAL_KEY_BITS: usize = 23;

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

/// The Detail ▸ Presence controls (#128), in slider units `-100..=100`. At
/// 0 (the default) each is off and the stage is exactly what it is without
/// them; see [`SpatialLook::with_presence`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PresenceControls {
    /// Medium-scale local contrast: positive brings out surface detail,
    /// negative smooths it (skin) without touching the finest detail.
    pub texture: f32,
    /// Large-scale, midtone-weighted local contrast: positive adds depth
    /// and punch, negative softens.
    pub clarity: f32,
}

impl PresenceControls {
    pub const DEFAULT: Self = Self {
        texture: 0.0,
        clarity: 0.0,
    };
    pub const MIN: f32 = -100.0;
    pub const MAX: f32 = 100.0;

    pub fn is_default(&self) -> bool {
        *self == Self::DEFAULT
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
}

impl SpatialPreview {
    pub const fn code(self) -> u32 {
        match self {
            Self::Off => 0,
            Self::Mask => 1,
            Self::Detail => 2,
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
}

impl EdgeMask {
    /// The window of the mask at sharpening radius `sigma`: wide enough to
    /// cover the halo the unsharp mask draws beside an edge.
    pub fn sigma_for(sharpen_sigma: f32) -> f32 {
        sharpen_sigma + 0.6
    }

    /// The local contrast (stops) below which nothing is sharpened and
    /// above which everything is, for a capture at `iso`. Both are 0 while
    /// the mask is off.
    pub fn thresholds(&self, iso: Option<u32>) -> (f32, f32) {
        if self.strength <= 0.0 {
            return (0.0, 0.0);
        }
        let stops = iso.map_or(0.0, |iso| {
            (iso.max(1) as f32 / ChromaNoiseReduction::BASE_ISO as f32)
                .log2()
                .max(0.0)
        });
        let centre = self.strength * self.threshold * self.noise * (0.5 * stops).exp2();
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
}

/// What a process's spatial stage does, in developed-frame units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpatialLook {
    pub sharpening: Sharpening,
    pub chroma: ChromaNoiseReduction,
    pub mask: EdgeMask,
    pub texture: Texture,
    pub clarity: Clarity,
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
        mask: EdgeMask {
            strength: 0.0,
            sigma: 1.5,
            noise: 0.015,
            threshold: 10.0,
        },
        texture: Texture {
            amount: 0.0,
            fine_sigma: 1.0,
            coarse_sigma: 4.0,
            limit: 0.35,
        },
        clarity: Clarity {
            amount: 0.0,
            limit: 1.0,
            midtone_sigma: 2.5,
            guide_range: 0.5,
            edge_range: 0.5,
        },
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
        }
    }

    /// The look process `process` applies under the user's sharpening and
    /// presence controls; processes 1 to 5 have none.
    pub fn for_edits(
        process: ProcessVersion,
        sharpening: SharpeningControls,
        presence: PresenceControls,
    ) -> Option<Self> {
        Self::for_process(process)
            .map(|look| look.with_sharpening(sharpening).with_presence(presence))
    }

    /// Whether Clarity is on, so the stage needs a [`ClarityBase`].
    pub fn has_clarity(&self) -> bool {
        self.clarity.amount != 0.0
    }

    /// The look without Clarity: what a plane is filtered with while its
    /// photo's base is not yet built.
    pub fn without_clarity(self) -> Self {
        Self {
            clarity: Clarity {
                amount: 0.0,
                ..self.clarity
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
        let (mask_low, mask_high) = self.mask.thresholds(iso);
        let (mask_taps, mask_radius) = if mask_high > 0.0 {
            gaussian_taps((f64::from(self.mask.sigma) * scale).max(MIN_MASK_LEVEL_SIGMA))
        } else {
            gaussian_taps(0.0)
        };
        let rich = self.texture.amount != 0.0 || self.clarity.amount != 0.0;
        let band = |sigma: f32| {
            if rich {
                gaussian_taps(f64::from(sigma) * scale)
            } else {
                gaussian_taps(0.0)
            }
        };
        let (fine_taps, fine_radius) = band(self.texture.fine_sigma);
        let (coarse_taps, coarse_radius) = band(self.texture.coarse_sigma);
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
            preview: SpatialPreview::Off,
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
    pub preview: SpatialPreview,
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
    /// `ℓ` along the row.
    bands: Vec<[f32; 2]>,
}

/// Where a rich kernel reads Clarity's base for one plane (#128).
#[derive(Clone, Copy, Debug)]
pub struct ClaritySampling<'a> {
    pub base: &'a ClarityBase,
    pub placement: ClarityPlacement,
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
            if self.coarse_radius > reach {
                reach = self.coarse_radius;
            }
        }
        reach
    }

    /// Whether Texture or Clarity is on (#128): the stage runs its rich
    /// passes. Otherwise it runs exactly the passes it had before them.
    pub const fn is_rich(&self) -> bool {
        self.texture_amount != 0.0 || self.clarity_amount != 0.0
    }

    /// Whether Clarity is on, so a [`ClaritySampling`] is read.
    pub const fn has_clarity(&self) -> bool {
        self.clarity_amount != 0.0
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
    /// `[clarity_amount, clarity_softness, midtone_scale, guide_scale]` and
    /// `[edge_scale, 0, 0, 0]`.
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
            0.0,
            0.0,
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
            self.finish_row_with(&window, y - first, clarity.map(|sampling| (sampling, y)))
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
        let bands = if self.is_rich() {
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
        SpatialRow {
            prepared,
            rows,
            moments,
            bands,
        }
    }

    /// The second (column) pass for one output row. `window` holds, in
    /// order, every plane row within [`Self::reach`] of it (fewer at the
    /// plane's top and bottom edges), and `centre` is the output row's
    /// index in `window`. Rows outside the window count as outside the
    /// plane.
    pub fn finish_row(&self, window: &[&SpatialRow], centre: usize) -> Vec<[f32; 3]> {
        self.finish_row_with(window, centre, None)
    }

    /// [`Self::finish_row`] for plane row `y` of a plane whose Clarity
    /// base `clarity` places, given as `(sampling, y)` (#128). Without one,
    /// Clarity is skipped; a kernel that is not [`Self::is_rich`] runs
    /// exactly [`Self::finish_row`]'s operations.
    pub fn finish_row_with(
        &self,
        window: &[&SpatialRow],
        centre: usize,
        clarity: Option<(ClaritySampling<'_>, usize)>,
    ) -> Vec<[f32; 3]> {
        if self.is_rich() {
            return self.finish_rich_row(window, centre, clarity);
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
                match self.preview {
                    SpatialPreview::Off => {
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
        clarity: Option<(ClaritySampling<'_>, usize)>,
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
                let texture = self.texture_amount * soft_limit(band, self.texture_softness);
                let clarity = clarity.map_or(0.0, |(sampling, y)| {
                    let placement = sampling.placement;
                    let u = placement.u0 + x as f32 * placement.du;
                    let v = placement.v0 + y as f32 * placement.dv;
                    let base = sampling.base.sample(u, v, coarse, self.guide_scale);
                    let difference = base - placement.midtone;
                    let straddle = pixel.sharpen_log - coarse;
                    let weight = (-(difference * difference) * self.midtone_scale).exp()
                        * (-(straddle * straddle) * self.edge_scale).exp();
                    self.clarity_amount
                        * (weight * soft_limit(coarse - base, self.clarity_softness))
                });
                let stops = sharpening + texture + clarity;
                match self.preview {
                    SpatialPreview::Off => {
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
        PresenceControls { texture, clarity }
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
}
