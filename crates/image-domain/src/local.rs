//! Masked local adjustments (#198): linear and radial masks, each with a
//! few edits that apply in proportion to its weight.
//!
//! A mask is placed in the *as-shot* frame (the stored frame under its
//! EXIF orientation, before the user's quarter turns and flip), so it
//! stays on the content through every geometry edit. [`LocalMasks`] holds
//! the masks of one edit state as placed; [`LocalMasks::fields`] resolves
//! them into the stored (developed) frame the final pass evaluates them
//! in, as [`MaskFields`].
//!
//! At each pixel every mask's weight `wᵢ` is evaluated once ([`Mask`],
//! `0..=1`, position only) and the edits are summed:
//!
//! - **Exposure**: `e = Σ wᵢ·EVᵢ`, clamped to ±[`LOCAL_EXPOSURE_MAX`],
//!   applied as [`LocalExposure`] with its highlight protection at 0, after
//!   the photo's exposure and before the post-crop vignette;
//! - **Temp and Tint**: `t = Σ wᵢ·tᵢ`, each clamped to ±100, set a
//!   chromatic adaptation in Bradford cone space just before local
//!   Exposure ([`LocalEdits::adapt`]): a diagonal cone gain `2^(t/100·A +
//!   n/100·B)`, normalised so a neutral keeps its luminance. Because the
//!   log gains are linear in Temp and Tint, summing the controls is the
//!   design's `Π gᵢ^wᵢ`;
//! - **Contrast, Highlights, Shadows and Saturation**: `p = p_global + Σ
//!   wᵢ·pᵢ`, clamped to the control's range by
//!   [`ToneAdjustments::uniform`], then the tone controls' own formulas;
//! - **Texture and Clarity** (step 4): `p = p_global + Σ wᵢ·pᵢ`, clamped
//!   to ±100, act in the spatial stage where their bands are computed, not
//!   in the final pass ([`crate::LocalDetail`]). [`LocalMasks::fields`]
//!   resolves only the masks with a final-pass edit,
//!   [`LocalMasks::detail_fields`] only those with Texture or Clarity.
//!
//! A mask may also combine further components (step 6): shapes, brushes
//! or ranges ([`crate::range`]), each added, subtracted or intersected
//! ([`MaskMode`]) in order; a mask of one component evaluates exactly as
//! before.
//!
//! A pixel every mask leaves at weight 0 renders exactly as without masks.
//! `mask.wgsl`'s `local_mask` and `tiled.wgsl`'s final pass evaluate the
//! same [`MaskFields::uniform`] values in the same order.

use crate::brush::{BRUSH_LAYER_FLOAT, BrushField, BrushStrokes, RasterKey};
use crate::mask::{LinearShape, LocalExposure, MIN_MASK_WIDTH, Mask, MaskShape, RadialShape};
use crate::range::{ColourRange, LuminanceRange, RangeField};
use crate::spatial::PresenceControls;
use crate::tone_adjustments::ToneAdjustments;
use crate::vignette::LensVignettingField;

/// The most masks one photo carries (#198); 1.5 KiB of GPU uniform.
pub const MAX_MASKS: usize = 16;

/// The local Exposure control's range in stops, and the clamp on the sum.
pub const LOCAL_EXPOSURE_MAX: f32 = 4.0;

/// Floats in [`MaskFields::uniform`]: a count, the global tone controls'
/// units, six vec4s per mask and [`MAX_PARTS`] further components per
/// mask (step 6).
pub const MASK_UNIFORM_LEN: usize = MASK_PARTS_AT + PART_FLOATS * MAX_PARTS * MAX_MASKS;

/// Floats per mask in [`MaskFields::uniform`].
pub const MASK_FLOATS: usize = 24;

/// The local Temp and Tint controls' range, and the clamp on their sums.
pub const LOCAL_COLOUR_MAX: f32 = 100.0;

/// Linear sRGB (D65) to Bradford cone responses: the Bradford matrix times
/// IEC 61966-2-1's RGB to XYZ. `tiled.wgsl` holds the same values.
pub const RGB_TO_LMS: [[f32; 3]; 3] = [
    [0.4227253, 0.49134532, 0.027357945],
    [0.055699777, 0.961534, 0.02318381],
    [0.021382643, 0.087641865, 0.98050815],
];

/// The inverse of [`RGB_TO_LMS`].
pub const LMS_TO_RGB: [[f32; 3]; 3] = [
    [2.5380445, -1.293277, -0.040236883],
    [-0.14600405, 1.1166483, -0.022329027],
    [-0.04229851, -0.07160722, 1.0227526],
];

/// Each cone's share of white's luminance (RGB 1, 1, 1): the luminance of
/// white under cone gains `g` is `Σ WHITE_LUMINANCE·g`, 1 at no gain.
pub const WHITE_LUMINANCE: [f32; 3] = [0.40698448, 0.5393111, 0.053704396];

/// The cone log2 gains at Temp +100: D65's neutral (6504 K on the
/// Planckian locus) moved 40 mired warmer, half the difference between
/// +40 and -40 mired (Krystek's locus), so ±100 is symmetric.
pub const TEMPERATURE_LOG2: [f32; 3] = [0.0672071, -0.018061714, -0.3258789];

/// The cone log2 gains at Tint +100: 0.01 Duv below the locus (towards
/// magenta), likewise half the difference between -0.01 and +0.01.
pub const TINT_LOG2: [f32; 3] = [0.052401762, -0.0552154, 0.1406831];

/// The margin in frame pixels a bounded mask's box keeps past its outer
/// edge, so a box test never cuts a weight that rounding left above 0.
const BOUNDS_MARGIN: f64 = 1.0;

/// A global tone control's value as the masks add to it: clamped into
/// range, non-finite values 0 (neutral, as [`ToneAdjustments::uniform`]
/// treats them).
fn control(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(ToneAdjustments::MIN, ToneAdjustments::MAX)
    } else {
        0.0
    }
}

/// One mask's edits at full weight, already scaled by its Amount: Exposure
/// in stops, the others in their controls' units (`-100..=100`). Also the
/// summed edits at a pixel ([`MaskFields::at`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LocalEdits {
    pub exposure: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub saturation: f32,
    pub temperature: f32,
    pub tint: f32,
    /// Texture and Clarity (step 4) act in the spatial stage, not the
    /// final pass ([`crate::LocalDetail`]).
    pub texture: f32,
    pub clarity: f32,
}

impl LocalEdits {
    pub const NONE: Self = Self {
        exposure: 0.0,
        contrast: 0.0,
        highlights: 0.0,
        shadows: 0.0,
        saturation: 0.0,
        temperature: 0.0,
        tint: 0.0,
        texture: 0.0,
        clarity: 0.0,
    };

    /// Whether every edit is exactly 0: such a mask changes nothing.
    pub fn is_none(&self) -> bool {
        !self.changes_final() && !self.changes_detail()
    }

    /// Whether an edit the final pass applies is not 0: Exposure, a tone
    /// or colour edit, Temp or Tint.
    pub fn changes_final(&self) -> bool {
        self.exposure != 0.0 || self.changes_tone() || self.changes_white()
    }

    /// Whether Texture or Clarity is not 0: an edit of the spatial stage.
    pub fn changes_detail(&self) -> bool {
        self.texture != 0.0 || self.clarity != 0.0
    }

    /// Whether Temp or Tint is not 0.
    pub fn changes_white(&self) -> bool {
        self.temperature != 0.0 || self.tint != 0.0
    }

    /// Whether a tone or colour edit is not 0.
    pub fn changes_tone(&self) -> bool {
        self.contrast != 0.0
            || self.highlights != 0.0
            || self.shadows != 0.0
            || self.saturation != 0.0
    }

    /// Each edit clamped into its range, non-finite values 0.
    pub fn sanitized(self) -> Self {
        let clamp = |value: f32, max: f32| {
            if value.is_finite() {
                value.clamp(-max, max)
            } else {
                0.0
            }
        };
        Self {
            exposure: clamp(self.exposure, LOCAL_EXPOSURE_MAX),
            contrast: clamp(self.contrast, ToneAdjustments::MAX),
            highlights: clamp(self.highlights, ToneAdjustments::MAX),
            shadows: clamp(self.shadows, ToneAdjustments::MAX),
            saturation: clamp(self.saturation, ToneAdjustments::MAX),
            temperature: clamp(self.temperature, LOCAL_COLOUR_MAX),
            tint: clamp(self.tint, LOCAL_COLOUR_MAX),
            texture: clamp(self.texture, PresenceControls::MAX),
            clarity: clamp(self.clarity, PresenceControls::MAX),
        }
    }

    /// Every edit times `factor` (a mask's Amount, or its weight).
    pub fn scaled(self, factor: f32) -> Self {
        Self {
            exposure: self.exposure * factor,
            contrast: self.contrast * factor,
            highlights: self.highlights * factor,
            shadows: self.shadows * factor,
            saturation: self.saturation * factor,
            temperature: self.temperature * factor,
            tint: self.tint * factor,
            texture: self.texture * factor,
            clarity: self.clarity * factor,
        }
    }

    fn add(&mut self, other: Self) {
        self.exposure += other.exposure;
        self.contrast += other.contrast;
        self.highlights += other.highlights;
        self.shadows += other.shadows;
        self.saturation += other.saturation;
        self.temperature += other.temperature;
        self.tint += other.tint;
        self.texture += other.texture;
        self.clarity += other.clarity;
    }

    /// The summed local Temp and Tint on exposed scene-linear RGB: a von
    /// Kries adaptation in Bradford cone space, `LMS_TO_RGB · diag(g) ·
    /// RGB_TO_LMS`, with `g = 2^(t·TEMPERATURE_LOG2 + n·TINT_LOG2)` (`t`
    /// and `n` the sums over 100, clamped to ±1) divided by white's
    /// luminance under it, so a neutral keeps its luminance and only its
    /// colour moves. Exactly `exposed` while both are 0.
    pub fn adapt(&self, exposed: [f32; 3]) -> [f32; 3] {
        if !self.changes_white() {
            return exposed;
        }
        let t = self.temperature.clamp(-LOCAL_COLOUR_MAX, LOCAL_COLOUR_MAX) / LOCAL_COLOUR_MAX;
        let n = self.tint.clamp(-LOCAL_COLOUR_MAX, LOCAL_COLOUR_MAX) / LOCAL_COLOUR_MAX;
        let mut gain = [0.0_f32; 3];
        for (cone, gain) in gain.iter_mut().enumerate() {
            *gain = (t * TEMPERATURE_LOG2[cone] + n * TINT_LOG2[cone]).exp2();
        }
        let white = WHITE_LUMINANCE[0] * gain[0]
            + WHITE_LUMINANCE[1] * gain[1]
            + WHITE_LUMINANCE[2] * gain[2];
        let dot = |row: [f32; 3], value: [f32; 3]| {
            row[0] * value[0] + row[1] * value[1] + row[2] * value[2]
        };
        let cones = RGB_TO_LMS.map(|row| dot(row, exposed));
        let adapted = [0, 1, 2].map(|cone| cones[cone] * (gain[cone] / white));
        LMS_TO_RGB.map(|row| dot(row, adapted))
    }

    /// The summed local Exposure on exposed scene-linear RGB: one gain
    /// that keeps hue, [`LocalExposure`] at `e` with Highlights 0, so
    /// brightening rolls off below white. Exactly `exposed` at `e = 0`.
    pub fn expose(&self, exposed: [f32; 3]) -> [f32; 3] {
        if self.exposure == 0.0 {
            return exposed;
        }
        let stops = self.exposure.clamp(-LOCAL_EXPOSURE_MAX, LOCAL_EXPOSURE_MAX);
        let gain = LocalExposure::new(stops, 0.0).gain(exposed, 1.0);
        exposed.map(|channel| channel * gain)
    }

    /// The tone controls at this pixel: `global` with the summed tone edits
    /// added (each control's value sanitised as the uniform does). Exactly
    /// `global` while every tone edit is 0.
    pub fn tone(&self, global: &ToneAdjustments) -> ToneAdjustments {
        if !self.changes_tone() {
            return *global;
        }
        ToneAdjustments {
            contrast: control(global.contrast) + self.contrast,
            highlights: control(global.highlights) + self.highlights,
            shadows: control(global.shadows) + self.shadows,
            saturation: control(global.saturation) + self.saturation,
            ..*global
        }
    }
}

/// Where a mask is, in the as-shot frame: points are fractions of its width
/// and height, radii fractions of its long side. The ranges (step 6) are
/// not positions but select by the pixel's own value ([`crate::range`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LocalShape {
    /// The full effect at `start` and beyond, none at `end` and beyond.
    Linear { start: (f32, f32), end: (f32, f32) },
    /// An ellipse turned `angle` degrees clockwise. `feather` (`0..=1`) is
    /// the share of the radius over which the weight falls to 0 at the
    /// outline; `roundness` (`0..=1`) is 1 for the ellipse and squares it
    /// towards a rounded rectangle below.
    Radial {
        centre: (f32, f32),
        radius: (f32, f32),
        angle: f32,
        feather: f32,
        roundness: f32,
    },
    /// Painted strokes (step 5), sampled from their raster
    /// ([`crate::brush`]).
    Brush(BrushStrokes),
    /// A luminance range (step 6): L* `low..=high` (`0..=100`), its edges
    /// softened by `feather` (`0..=1`), [`LuminanceRange`].
    Luminance { low: f32, high: f32, feather: f32 },
    /// A colour range (step 6) about `hue` (degrees) and `saturation`,
    /// `range` wide, softened by `feather` (each `0..=1`),
    /// [`ColourRange`].
    Colour {
        hue: f32,
        saturation: f32,
        range: f32,
        feather: f32,
    },
}

impl LocalShape {
    /// Whether the shape is a range, which reads the pixel's value.
    pub const fn is_range(&self) -> bool {
        matches!(self, Self::Luminance { .. } | Self::Colour { .. })
    }
}

/// How a mask's further component (step 6) combines with its weight so
/// far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MaskMode {
    /// The union: `max(w, c)`.
    #[default]
    Add,
    /// `w·(1 − c)`, as a brush's erase.
    Subtract,
    /// `w·c`: the weight only where the component is too.
    Intersect,
}

impl MaskMode {
    pub fn combine(self, weight: f32, component: f32) -> f32 {
        match self {
            Self::Add => weight.max(component),
            Self::Subtract => weight * (1.0 - component),
            Self::Intersect => weight * component,
        }
    }

    /// Whether it can only lower the weight, so a weight of 0 skips it.
    pub const fn narrows(self) -> bool {
        !matches!(self, Self::Add)
    }

    /// The shaders' code: 0 add, 1 subtract, 2 intersect.
    pub const fn code(self) -> f32 {
        match self {
            Self::Add => 0.0,
            Self::Subtract => 1.0,
            Self::Intersect => 2.0,
        }
    }
}

/// The most further components one mask carries (step 6), beside its
/// first.
pub const MAX_PARTS: usize = 4;

/// Floats per further component in the uniforms: [`ShapeField::uniform`]
/// and `[mode, 0, 0, 0]`.
pub const PART_FLOATS: usize = 20;

/// A mask's further components in order, each with its mode: at most
/// [`MAX_PARTS`], so a [`LocalMask`] stays `Copy`.
#[derive(Clone, Copy, Debug)]
pub struct LocalParts {
    len: u8,
    items: [(MaskMode, LocalShape); MAX_PARTS],
}

/// Equal when the components in use are.
impl PartialEq for LocalParts {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Default for LocalParts {
    fn default() -> Self {
        Self::NONE
    }
}

impl LocalParts {
    pub const NONE: Self = Self {
        len: 0,
        items: [(MaskMode::Add, LocalMask::NONE.shape); MAX_PARTS],
    };

    /// The first [`MAX_PARTS`] components.
    pub fn new(parts: impl IntoIterator<Item = (MaskMode, LocalShape)>) -> Self {
        let mut list = Self::NONE;
        for part in parts.into_iter().take(MAX_PARTS) {
            list.items[usize::from(list.len)] = part;
            list.len += 1;
        }
        list
    }

    pub fn as_slice(&self) -> &[(MaskMode, LocalShape)] {
        &self.items[..usize::from(self.len)]
    }

    pub const fn len(&self) -> usize {
        self.len as usize
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn iter(&self) -> std::slice::Iter<'_, (MaskMode, LocalShape)> {
        self.as_slice().iter()
    }
}

/// One local adjustment: a shape, its further components (step 6),
/// whether it is inverted, and its edits (already scaled by Amount).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocalMask {
    pub shape: LocalShape,
    pub invert: bool,
    pub edits: LocalEdits,
    pub parts: LocalParts,
}

impl LocalMask {
    const NONE: Self = Self {
        shape: LocalShape::Linear {
            start: (0.0, 0.0),
            end: (0.0, 1.0),
        },
        invert: false,
        edits: LocalEdits::NONE,
        parts: LocalParts {
            len: 0,
            items: [(
                MaskMode::Add,
                LocalShape::Linear {
                    start: (0.0, 0.0),
                    end: (0.0, 1.0),
                },
            ); MAX_PARTS],
        },
    };

    /// The mask over an as-shot frame of `as_shot` pixels, mapped into the
    /// frame the final pass evaluates by `affine` (`[a, b, c, d, e, f]`:
    /// `x' = a·x + b·y + e`, `y' = c·x + d·y + f`, an EXIF orientation).
    /// `None` for a single degenerate shape (a linear gradient whose ends
    /// meet, a brush that paints nothing).
    pub fn field(&self, as_shot: (f64, f64), affine: [f64; 6]) -> Option<MaskField> {
        let edits = self.edits.sanitized();
        if self.parts.is_empty() {
            return Some(MaskField {
                shape: ShapeField::new(self.shape, self.invert, as_shot, affine)?,
                parts: PartFields::NONE,
                invert: self.invert,
                edits,
            });
        }
        // Combined: every component uninverted, the invert applied to
        // the result. A degenerate component weighs 0 everywhere, as does
        // a second brush (one raster per mask).
        let mut brushes = 0;
        let mut resolve = |shape: LocalShape| {
            if matches!(shape, LocalShape::Brush(_)) {
                brushes += 1;
                if brushes > 1 {
                    return ShapeField::ZERO;
                }
            }
            ShapeField::new(shape, false, as_shot, affine).unwrap_or(ShapeField::ZERO)
        };
        let shape = resolve(self.shape);
        let mut parts = PartFields::NONE;
        for &(mode, part) in self.parts.iter() {
            parts.items[usize::from(parts.len)] = (mode, resolve(part));
            parts.len += 1;
        }
        Some(MaskField {
            shape,
            parts,
            invert: self.invert,
            edits,
        })
    }

    /// Whether some component is a range (step 6).
    pub fn has_range(&self) -> bool {
        self.shape.is_range() || self.parts.iter().any(|(_, shape)| shape.is_range())
    }
}

/// The box of a brush mask that paints nothing: no point is inside.
const EMPTY_BOUNDS: [f64; 4] = [1e30, 1e30, -1e30, -1e30];

/// The masks of one edit state as placed (#198), in application order:
/// at most [`MAX_MASKS`], each with at least one edit, so an edit state's
/// `EditParameters` stays `Copy` and no masks is [`Self::NONE`].
#[derive(Clone, Copy, Debug)]
pub struct LocalMasks {
    len: u8,
    items: [LocalMask; MAX_MASKS],
}

/// Equal when the masks in use are: the unused slots are never compared.
impl PartialEq for LocalMasks {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Default for LocalMasks {
    fn default() -> Self {
        Self::NONE
    }
}

impl LocalMasks {
    pub const NONE: Self = Self {
        len: 0,
        items: [LocalMask::NONE; MAX_MASKS],
    };

    /// The masks that change something, the first [`MAX_MASKS`] of them:
    /// a mask whose edits are all 0 is left out.
    pub fn new(masks: impl IntoIterator<Item = LocalMask>) -> Self {
        let mut list = Self::NONE;
        for mask in masks {
            if usize::from(list.len) == MAX_MASKS {
                break;
            }
            if mask.edits.sanitized().is_none() {
                continue;
            }
            list.items[usize::from(list.len)] = mask;
            list.len += 1;
        }
        list
    }

    pub fn as_slice(&self) -> &[LocalMask] {
        &self.items[..usize::from(self.len)]
    }

    pub const fn len(&self) -> usize {
        self.len as usize
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn iter(&self) -> std::slice::Iter<'_, LocalMask> {
        self.as_slice().iter()
    }

    /// The masks with a final-pass edit over an as-shot frame of
    /// `as_shot` pixels, mapped into the frame the final pass evaluates by
    /// `affine` ([`LocalMask::field`]). A mask with only Texture or Clarity
    /// is left out, so the final pass renders as without it.
    pub fn fields(&self, as_shot: (f64, f64), affine: [f64; 6]) -> MaskFields {
        self.fields_where(as_shot, affine, LocalEdits::changes_final)
    }

    /// The masks with Texture or Clarity (step 4), resolved like
    /// [`Self::fields`], for the spatial stage ([`crate::LocalDetail`]),
    /// whose ranges read the plane under a [`RangeScene`].
    pub fn detail_fields(&self, as_shot: (f64, f64), affine: [f64; 6]) -> MaskFields {
        self.fields_where(as_shot, affine, LocalEdits::changes_detail)
    }

    /// Whether some mask has Texture, and whether some has Clarity.
    pub fn detail_terms(&self) -> (bool, bool) {
        self.iter()
            .fold((false, false), |(texture, clarity), mask| {
                let edits = mask.edits.sanitized();
                (
                    texture || edits.texture != 0.0,
                    clarity || edits.clarity != 0.0,
                )
            })
    }

    /// Whether some mask has a range (step 6).
    pub fn has_range(&self) -> bool {
        self.iter().any(LocalMask::has_range)
    }

    /// The masks `keep` keeps (on their sanitised edits), in order.
    pub fn filtered(&self, keep: fn(&LocalEdits) -> bool) -> Self {
        Self::new(
            self.iter()
                .filter(|mask| keep(&mask.edits.sanitized()))
                .copied(),
        )
    }

    fn fields_where(
        &self,
        as_shot: (f64, f64),
        affine: [f64; 6],
        keep: fn(&LocalEdits) -> bool,
    ) -> MaskFields {
        let mut fields = MaskFields::NONE;
        for mask in self.iter() {
            if !keep(&mask.edits.sanitized()) {
                continue;
            }
            if let Some(field) = mask.field(as_shot, affine) {
                fields.push(field);
            }
        }
        fields
    }
}

/// One component resolved into the frame the final pass evaluates: a
/// position mask with the box outside which its weight is constant (a
/// non-inverted radial's 0, an inverted one's 1), a brush's raster, or a
/// range (step 6).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapeField {
    /// The position mask; for a brush or a range only whether it is
    /// inverted.
    pub mask: Mask,
    pub bounds: Option<[f64; 4]>,
    /// A brush mask's raster (step 5), which then gives the weight.
    pub brush: Option<BrushField>,
    /// A range (step 6), which then gives the weight.
    pub range: Option<RangeField>,
}

impl ShapeField {
    const NONE: Self = Self {
        mask: Mask {
            shape: MaskShape::Linear(LinearShape {
                origin: (0.0, 0.0),
                normal: (0.0, 1.0),
            }),
            centre: 0.5,
            width: 1.0,
            invert: false,
        },
        bounds: None,
        brush: None,
        range: None,
    };

    /// A component that weighs 0 everywhere: a box no point is inside.
    pub const ZERO: Self = Self {
        bounds: Some(EMPTY_BOUNDS),
        ..Self::NONE
    };

    /// `shape` resolved like [`LocalMask::field`], inverted as asked;
    /// `None` for a degenerate one.
    fn new(shape: LocalShape, invert: bool, as_shot: (f64, f64), affine: [f64; 6]) -> Option<Self> {
        let inverted = Mask {
            invert,
            ..Self::NONE.mask
        };
        let (width, height) = as_shot;
        let at = |point: (f32, f32)| (f64::from(point.0) * width, f64::from(point.1) * height);
        let (shape, centre, transition) = match shape {
            LocalShape::Brush(strokes) => {
                return Self::brush(strokes, invert, as_shot, affine);
            }
            LocalShape::Luminance { low, high, feather } => {
                return Some(Self {
                    mask: inverted,
                    range: Some(RangeField::Luminance(LuminanceRange::new(
                        low, high, feather,
                    ))),
                    ..Self::NONE
                });
            }
            LocalShape::Colour {
                hue,
                saturation,
                range,
                feather,
            } => {
                return Some(Self {
                    mask: inverted,
                    range: Some(RangeField::Colour(ColourRange::new(
                        hue, saturation, range, feather,
                    ))),
                    ..Self::NONE
                });
            }
            LocalShape::Linear { start, end } => (
                MaskShape::Linear(LinearShape::new(at(start), at(end))?),
                0.5,
                1.0,
            ),
            LocalShape::Radial {
                centre,
                radius,
                angle,
                feather,
                roundness,
            } => {
                let long = width.max(height);
                let finite = |value: f32, fallback: f32| {
                    if value.is_finite() { value } else { fallback }
                };
                let rx = f64::from(finite(radius.0, 0.0)).max(1e-6) * long;
                let ry = f64::from(finite(radius.1, 0.0)).max(1e-6) * long;
                let (sin, cos) = f64::from(finite(angle, 0.0)).to_radians().sin_cos();
                let roundness = finite(roundness, 1.0).clamp(0.0, 1.0);
                let feather = finite(feather, 0.5).clamp(0.0, 1.0);
                (
                    MaskShape::Radial(RadialShape {
                        centre: at(centre),
                        matrix: [cos / rx, sin / rx, -sin / ry, cos / ry],
                        exponent: 2.0 * 4.0_f32.powf(1.0 - roundness),
                    }),
                    1.0 - feather * 0.5,
                    feather,
                )
            }
        };
        let mask = Mask {
            shape: shape.mapped(affine),
            centre,
            width: transition.max(MIN_MASK_WIDTH),
            invert,
        };
        let bounds = match mask.shape {
            MaskShape::Radial(radial) => radial
                .bounds(f64::from(mask.centre + mask.width * 0.5))
                .map(|[x0, y0, x1, y1]| {
                    [
                        x0 - BOUNDS_MARGIN,
                        y0 - BOUNDS_MARGIN,
                        x1 + BOUNDS_MARGIN,
                        y1 + BOUNDS_MARGIN,
                    ]
                }),
            MaskShape::Linear(_) => None,
        };
        Some(Self {
            mask,
            bounds,
            brush: None,
            range: None,
        })
    }

    /// A brush's field: its raster, and the box of its painting strokes
    /// mapped into the frame. A brush that paints nothing is no mask at
    /// all, or, inverted, a field with an empty box, 1 everywhere.
    fn brush(
        strokes: BrushStrokes,
        invert: bool,
        as_shot: (f64, f64),
        affine: [f64; 6],
    ) -> Option<Self> {
        let painted = strokes.bounds(as_shot);
        if painted.is_none() && !invert {
            return None;
        }
        let brush = BrushField::new(strokes, as_shot, affine)?;
        let bounds = painted.map_or(EMPTY_BOUNDS, |[x0, y0, x1, y1]| {
            let [a, b, c, d, e, f] = affine;
            let corners = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)]
                .map(|(x, y)| (a * x + b * y + e, c * x + d * y + f));
            let mut bounds = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
            for (x, y) in corners {
                bounds = [
                    bounds[0].min(x),
                    bounds[1].min(y),
                    bounds[2].max(x),
                    bounds[3].max(y),
                ];
            }
            [
                bounds[0] - BOUNDS_MARGIN,
                bounds[1] - BOUNDS_MARGIN,
                bounds[2] + BOUNDS_MARGIN,
                bounds[3] + BOUNDS_MARGIN,
            ]
        });
        Some(Self {
            mask: Mask {
                invert,
                ..Self::NONE.mask
            },
            bounds: Some(bounds),
            brush: Some(brush),
            range: None,
        })
    }

    /// The weight at a frame point whose exposed scene-linear pixel is
    /// `rgb`; outside the box it is the constant the shape takes there,
    /// without evaluating it (support culling).
    #[inline]
    pub fn weight(&self, point: (f64, f64), rgb: [f32; 3]) -> f32 {
        if let Some([x0, y0, x1, y1]) = self.bounds {
            // NaN is outside too, as on the GPU.
            if !(point.0 >= x0 && point.1 >= y0 && point.0 <= x1 && point.1 <= y1) {
                return if self.mask.invert { 1.0 } else { 0.0 };
            }
        }
        let sampled = match (&self.range, &self.brush) {
            (Some(range), _) => range.weight(rgb),
            (None, Some(brush)) => brush.sample(point),
            (None, None) => return self.mask.at(point),
        };
        if self.mask.invert {
            1.0 - sampled
        } else {
            sampled
        }
    }

    /// Whether the weight is 0 at every point of `rect` (`[x0, y0, x1,
    /// y1]`) and a pixel beyond it: a radial outside its box, a linear
    /// gradient past its far line. Inverted radials and ranges are never
    /// culled.
    pub fn is_zero_over(&self, rect: [f64; 4]) -> bool {
        let [x0, y0, x1, y1] = [
            rect[0] - BOUNDS_MARGIN,
            rect[1] - BOUNDS_MARGIN,
            rect[2] + BOUNDS_MARGIN,
            rect[3] + BOUNDS_MARGIN,
        ];
        if self.range.is_some() {
            return false;
        }
        let outside_box = || {
            self.bounds
                .is_some_and(|[bx0, by0, bx1, by1]| x1 < bx0 || y1 < by0 || x0 > bx1 || y0 > by1)
        };
        if self.brush.is_some() {
            return !self.mask.invert && outside_box();
        }
        match self.mask.shape {
            MaskShape::Radial(_) => !self.mask.invert && outside_box(),
            MaskShape::Linear(shape) => {
                // A zero component's empty box is outside every rect.
                if !self.mask.invert && outside_box() {
                    return true;
                }
                let corners = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].map(|p| shape.distance(p));
                let half = self.mask.width.max(MIN_MASK_WIDTH) * 0.5;
                if self.mask.invert {
                    corners.iter().all(|&d| d <= self.mask.centre - half)
                } else {
                    corners.iter().all(|&d| d >= self.mask.centre + half)
                }
            }
        }
    }

    /// `local_mask`'s four vec4s: [`Mask::uniform`] (with `[11]` 1 when
    /// bounded) or a brush's [`BrushField::uniform`] (its layer,
    /// [`MaskField::BRUSH_LAYER`], 0 until the renderer sets it) or a
    /// range's [`RangeField::uniform`], then the box.
    pub fn uniform(&self) -> [f32; 16] {
        let mut values = [0.0_f32; 16];
        match (&self.range, &self.brush) {
            (Some(range), _) => values[..12].copy_from_slice(&range.uniform(self.mask.invert)),
            (None, Some(brush)) => {
                values[..12].copy_from_slice(&brush.uniform(self.mask.invert));
            }
            (None, None) => values[..12].copy_from_slice(&self.mask.uniform()),
        }
        if let Some(bounds) = self.bounds {
            values[11] = 1.0;
            for (value, bound) in values[12..16].iter_mut().zip(bounds) {
                *value = bound as f32;
            }
        }
        values
    }
}

/// A mask's further components resolved, each with its mode.
#[derive(Clone, Copy, Debug)]
pub struct PartFields {
    len: u8,
    items: [(MaskMode, ShapeField); MAX_PARTS],
}

impl PartialEq for PartFields {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl PartFields {
    pub const NONE: Self = Self {
        len: 0,
        items: [(MaskMode::Add, ShapeField::NONE); MAX_PARTS],
    };

    pub fn as_slice(&self) -> &[(MaskMode, ShapeField)] {
        &self.items[..usize::from(self.len)]
    }

    pub const fn len(&self) -> usize {
        self.len as usize
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// [`PART_FLOATS`] per component: [`ShapeField::uniform`] and `[mode,
    /// 0, 0, 0]`, [`MAX_PARTS`] slots.
    pub fn uniform(&self) -> [f32; PART_FLOATS * MAX_PARTS] {
        let mut values = [0.0_f32; PART_FLOATS * MAX_PARTS];
        for (index, (mode, shape)) in self.as_slice().iter().enumerate() {
            let start = index * PART_FLOATS;
            values[start..start + 16].copy_from_slice(&shape.uniform());
            values[start + 16] = mode.code();
        }
        values
    }
}

/// Where a mask's brush sits: in its first component or a further one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrushSlot {
    First,
    Part(usize),
}

/// One mask resolved into the frame the final pass evaluates: its
/// components, whether it is inverted, and its edits.
///
/// A single component carries the invert itself (the path of steps 1 to
/// 5, unchanged). With further components (step 6) every component is
/// uninverted, the weight is the first's combined with each in turn by
/// its [`MaskMode`] (a narrowing one skipped where the weight is already
/// 0), and the invert applies to the result.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaskField {
    pub shape: ShapeField,
    pub parts: PartFields,
    pub invert: bool,
    pub edits: LocalEdits,
}

impl MaskField {
    /// Where a brush mask's raster layer sits in [`Self::uniform`] and
    /// in a part's [`PART_FLOATS`].
    pub const BRUSH_LAYER: usize = BRUSH_LAYER_FLOAT;

    /// Where the count of further components sits in [`Self::uniform`].
    pub const PARTS_AT: usize = 23;

    const NONE: Self = Self {
        shape: ShapeField::NONE,
        parts: PartFields::NONE,
        invert: false,
        edits: LocalEdits::NONE,
    };

    /// The weight at a frame point whose exposed scene-linear pixel is
    /// `rgb` (read by ranges only).
    #[inline]
    pub fn weight(&self, point: (f64, f64), rgb: [f32; 3]) -> f32 {
        let weight = self.shape.weight(point, rgb);
        if self.parts.is_empty() {
            return weight;
        }
        self.combined(weight, point, rgb)
    }

    /// [`Self::weight`] with further components, out of line so the
    /// single-component path stays as small as steps 1 to 5 left it.
    #[inline(never)]
    fn combined(&self, first: f32, point: (f64, f64), rgb: [f32; 3]) -> f32 {
        let mut weight = first;
        for (mode, part) in self.parts.as_slice() {
            if mode.narrows() && weight <= 0.0 {
                continue;
            }
            weight = mode.combine(weight, part.weight(point, rgb));
        }
        if self.invert { 1.0 - weight } else { weight }
    }

    /// The raster a brush mask samples, and which component holds it.
    pub fn brush(&self) -> Option<(BrushSlot, RasterKey)> {
        if let Some(brush) = self.shape.brush {
            return Some((BrushSlot::First, brush.key));
        }
        self.parts
            .as_slice()
            .iter()
            .enumerate()
            .find_map(|(index, (_, part))| {
                part.brush.map(|brush| (BrushSlot::Part(index), brush.key))
            })
    }

    /// The raster a brush mask samples.
    pub fn raster_key(&self) -> Option<RasterKey> {
        self.brush().map(|(_, key)| key)
    }

    /// Whether some component is a range, read per pixel.
    pub fn has_range(&self) -> bool {
        self.shape.range.is_some()
            || self
                .parts
                .as_slice()
                .iter()
                .any(|(_, part)| part.range.is_some())
    }

    /// Whether the weight is 0 at every point of `rect` (`[x0, y0, x1,
    /// y1]`) and a pixel beyond it ([`ShapeField::is_zero_over`]); with
    /// further components, whether it stays 0 through them: an added one
    /// must be 0 there too, an intersected one 0 there makes it 0. An
    /// inverted combination is never culled.
    pub fn is_zero_over(&self, rect: [f64; 4]) -> bool {
        let mut zero = self.shape.is_zero_over(rect);
        if self.parts.is_empty() {
            return zero;
        }
        if self.invert {
            return false;
        }
        for (mode, part) in self.parts.as_slice() {
            match mode {
                MaskMode::Add => zero = zero && part.is_zero_over(rect),
                MaskMode::Subtract => {}
                MaskMode::Intersect => zero = zero || part.is_zero_over(rect),
            }
        }
        zero
    }

    /// Six vec4s: [`ShapeField::uniform`] (with `[10]` the mask's invert),
    /// `[exposure, contrast, highlights, shadows]` and `[saturation,
    /// temperature, tint, parts]`, `parts` the count of further
    /// components ([`PartFields::uniform`] holds them). With further
    /// components the shader evaluates the first uninverted and inverts
    /// the result.
    pub fn uniform(&self) -> [f32; MASK_FLOATS] {
        let mut values = [0.0_f32; MASK_FLOATS];
        values[..16].copy_from_slice(&self.shape.uniform());
        if !self.parts.is_empty() {
            values[10] = if self.invert { 1.0 } else { 0.0 };
        }
        let edits = self.edits;
        values[16..23].copy_from_slice(&[
            edits.exposure,
            edits.contrast,
            edits.highlights,
            edits.shadows,
            edits.saturation,
            edits.temperature,
            edits.tint,
        ]);
        values[Self::PARTS_AT] = self.parts.len() as f32;
        values
    }
}

/// What a range mask reads in the spatial stage (#198, step 6): the plane's
/// pixel under the lens vignetting correction and the photo's exposure,
/// the steps the final pass takes on the same pixel before its ranges read
/// it, so both select the same pixels. Identity unless a mask the stage
/// runs has a range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RangeScene {
    /// Lens ▸ Vignetting (process 10+) in the developed frame.
    pub lens: Option<LensVignettingField>,
    /// The photo's exposure scale (`2^EV`).
    pub exposure: f32,
}

impl Default for RangeScene {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl RangeScene {
    pub const IDENTITY: Self = Self {
        lens: None,
        exposure: 1.0,
    };

    /// Floats in [`Self::uniform`].
    pub const UNIFORM_LEN: usize = 16;

    /// The pixel a range reads for the plane's `rgb` at developed-frame
    /// `point`: the final pass's steps, operation for operation (the lens
    /// gain, then the exposure scale).
    pub fn pixel(&self, rgb: [f32; 3], point: (f64, f64)) -> [f32; 3] {
        let linear = match self.lens {
            Some(lens) => lens.apply(rgb, point),
            None => rgb,
        };
        linear.map(|channel| channel * self.exposure)
    }

    /// The bits that key a spatial stage whose ranges read under it.
    pub fn key_bits(&self) -> [u32; Self::UNIFORM_LEN] {
        self.uniform().map(f32::to_bits)
    }

    /// The GPU's four vec4s (`spatial_local.wgsl`'s `scene`): the lens
    /// field as the final pass's (`[11]` 1 when on), then `[exposure, 0,
    /// 0, 0]`.
    pub fn uniform(&self) -> [f32; Self::UNIFORM_LEN] {
        let mut values = [0.0_f32; Self::UNIFORM_LEN];
        if let Some(lens) = self.lens {
            values[..12].copy_from_slice(&lens.uniform());
            values[11] = 1.0;
        }
        values[12] = self.exposure;
        values
    }
}

/// Where the further components start in [`MaskFields::uniform`]: after
/// the count, the global units and every mask's six vec4s.
pub const MASK_PARTS_AT: usize = 8 + MASK_FLOATS * MAX_MASKS;

/// The masks of one frame resolved for the final pass (part of
/// [`crate::Vignettes`], which carries every position-dependent step).
#[derive(Clone, Copy, Debug)]
pub struct MaskFields {
    len: u8,
    /// Whether any mask has further components: without, every weight is
    /// its first component's alone, and [`Self::at`] keeps the loop of
    /// steps 1 to 5 (a branch per mask costs a 16-mask export ~10 %).
    combined: bool,
    items: [MaskField; MAX_MASKS],
}

/// Equal when the masks in use are: the unused slots are never compared.
impl PartialEq for MaskFields {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Default for MaskFields {
    fn default() -> Self {
        Self::NONE
    }
}

impl MaskFields {
    pub const NONE: Self = Self {
        len: 0,
        combined: false,
        items: [MaskField::NONE; MAX_MASKS],
    };

    fn push(&mut self, field: MaskField) {
        self.items[usize::from(self.len)] = field;
        self.len += 1;
        self.combined |= !field.parts.is_empty();
    }

    pub fn as_slice(&self) -> &[MaskField] {
        &self.items[..usize::from(self.len)]
    }

    pub const fn len(&self) -> usize {
        self.len as usize
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Whether some mask has a range (step 6), whose weight reads the
    /// pixel.
    pub fn has_range(&self) -> bool {
        self.as_slice().iter().any(MaskField::has_range)
    }

    /// The masks whose weight is not 0 everywhere over `rect` (`[x0, y0,
    /// x1, y1]` in the frame, [`MaskField::is_zero_over`]): what a plane
    /// covering it needs, in order.
    pub fn restricted(&self, rect: [f64; 4]) -> Self {
        let mut fields = Self::NONE;
        for field in self.as_slice() {
            if !field.is_zero_over(rect) {
                fields.push(*field);
            }
        }
        fields
    }

    /// Where each brush's raster layer sits in a uniform of these masks
    /// whose mask `i` starts at `mask_at(i)` and whose part `j` of mask
    /// `i` starts at `part_at(i, j)`.
    pub fn brush_floats(
        &self,
        mask_at: impl Fn(usize) -> usize,
        part_at: impl Fn(usize, usize) -> usize,
    ) -> Vec<(usize, RasterKey)> {
        self.as_slice()
            .iter()
            .enumerate()
            .filter_map(|(index, field)| {
                field.brush().map(|(slot, key)| {
                    let start = match slot {
                        BrushSlot::First => mask_at(index),
                        BrushSlot::Part(part) => part_at(index, part),
                    };
                    (start + MaskField::BRUSH_LAYER, key)
                })
            })
            .collect()
    }

    /// Where each brush's raster layer sits in [`Self::uniform`].
    pub fn brushes(&self) -> Vec<(usize, RasterKey)> {
        self.brush_floats(
            |index| 8 + index * MASK_FLOATS,
            |index, part| MASK_PARTS_AT + (index * MAX_PARTS + part) * PART_FLOATS,
        )
    }

    /// A key for the masks' shapes and their Texture and Clarity (FNV-1a
    /// over the bits): what the spatial stage reads, so a final-pass edit
    /// of the same mask leaves it alone. 0 without masks, never 0 with
    /// some.
    pub fn detail_key(&self) -> u64 {
        self.detail_key_with(&[])
    }

    /// [`Self::detail_key`] with `extra` bits after the masks' (the
    /// [`RangeScene`] their ranges read under).
    pub fn detail_key_with(&self, extra: &[u32]) -> u64 {
        if self.is_empty() {
            return 0;
        }
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        let mut eat = |bits: u32| {
            for byte in bits.to_le_bytes() {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        };
        for field in self.as_slice() {
            let uniform = field.uniform();
            for value in &uniform[..16] {
                eat(value.to_bits());
            }
            eat(field.edits.texture.to_bits());
            eat(field.edits.clarity.to_bits());
            if !field.parts.is_empty() {
                eat(uniform[MaskField::PARTS_AT].to_bits());
                for value in &field.parts.uniform()[..field.parts.len() * PART_FLOATS] {
                    eat(value.to_bits());
                }
            }
            if let Some(key) = field.raster_key() {
                let bits = key.hash();
                eat(bits as u32);
                eat((bits >> 32) as u32);
            }
        }
        for &bits in extra {
            eat(bits);
        }
        hash.max(1)
    }

    /// The summed edits at a frame point whose exposed scene-linear pixel
    /// is `rgb`: `Σ wᵢ·editsᵢ` over the masks in order, the masks at
    /// weight 0 skipped, so a point outside every mask sums to exactly
    /// [`LocalEdits::NONE`].
    pub fn at(&self, point: (f64, f64), rgb: [f32; 3]) -> LocalEdits {
        if self.combined {
            self.sum(|field| field.weight(point, rgb))
        } else {
            self.sum(|field| field.shape.weight(point, rgb))
        }
    }

    #[inline(always)]
    fn sum(&self, weight: impl Fn(&MaskField) -> f32) -> LocalEdits {
        let mut sum = LocalEdits::NONE;
        for field in self.as_slice() {
            let weight = weight(field);
            if weight > 0.0 {
                sum.add(field.edits.scaled(weight));
            }
        }
        sum
    }

    /// The summed Texture and Clarity at a frame point, as [`Self::at`]
    /// sums them.
    pub fn detail_at(&self, point: (f64, f64), rgb: [f32; 3]) -> (f32, f32) {
        if self.combined {
            self.detail_sum(|field| field.weight(point, rgb))
        } else {
            self.detail_sum(|field| field.shape.weight(point, rgb))
        }
    }

    #[inline(always)]
    fn detail_sum(&self, weight: impl Fn(&MaskField) -> f32) -> (f32, f32) {
        let (mut texture, mut clarity) = (0.0_f32, 0.0_f32);
        for field in self.as_slice() {
            let weight = weight(field);
            if weight > 0.0 {
                texture += field.edits.texture * weight;
                clarity += field.edits.clarity * weight;
            }
        }
        (texture, clarity)
    }

    /// The local steps on one exposed scene-linear pixel at a frame point:
    /// the exposed pixel after local Temp, Tint and Exposure, and the tone
    /// controls to apply to it. Ranges read `exposed`. Without masks, or
    /// outside them, exactly `exposed` and `tone`.
    pub fn apply(
        &self,
        exposed: [f32; 3],
        tone: &ToneAdjustments,
        point: (f64, f64),
    ) -> ([f32; 3], ToneAdjustments) {
        self.apply_reading(exposed, exposed, tone, point)
    }

    /// [`Self::apply`] with ranges reading `scene` instead of `exposed`:
    /// the final pass's exposed pixel before a camera profile (#254), the
    /// pixel the spatial stage's ranges read ([`RangeScene::pixel`]).
    pub fn apply_reading(
        &self,
        exposed: [f32; 3],
        scene: [f32; 3],
        tone: &ToneAdjustments,
        point: (f64, f64),
    ) -> ([f32; 3], ToneAdjustments) {
        if self.is_empty() {
            return (exposed, *tone);
        }
        let local = self.at(point, scene);
        (local.expose(local.adapt(exposed)), local.tone(tone))
    }

    /// The final pass's mask uniform (the end of `tiled.wgsl`'s `Frame`):
    /// `[count, 0, 0, 0]`, the global Contrast, Highlights, Shadows and
    /// Saturation in control units (clamped, non-finite 0, as
    /// [`LocalEdits::tone`] reads them), then [`MaskField::uniform`] per
    /// mask, then from [`MASK_PARTS_AT`] [`MAX_PARTS`] slots of
    /// [`PartFields::uniform`] per mask.
    pub fn uniform(&self, tone: &ToneAdjustments) -> [f32; MASK_UNIFORM_LEN] {
        let mut values = [0.0_f32; MASK_UNIFORM_LEN];
        if self.is_empty() {
            return values;
        }
        values[0] = self.len as f32;
        values[4..8].copy_from_slice(&[
            control(tone.contrast),
            control(tone.highlights),
            control(tone.shadows),
            control(tone.saturation),
        ]);
        for (index, field) in self.as_slice().iter().enumerate() {
            let start = 8 + index * MASK_FLOATS;
            values[start..start + MASK_FLOATS].copy_from_slice(&field.uniform());
            if !field.parts.is_empty() {
                let start = MASK_PARTS_AT + index * MAX_PARTS * PART_FLOATS;
                values[start..start + MAX_PARTS * PART_FLOATS]
                    .copy_from_slice(&field.parts.uniform());
            }
        }
        values
    }
}

/// Floats in [`OverlayField::uniform`]: the mask's four vec4s, the tint,
/// `[parts, 0, 0, 0]` and the further components.
pub const OVERLAY_FLOATS: usize = 24 + PART_FLOATS * MAX_PARTS;

/// The Masks tool's overlay (#198): one mask's weight tinted over the photo
/// on screen, in a straight-alpha display colour. Display only: it is never
/// exported, and a mask without edits shows too.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaskOverlay {
    pub shape: LocalShape,
    pub invert: bool,
    /// Display RGB and alpha, `0..=1`.
    pub colour: [f32; 4],
    /// The mask's further components (step 6).
    pub parts: LocalParts,
}

impl MaskOverlay {
    /// The overlay resolved like [`LocalMask::field`]; `None` for a
    /// degenerate shape or a transparent tint.
    pub fn field(&self, as_shot: (f64, f64), affine: [f64; 6]) -> Option<OverlayField> {
        let colour = self.colour.map(|value| {
            if value.is_finite() {
                value.clamp(0.0, 1.0)
            } else {
                0.0
            }
        });
        if colour[3] <= 0.0 {
            return None;
        }
        let mask = LocalMask {
            shape: self.shape,
            invert: self.invert,
            edits: LocalEdits::NONE,
            parts: self.parts,
        };
        Some(OverlayField {
            field: mask.field(as_shot, affine)?,
            colour,
        })
    }
}

/// [`MaskOverlay`] resolved into the frame the final pass evaluates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayField {
    pub field: MaskField,
    pub colour: [f32; 4],
}

impl OverlayField {
    /// `local_mask`'s four vec4s (with `[10]` the invert, as
    /// [`MaskField::uniform`]), the tint (alpha last; 0 is off), `[parts,
    /// 0, 0, 0]` and [`PartFields::uniform`].
    pub fn uniform(&self) -> [f32; OVERLAY_FLOATS] {
        let mut values = [0.0_f32; OVERLAY_FLOATS];
        values[..16].copy_from_slice(&self.field.uniform()[..16]);
        values[16..20].copy_from_slice(&self.colour);
        values[20] = self.field.parts.len() as f32;
        values[24..].copy_from_slice(&self.field.parts.uniform());
        values
    }

    /// Where its brush's raster layer sits in [`Self::uniform`].
    pub fn brush(&self) -> Option<(usize, RasterKey)> {
        self.field.brush().map(|(slot, key)| {
            let start = match slot {
                BrushSlot::First => 0,
                BrushSlot::Part(part) => 24 + part * PART_FLOATS,
            };
            (start + MaskField::BRUSH_LAYER, key)
        })
    }

    /// `shown` (display values) with the tint over it at the weight at
    /// the stored point `stored`, whose exposed scene-linear pixel before
    /// the local edits is `scene`.
    pub fn apply(&self, shown: [f32; 3], stored: (f64, f64), scene: [f32; 3]) -> [f32; 3] {
        let weight = self.field.weight(stored, scene) * self.colour[3];
        if weight <= 0.0 {
            return shown;
        }
        std::array::from_fn(|channel| {
            shown[channel] + (self.colour[channel] - shown[channel]) * weight
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AS_SHOT: (f64, f64) = (6000.0, 4000.0);
    const IDENTITY: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

    fn edits(exposure: f32) -> LocalEdits {
        LocalEdits {
            exposure,
            ..LocalEdits::NONE
        }
    }

    fn radial(centre: (f32, f32), radius: (f32, f32), angle: f32, feather: f32) -> LocalMask {
        LocalMask {
            parts: LocalParts::NONE,
            shape: LocalShape::Radial {
                centre,
                radius,
                angle,
                feather,
                roundness: 1.0,
            },
            invert: false,
            edits: edits(1.0),
        }
    }

    fn linear(start: (f32, f32), end: (f32, f32)) -> LocalMask {
        LocalMask {
            parts: LocalParts::NONE,
            shape: LocalShape::Linear { start, end },
            invert: false,
            edits: edits(-1.0),
        }
    }

    #[test]
    fn no_masks_is_none_and_changes_nothing() {
        let fields = LocalMasks::NONE.fields(AS_SHOT, IDENTITY);
        assert!(fields.is_empty());
        let tone = ToneAdjustments {
            contrast: 30.0,
            ..ToneAdjustments::IDENTITY
        };
        let pixel = [0.2, 0.3, 0.4];
        assert_eq!(fields.apply(pixel, &tone, (10.0, 10.0)), (pixel, tone));
        assert_eq!(fields.uniform(&tone), [0.0; MASK_UNIFORM_LEN]);
    }

    #[test]
    fn masks_without_edits_are_left_out_and_the_list_is_capped() {
        let none = LocalMask {
            edits: LocalEdits::NONE,
            ..linear((0.5, 0.0), (0.5, 0.5))
        };
        assert!(LocalMasks::new([none, none]).is_empty());
        let many = LocalMasks::new(std::iter::repeat_n(linear((0.0, 0.0), (0.0, 1.0)), 20));
        assert_eq!(many.len(), MAX_MASKS);
    }

    #[test]
    fn a_radial_is_full_inside_falls_over_its_feather_and_is_zero_outside() {
        let mask = radial((0.5, 0.5), (0.1, 0.1), 0.0, 0.5);
        let field = mask.field(AS_SHOT, IDENTITY).expect("radial");
        // Radius 600 px about (3000, 2000); the weight falls from 300 px.
        assert_eq!(field.weight((3000.0, 2000.0), [0.18; 3]), 1.0);
        assert_eq!(field.weight((3000.0 + 299.0, 2000.0), [0.18; 3]), 1.0);
        let mid = field.weight((3000.0 + 450.0, 2000.0), [0.18; 3]);
        assert!((mid - 0.5).abs() < 1e-3, "{mid}");
        assert_eq!(field.weight((3000.0 + 601.0, 2000.0), [0.18; 3]), 0.0);
        assert_eq!(field.weight((0.0, 0.0), [0.18; 3]), 0.0);
        // The box holds the whole outline and a pixel of margin.
        let [x0, y0, x1, y1] = field.shape.bounds.expect("bounded");
        assert!((x0 - 2399.0).abs() < 1e-3 && (x1 - 3601.0).abs() < 1e-3);
        assert!((y0 - 1399.0).abs() < 1e-3 && (y1 - 2601.0).abs() < 1e-3);
    }

    #[test]
    fn inverting_swaps_inside_and_outside() {
        let mask = LocalMask {
            invert: true,
            ..radial((0.5, 0.5), (0.1, 0.05), 30.0, 0.3)
        };
        let inverted = mask.field(AS_SHOT, IDENTITY).expect("radial");
        let plain = LocalMask {
            invert: false,
            ..mask
        }
        .field(AS_SHOT, IDENTITY)
        .expect("radial");
        for point in [
            (3000.0, 2000.0),
            (3300.0, 2100.0),
            (0.0, 0.0),
            (3500.0, 2300.0),
        ] {
            let sum = inverted.weight(point, [0.18; 3]) + plain.weight(point, [0.18; 3]);
            assert!((sum - 1.0).abs() < 1e-6, "{point:?}");
        }
        assert_eq!(inverted.weight((10.0, 10.0), [0.18; 3]), 1.0);
    }

    #[test]
    fn a_turned_ellipse_lies_along_its_angle() {
        // A long thin ellipse turned 90° clockwise stands upright.
        let mask = radial((0.5, 0.5), (0.2, 0.02), 90.0, 0.0);
        let field = mask.field(AS_SHOT, IDENTITY).expect("radial");
        assert_eq!(field.weight((3000.0, 2000.0 + 1000.0), [0.18; 3]), 1.0);
        assert_eq!(field.weight((3000.0 + 1000.0, 2000.0), [0.18; 3]), 0.0);
        // The box is tight around the turned ellipse.
        let [x0, _, x1, _] = field.shape.bounds.expect("bounded");
        assert!(x1 - x0 < 2.0 * 120.0 + 3.0, "{x0} {x1}");
        // Under any angle the box holds every point the weight reaches.
        for angle in [0.0, 17.0, 45.0, 120.0, -75.0] {
            let field = radial((0.3, 0.6), (0.2, 0.05), angle, 0.4)
                .field(AS_SHOT, IDENTITY)
                .expect("radial");
            let unbounded = MaskField {
                shape: ShapeField {
                    bounds: None,
                    ..field.shape
                },
                ..field
            };
            for y in (0..4000).step_by(37) {
                for x in (0..6000).step_by(41) {
                    let point = (f64::from(x), f64::from(y));
                    assert_eq!(
                        field.weight(point, [0.18; 3]),
                        unbounded.weight(point, [0.18; 3])
                    );
                }
            }
        }
    }

    #[test]
    fn a_linear_gradient_runs_from_start_to_end() {
        let field = linear((0.5, 0.1), (0.5, 0.4))
            .field(AS_SHOT, IDENTITY)
            .expect("linear");
        assert!(field.shape.bounds.is_none());
        assert_eq!(field.weight((100.0, 0.0), [0.18; 3]), 1.0);
        assert_eq!(field.weight((100.0, 400.0), [0.18; 3]), 1.0);
        let mid = field.weight((5000.0, 1000.0), [0.18; 3]);
        assert!((mid - 0.5).abs() < 1e-6, "{mid}");
        assert_eq!(field.weight((100.0, 1600.0), [0.18; 3]), 0.0);
        assert_eq!(field.weight((100.0, 3999.0), [0.18; 3]), 0.0);
        // Ends that meet make no gradient.
        assert!(
            linear((0.5, 0.5), (0.5, 0.5))
                .field(AS_SHOT, IDENTITY)
                .is_none()
        );
    }

    #[test]
    fn an_orientation_carries_the_mask_with_the_content() {
        // A 6000 × 4000 as-shot frame stored as 4000 × 6000: `x_s = y`,
        // `y_s = 6000 − x`.
        let affine = [0.0, 1.0, -1.0, 0.0, 0.0, 6000.0];
        let to_stored = |p: (f64, f64)| (p.1, 6000.0 - p.0);
        for mask in [
            radial((0.3, 0.2), (0.1, 0.04), 25.0, 0.6),
            linear((0.2, 0.1), (0.7, 0.5)),
        ] {
            let shown = mask.field(AS_SHOT, IDENTITY).expect("field");
            let stored = mask.field(AS_SHOT, affine).expect("field");
            for y in (0..4000).step_by(97) {
                for x in (0..6000).step_by(89) {
                    let point = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                    let a = shown.weight(point, [0.18; 3]);
                    let b = stored.weight(to_stored(point), [0.18; 3]);
                    assert!((a - b).abs() < 1e-5, "{point:?} {a} {b}");
                }
            }
        }
    }

    #[test]
    fn stacked_edits_sum_and_clamp_to_the_range() {
        let mask = |exposure: f32, shadows: f32| LocalMask {
            edits: LocalEdits {
                exposure,
                shadows,
                ..LocalEdits::NONE
            },
            ..linear((0.0, 0.0), (0.0, 1.0))
        };
        let fields = LocalMasks::new([mask(3.0, 80.0), mask(3.0, 80.0)]).fields(AS_SHOT, IDENTITY);
        let at = fields.at((10.0, 0.0), [0.18; 3]);
        assert_eq!(at.exposure, 6.0);
        assert_eq!(at.shadows, 160.0);
        let global = ToneAdjustments {
            shadows: 50.0,
            ..ToneAdjustments::IDENTITY
        };
        // The sum clamps to the control's range in the uniform…
        let tone = at.tone(&global);
        assert_eq!(
            tone.uniform(),
            ToneAdjustments {
                shadows: 100.0,
                ..ToneAdjustments::IDENTITY
            }
            .uniform()
        );
        // …and the exposure to ±4 stops.
        let pixel = [0.01, 0.01, 0.01];
        assert_eq!(
            at.expose(pixel),
            LocalEdits {
                exposure: 4.0,
                ..LocalEdits::NONE
            }
            .expose(pixel)
        );
    }

    #[test]
    fn local_brightening_never_lifts_a_pixel_past_white() {
        let up = LocalEdits {
            exposure: 4.0,
            ..LocalEdits::NONE
        };
        for level in [0.01_f32, 0.2, 0.5, 0.9, 0.99, 0.999] {
            let out = up.expose([level, level * 0.5, level * 0.2]);
            assert!(out[0] < 1.0, "{level} {out:?}");
            assert!(out[0] >= level);
        }
        assert_eq!(up.expose([1.5, 0.2, 0.1]), [1.5, 0.2, 0.1]);
    }

    #[test]
    fn the_uniform_holds_the_count_the_global_units_and_each_mask() {
        let fields = LocalMasks::new([
            radial((0.5, 0.5), (0.1, 0.1), 0.0, 0.5),
            linear((0.0, 0.0), (0.0, 1.0)),
        ])
        .fields(AS_SHOT, IDENTITY);
        let tone = ToneAdjustments {
            contrast: 50.0,
            saturation: f32::NAN,
            ..ToneAdjustments::IDENTITY
        };
        let values = fields.uniform(&tone);
        assert_eq!(values[0], 2.0);
        assert_eq!(values[4..8], [50.0, 0.0, 0.0, 0.0]);
        // Radial: kind 1, bounded; linear: kind 2, unbounded.
        assert_eq!(values[8 + 7], 1.0);
        assert_eq!(values[8 + 11], 1.0);
        assert_eq!(values[8 + 16], 1.0);
        assert_eq!(values[8 + MASK_FLOATS + 7], 2.0);
        assert_eq!(values[8 + MASK_FLOATS + 11], 0.0);
        assert_eq!(values[8 + MASK_FLOATS + 16], -1.0);
        assert_eq!(values[8 + 21..8 + 24], [0.0, 0.0, 0.0]);
        let warm = LocalMasks::new([LocalMask {
            edits: LocalEdits {
                temperature: 40.0,
                tint: -250.0,
                ..LocalEdits::NONE
            },
            ..linear((0.0, 0.0), (0.0, 1.0))
        }])
        .fields(AS_SHOT, IDENTITY)
        .uniform(&ToneAdjustments::IDENTITY);
        assert_eq!(warm[0], 1.0);
        assert_eq!(
            warm[8 + 16..8 + 24],
            [0.0, 0.0, 0.0, 0.0, 0.0, 40.0, -100.0, 0.0]
        );
    }

    fn white(temperature: f32, tint: f32) -> LocalEdits {
        LocalEdits {
            temperature,
            tint,
            ..LocalEdits::NONE
        }
    }

    fn luminance(rgb: [f32; 3]) -> f32 {
        0.2126729 * rgb[0] + 0.7151522 * rgb[1] + 0.072175 * rgb[2]
    }

    #[test]
    fn temp_and_tint_at_zero_change_nothing() {
        for pixel in [[0.2, 0.5, 0.9], [0.0, 0.0, 0.0], [3.0, -0.1, 0.4]] {
            assert_eq!(LocalEdits::NONE.adapt(pixel), pixel);
            assert_eq!(white(0.0, 0.0).adapt(pixel), pixel);
        }
        assert!(white(0.0, 0.0).is_none());
        assert!(!white(1.0, 0.0).is_none());
        assert!(!white(0.0, -1.0).is_none());
        assert!(
            LocalMasks::new([LocalMask {
                edits: white(0.0, 0.0),
                ..linear((0.0, 0.0), (0.0, 1.0))
            }])
            .is_empty()
        );
    }

    #[test]
    fn temp_warms_tint_turns_magenta_and_a_grey_keeps_its_luminance() {
        let grey = [0.18_f32; 3];
        let ratio = |rgb: [f32; 3]| (rgb[0] / rgb[2], rgb[1] / (0.5 * (rgb[0] + rgb[2])));
        for (edits, warmer, greener) in [
            (white(100.0, 0.0), Some(true), None),
            (white(-100.0, 0.0), Some(false), None),
            (white(0.0, 100.0), None, Some(false)),
            (white(0.0, -100.0), None, Some(true)),
            (white(60.0, 60.0), Some(true), Some(false)),
        ] {
            let out = edits.adapt(grey);
            assert!((luminance(out) - 0.18).abs() < 1e-5, "{edits:?} {out:?}");
            let (red_blue, green) = ratio(out);
            if let Some(warmer) = warmer {
                assert_eq!(red_blue > 1.05, warmer, "{edits:?} {out:?}");
                assert_eq!(red_blue < 0.95, !warmer, "{edits:?} {out:?}");
            }
            if let Some(greener) = greener {
                assert_eq!(green > 1.01, greener, "{edits:?} {out:?}");
                assert_eq!(green < 0.99, !greener, "{edits:?} {out:?}");
            }
            // Linear in the pixel, so black stays black.
            assert_eq!(edits.adapt([0.0; 3]), [0.0; 3]);
            let double = edits.adapt([0.36; 3]);
            for channel in 0..3 {
                assert!((double[channel] - 2.0 * out[channel]).abs() < 1e-6);
            }
        }
        // Symmetric in log space: warming then cooling by the same amount
        // brings the colour back (the luminance only to within the two
        // normalisations).
        let back = white(-70.0, -20.0).adapt(white(70.0, 20.0).adapt([0.3, 0.2, 0.1]));
        assert!((back[0] / back[1] - 1.5).abs() < 1e-5, "{back:?}");
        assert!((back[2] / back[1] - 0.5).abs() < 1e-5, "{back:?}");
        assert!((back[1] - 0.2).abs() < 1e-3, "{back:?}");
    }

    #[test]
    fn stacked_temp_and_tint_sum_and_clamp() {
        let mask = |temperature: f32, tint: f32| LocalMask {
            edits: white(temperature, tint),
            ..linear((0.0, 0.0), (0.0, 1.0))
        };
        let fields =
            LocalMasks::new([mask(70.0, -60.0), mask(70.0, -60.0)]).fields(AS_SHOT, IDENTITY);
        let at = fields.at((10.0, 0.0), [0.18; 3]);
        assert_eq!((at.temperature, at.tint), (140.0, -120.0));
        let pixel = [0.4, 0.3, 0.2];
        assert_eq!(at.adapt(pixel), white(100.0, -100.0).adapt(pixel));
        let tone = ToneAdjustments::IDENTITY;
        assert_eq!(
            fields.apply(pixel, &tone, (10.0, 0.0)),
            (white(100.0, -100.0).adapt(pixel), tone)
        );
        // Half way along the gradient, half the edit.
        let half = fields.at((10.0, 2000.0), [0.18; 3]);
        assert!((half.temperature - 70.0).abs() < 1e-3, "{half:?}");
        assert_eq!(
            white(500.0, f32::NAN).sanitized(),
            white(LOCAL_COLOUR_MAX, 0.0)
        );
    }

    /// Re-derives the Temp and Tint constants in f64 from their sources:
    /// IEC 61966-2-1's RGB to XYZ, the Bradford matrix, and Krystek's
    /// (1985) rational fit to the Planckian locus in CIE 1960 uv.
    #[test]
    fn the_temp_and_tint_constants_follow_from_their_derivation() {
        type M = [[f64; 3]; 3];
        let mul = |a: M, b: M| -> M {
            std::array::from_fn(|i| {
                std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum())
            })
        };
        let apply = |a: M, v: [f64; 3]| -> [f64; 3] {
            std::array::from_fn(|i| (0..3).map(|k| a[i][k] * v[k]).sum())
        };
        let srgb_to_xyz: M = [
            [0.4124564, 0.3575761, 0.1804375],
            [0.2126729, 0.7151522, 0.0721750],
            [0.0193339, 0.1191920, 0.9503041],
        ];
        let bradford: M = [
            [0.8951, 0.2664, -0.1614],
            [-0.7502, 1.7135, 0.0367],
            [0.0389, -0.0685, 1.0296],
        ];
        let rgb_to_lms = mul(bradford, srgb_to_xyz);
        let close = |actual: f32, expected: f64, what: &str| {
            assert!(
                (f64::from(actual) - expected).abs() < 1e-6,
                "{what}: {actual} against {expected}"
            );
        };
        for (row, expected) in RGB_TO_LMS.iter().zip(rgb_to_lms) {
            for (&actual, expected) in row.iter().zip(expected) {
                close(actual, expected, "RGB_TO_LMS");
            }
        }
        let product = |a: [[f32; 3]; 3], b: [[f32; 3]; 3]| -> M {
            std::array::from_fn(|i| {
                std::array::from_fn(|j| {
                    (0..3)
                        .map(|k| f64::from(a[i][k]) * f64::from(b[k][j]))
                        .sum()
                })
            })
        };
        let identity = product(LMS_TO_RGB, RGB_TO_LMS);
        for (i, row) in identity.iter().enumerate() {
            for (j, &value) in row.iter().enumerate() {
                let expected = if i == j { 1.0 } else { 0.0 };
                assert!(
                    (value - expected).abs() < 1e-6,
                    "LMS_TO_RGB {i} {j}: {value}"
                );
            }
        }
        // White's luminance per cone: Y's row of RGB to XYZ through the
        // inverse, at white's cone responses, normalised to sum to 1.
        let white_lms = apply(rgb_to_lms, [1.0; 3]);
        let luminance_row = srgb_to_xyz[1];
        let shares: [f64; 3] = std::array::from_fn(|cone| {
            (0..3)
                .map(|channel| luminance_row[channel] * f64::from(LMS_TO_RGB[channel][cone]))
                .sum::<f64>()
                * white_lms[cone]
        });
        let total: f64 = shares.iter().sum();
        assert!((total - 1.0).abs() < 1e-4, "{total}");
        for (&actual, share) in WHITE_LUMINANCE.iter().zip(shares) {
            close(actual, share / total, "WHITE_LUMINANCE");
        }
        assert_eq!(WHITE_LUMINANCE.iter().sum::<f32>(), 1.0);
        // Krystek's Planckian locus, xy from uv, and the cone responses
        // of white at luminance 1.
        let locus = |kelvin: f64| {
            let (t, t2) = (kelvin, kelvin * kelvin);
            let u = (0.860117757 + 1.54118254e-4 * t + 1.28641212e-7 * t2)
                / (1.0 + 8.42420235e-4 * t + 7.08145163e-7 * t2);
            let v = (0.317398726 + 4.22806245e-5 * t + 4.20481691e-8 * t2)
                / (1.0 - 2.89741816e-5 * t + 1.61456053e-7 * t2);
            (u, v)
        };
        let cones = |(u, v): (f64, f64)| {
            let d = 2.0 * u - 8.0 * v + 4.0;
            let (x, y) = (3.0 * u / d, 2.0 * v / d);
            apply(bradford, [x / y, 1.0, (1.0 - x - y) / y])
        };
        let normal = |kelvin: f64| {
            let h = 1e-3 * kelvin;
            let (a, b) = (locus(kelvin + h), locus(kelvin - h));
            let (du, dv) = (a.0 - b.0, a.1 - b.1);
            let length = du.hypot(dv);
            // The locus's normal, pointing above it (towards green).
            let (nu, nv) = (-dv / length, du / length);
            if nv < 0.0 { (-nu, -nv) } else { (nu, nv) }
        };
        let reference = 6504.0;
        let mired = 1e6 / reference;
        let neutral = cones(locus(reference));
        // Rendering the neutral as the target white multiplies each cone
        // by target / neutral.
        let log_gain = |target: [f64; 3]| -> [f64; 3] {
            std::array::from_fn(|cone| (target[cone] / neutral[cone]).log2())
        };
        let warm = log_gain(cones(locus(1e6 / (mired + 40.0))));
        let cold = log_gain(cones(locus(1e6 / (mired - 40.0))));
        for cone in 0..3 {
            close(
                TEMPERATURE_LOG2[cone],
                0.5 * (warm[cone] - cold[cone]),
                "TEMPERATURE_LOG2",
            );
        }
        let (nu, nv) = normal(reference);
        let point = locus(reference);
        let off = |duv: f64| cones((point.0 + duv * nu, point.1 + duv * nv));
        let magenta = log_gain(off(-0.01));
        let green = log_gain(off(0.01));
        for cone in 0..3 {
            close(
                TINT_LOG2[cone],
                0.5 * (magenta[cone] - green[cone]),
                "TINT_LOG2",
            );
        }
    }

    fn detail(mask: LocalMask, texture: f32, clarity: f32) -> LocalMask {
        LocalMask {
            edits: LocalEdits {
                texture,
                clarity,
                ..mask.edits
            },
            ..mask
        }
    }

    #[test]
    fn texture_and_clarity_masks_go_to_the_spatial_stage_only() {
        let both = detail(radial((0.3, 0.3), (0.1, 0.1), 0.0, 0.5), 40.0, 0.0);
        let only = LocalMask {
            edits: LocalEdits {
                clarity: -30.0,
                ..LocalEdits::NONE
            },
            ..linear((0.0, 0.4), (0.0, 0.6))
        };
        let tone = linear((0.0, 0.0), (0.0, 1.0));
        let masks = LocalMasks::new([both, only, tone]);
        assert_eq!(masks.len(), 3);
        assert_eq!(masks.detail_terms(), (true, true));
        // The final pass sees the masks with a final-pass edit, so a
        // Clarity-only mask renders it as without.
        let fields = masks.fields(AS_SHOT, IDENTITY);
        assert_eq!(fields.len(), 2);
        assert_eq!(
            fields.uniform(&ToneAdjustments::IDENTITY),
            LocalMasks::new([both, tone])
                .fields(AS_SHOT, IDENTITY)
                .uniform(&ToneAdjustments::IDENTITY)
        );
        assert_eq!(
            masks.filtered(LocalEdits::changes_final),
            LocalMasks::new([both, tone])
        );
        let details = masks.detail_fields(AS_SHOT, IDENTITY);
        assert_eq!(details.len(), 2);
        assert_eq!(
            details.detail_at((1800.0, 1200.0), [0.18; 3]),
            (40.0, -30.0)
        );
        assert_eq!(details.detail_at((5000.0, 3900.0), [0.18; 3]), (0.0, 0.0));
        assert_eq!(LocalMasks::new([tone]).detail_terms(), (false, false));
        assert!(
            LocalMasks::new([tone])
                .detail_fields(AS_SHOT, IDENTITY)
                .is_empty()
        );
        // Texture and Clarity clamp to their controls' range.
        let wild = detail(tone, 400.0, f32::NAN);
        let field = LocalMasks::new([wild]).detail_fields(AS_SHOT, IDENTITY);
        assert_eq!(
            (
                field.as_slice()[0].edits.texture,
                field.as_slice()[0].edits.clarity
            ),
            (100.0, 0.0)
        );
    }

    #[test]
    fn support_culling_keeps_every_mask_that_reaches_a_rect() {
        let masks = LocalMasks::new([
            detail(radial((0.25, 0.25), (0.05, 0.05), 0.0, 0.5), 50.0, 0.0),
            detail(linear((0.0, 0.5), (0.0, 0.75)), 0.0, 50.0),
            LocalMask {
                invert: true,
                ..detail(radial((0.75, 0.25), (0.05, 0.05), 0.0, 0.5), 20.0, 0.0)
            },
        ]);
        let fields = masks.detail_fields(AS_SHOT, IDENTITY);
        // Every rect: a mask culled from it is 0 at every pixel centre in it.
        for y0 in (0..4000).step_by(250) {
            for x0 in (0..6000).step_by(250) {
                let rect = [
                    f64::from(x0),
                    f64::from(y0),
                    f64::from(x0 + 250),
                    f64::from(y0 + 250),
                ];
                let kept = fields.restricted(rect);
                for field in fields.as_slice() {
                    if kept.as_slice().contains(field) {
                        continue;
                    }
                    for y in (y0..y0 + 250).step_by(5) {
                        for x in (x0..x0 + 250).step_by(5) {
                            let point = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                            assert_eq!(
                                field.weight(point, [0.18; 3]),
                                0.0,
                                "{rect:?} at {point:?}"
                            );
                        }
                    }
                }
            }
        }
        // Far below both, only the inverted radial is left; the linear
        // reaches the top of the frame (its full side), the radial only
        // its own corner.
        let far = fields.restricted([4000.0, 3500.0, 4100.0, 3600.0]);
        assert_eq!(far.len(), 1);
        assert!(far.as_slice()[0].shape.mask.invert);
        assert_eq!(fields.restricted([5000.0, 0.0, 5100.0, 100.0]).len(), 2);
        assert_eq!(fields.restricted([1400.0, 900.0, 1600.0, 1100.0]).len(), 3);
    }

    #[test]
    fn the_detail_key_follows_the_shapes_and_detail_edits_only() {
        let mask = detail(radial((0.3, 0.3), (0.1, 0.1), 0.0, 0.5), 40.0, 10.0);
        let key = |mask: LocalMask| {
            LocalMasks::new([mask])
                .detail_fields(AS_SHOT, IDENTITY)
                .detail_key()
        };
        assert_eq!(MaskFields::NONE.detail_key(), 0);
        assert_ne!(key(mask), 0);
        // An Exposure change of the same mask leaves the spatial stage.
        assert_eq!(
            key(mask),
            key(LocalMask {
                edits: LocalEdits {
                    exposure: 2.0,
                    ..mask.edits
                },
                ..mask
            })
        );
        assert_ne!(key(mask), key(detail(mask, 41.0, 10.0)));
        assert_ne!(key(mask), key(detail(mask, 40.0, 11.0)));
        assert_ne!(
            key(mask),
            key(LocalMask {
                invert: true,
                ..mask
            })
        );
        assert_ne!(
            key(mask),
            key(detail(
                radial((0.31, 0.3), (0.1, 0.1), 0.0, 0.5),
                40.0,
                10.0
            ))
        );
    }

    /// A stroke's points, radius and whether it erases.
    type Stroke<'a> = (&'a [(f32, f32)], f32, bool);

    fn brush(strokes: &[Stroke]) -> LocalMask {
        let strokes = crate::BrushStrokes::new(strokes.iter().map(|&(points, radius, erase)| {
            crate::BrushStroke {
                points: points
                    .iter()
                    .map(|&(x, y)| crate::BrushStroke::grid(x, y))
                    .collect(),
                radius,
                feather: 50.0,
                flow: 100.0,
                erase,
            }
        }));
        LocalMask {
            parts: LocalParts::NONE,
            shape: LocalShape::Brush(strokes),
            invert: false,
            edits: edits(1.0),
        }
    }

    #[test]
    fn a_brush_is_full_on_its_stroke_zero_off_it_and_erased_where_erased() {
        let mask = brush(&[
            (&[(0.2, 0.5), (0.8, 0.5)], 0.05, false),
            (&[(0.5, 0.5)], 0.03, true),
        ]);
        let field =
            |mask: LocalMask| LocalMasks::new([mask]).fields(AS_SHOT, IDENTITY).as_slice()[0];
        let painted = field(mask);
        assert!(painted.raster_key().is_some());
        assert!(painted.weight((1800.0, 2000.0), [0.18; 3]) > 0.99);
        assert_eq!(painted.weight((1800.0, 3000.0), [0.18; 3]), 0.0);
        assert!(
            painted.weight((3000.0, 2000.0), [0.18; 3]) < 0.01,
            "the erased dab"
        );
        let inverted = field(LocalMask {
            invert: true,
            ..mask
        });
        for point in [
            (1800.0, 2000.0),
            (1800.0, 3000.0),
            (3000.0, 2000.0),
            (4100.0, 2150.0),
        ] {
            assert!(
                (inverted.weight(point, [0.18; 3]) - (1.0 - painted.weight(point, [0.18; 3])))
                    .abs()
                    < 1e-6,
                "{point:?}"
            );
        }
        // Nothing painted, or strokes that only erase, is no mask; inverted,
        // the whole frame.
        let only_erased = brush(&[(&[(0.5, 0.5)], 0.1, true)]);
        for nothing in [brush(&[]), only_erased] {
            assert!(
                LocalMasks::new([nothing])
                    .fields(AS_SHOT, IDENTITY)
                    .is_empty()
            );
            let everywhere = field(LocalMask {
                invert: true,
                ..nothing
            });
            assert_eq!(everywhere.weight((3000.0, 2000.0), [0.18; 3]), 1.0);
            assert_eq!(everywhere.weight((10.0, 3990.0), [0.18; 3]), 1.0);
        }
    }

    #[test]
    fn support_culling_keeps_every_brush_that_reaches_a_rect() {
        let masks = LocalMasks::new([
            detail(
                brush(&[(&[(0.1, 0.1), (0.3, 0.2)], 0.04, false)]),
                50.0,
                0.0,
            ),
            LocalMask {
                invert: true,
                ..detail(brush(&[(&[(0.7, 0.7)], 0.05, false)]), 0.0, 40.0)
            },
        ]);
        for fields in [
            masks.fields(AS_SHOT, IDENTITY),
            masks.detail_fields(AS_SHOT, IDENTITY),
        ] {
            assert_eq!(fields.len(), 2);
            for y0 in (0..4000).step_by(500) {
                for x0 in (0..6000).step_by(500) {
                    let rect = [
                        f64::from(x0),
                        f64::from(y0),
                        f64::from(x0 + 500),
                        f64::from(y0 + 500),
                    ];
                    let kept = fields.restricted(rect);
                    for field in fields.as_slice() {
                        if kept.as_slice().contains(field) {
                            continue;
                        }
                        for y in (y0..y0 + 500).step_by(7) {
                            for x in (x0..x0 + 500).step_by(7) {
                                let point = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                                assert_eq!(
                                    field.weight(point, [0.18; 3]),
                                    0.0,
                                    "{rect:?} at {point:?}"
                                );
                            }
                        }
                    }
                }
            }
            // The stroke's corner is culled far away; the inverted dab
            // reaches everywhere but its middle.
            let far = fields.restricted([5000.0, 300.0, 5100.0, 400.0]);
            assert_eq!(far.len(), 1);
            assert!(far.as_slice()[0].shape.mask.invert);
        }
    }

    #[test]
    fn the_detail_key_follows_a_brushs_strokes() {
        let key = |mask: LocalMask| {
            LocalMasks::new([detail(mask, 40.0, 0.0)])
                .detail_fields(AS_SHOT, IDENTITY)
                .detail_key()
        };
        let one = brush(&[(&[(0.3, 0.3), (0.4, 0.3)], 0.05, false)]);
        assert_ne!(key(one), 0);
        assert_eq!(
            key(one),
            key(brush(&[(&[(0.3, 0.3), (0.4, 0.3)], 0.05, false)]))
        );
        assert_ne!(
            key(one),
            key(brush(&[(&[(0.3, 0.3), (0.41, 0.3)], 0.05, false)]))
        );
        assert_ne!(
            key(one),
            key(brush(&[(&[(0.3, 0.3), (0.4, 0.3)], 0.06, false)]))
        );
        assert_ne!(
            key(one),
            key(brush(&[
                (&[(0.3, 0.3), (0.4, 0.3)], 0.05, false),
                (&[(0.35, 0.3)], 0.01, true),
            ]))
        );
    }

    const BRIGHT: [f32; 3] = [0.6, 0.6, 0.6];
    const DARK: [f32; 3] = [0.02, 0.02, 0.02];

    fn bright() -> LocalShape {
        LocalShape::Luminance {
            low: 60.0,
            high: 100.0,
            feather: 0.0,
        }
    }

    fn combined(first: LocalMask, parts: &[(MaskMode, LocalShape)]) -> LocalMask {
        LocalMask {
            parts: LocalParts::new(parts.iter().copied()),
            ..first
        }
    }

    #[test]
    fn modes_add_subtract_and_intersect() {
        assert_eq!(MaskMode::Add.combine(0.25, 0.5), 0.5);
        assert_eq!(MaskMode::Subtract.combine(0.5, 0.25), 0.375);
        assert_eq!(MaskMode::Intersect.combine(0.5, 0.5), 0.25);
        assert!(!MaskMode::Add.narrows());
        assert!(MaskMode::Subtract.narrows() && MaskMode::Intersect.narrows());
        assert_eq!(
            [MaskMode::Add, MaskMode::Subtract, MaskMode::Intersect].map(MaskMode::code),
            [0.0, 1.0, 2.0]
        );
    }

    #[test]
    fn a_range_alone_selects_by_value_everywhere() {
        let mask = LocalMask {
            parts: LocalParts::NONE,
            shape: bright(),
            invert: false,
            edits: edits(1.0),
        };
        let field = mask.field(AS_SHOT, IDENTITY).expect("range");
        for point in [(0.0, 0.0), (3000.0, 2000.0), (5999.0, 3999.0)] {
            assert_eq!(field.weight(point, BRIGHT), 1.0);
            assert_eq!(field.weight(point, DARK), 0.0);
        }
        assert!(field.has_range() && field.shape.bounds.is_none());
        assert!(
            !field.is_zero_over([0.0, 0.0, 10.0, 10.0]),
            "ranges are never culled"
        );
        let inverted = LocalMask {
            invert: true,
            ..mask
        }
        .field(AS_SHOT, IDENTITY)
        .expect("range");
        assert_eq!(inverted.weight((5.0, 5.0), BRIGHT), 0.0);
        assert_eq!(inverted.weight((5.0, 5.0), DARK), 1.0);
        assert_eq!(inverted.uniform()[10], 1.0);
        assert_eq!(field.uniform()[7], crate::RangeField::LUMINANCE_KIND);
    }

    #[test]
    fn a_shape_intersected_with_a_range_is_both() {
        let sky = combined(
            linear((0.5, 0.0), (0.5, 0.5)),
            &[(MaskMode::Intersect, bright())],
        );
        let field = sky.field(AS_SHOT, IDENTITY).expect("combined");
        let top = (3000.0, 10.0);
        let bottom = (3000.0, 3900.0);
        let shape = linear((0.5, 0.0), (0.5, 0.5))
            .field(AS_SHOT, IDENTITY)
            .expect("linear");
        assert_eq!(field.weight(top, BRIGHT), shape.weight(top, BRIGHT));
        assert!(field.weight(top, BRIGHT) > 0.99);
        assert_eq!(field.weight(top, DARK), 0.0, "the tree on the horizon");
        assert_eq!(field.weight(bottom, BRIGHT), 0.0);
        // Half way down the gradient, half the weight where bright.
        let middle = field.weight((3000.0, 1000.0), BRIGHT);
        let plain = linear((0.5, 0.0), (0.5, 0.5))
            .field(AS_SHOT, IDENTITY)
            .expect("linear")
            .weight((3000.0, 1000.0), BRIGHT);
        assert_eq!(middle, plain);
        // The sum follows the weight, so a dark pixel under the sky keeps
        // its value exactly.
        let fields = LocalMasks::new([sky]).fields(AS_SHOT, IDENTITY);
        let tone = ToneAdjustments::default();
        assert_eq!(fields.apply(DARK, &tone, top), (DARK, tone));
        assert_ne!(fields.apply(BRIGHT, &tone, top).0, BRIGHT);
    }

    #[test]
    fn added_and_subtracted_shapes_follow_their_modes_in_order() {
        let left = radial((0.25, 0.5), (0.1, 0.1), 0.0, 0.0);
        let right = LocalShape::Radial {
            centre: (0.75, 0.5),
            radius: (0.1, 0.1),
            angle: 0.0,
            feather: 0.0,
            roundness: 1.0,
        };
        let hole = LocalShape::Radial {
            centre: (0.25, 0.5),
            radius: (0.02, 0.02),
            angle: 0.0,
            feather: 0.0,
            roundness: 1.0,
        };
        let both = combined(left, &[(MaskMode::Add, right), (MaskMode::Subtract, hole)])
            .field(AS_SHOT, IDENTITY)
            .expect("combined");
        let grey = [0.18; 3];
        assert_eq!(both.weight((1500.0, 2000.0), grey), 0.0, "the hole");
        assert_eq!(both.weight((1500.0 + 300.0, 2000.0), grey), 1.0);
        assert_eq!(both.weight((4500.0, 2000.0), grey), 1.0, "added");
        assert_eq!(both.weight((3000.0, 2000.0), grey), 0.0, "between");
        // Inverted, the result is inverted, the hole included.
        let inverted = combined(
            LocalMask {
                invert: true,
                ..left
            },
            &[(MaskMode::Add, right), (MaskMode::Subtract, hole)],
        )
        .field(AS_SHOT, IDENTITY)
        .expect("combined");
        for point in [
            (1500.0, 2000.0),
            (1800.0, 2000.0),
            (4500.0, 2000.0),
            (3000.0, 2000.0),
        ] {
            assert_eq!(
                inverted.weight(point, grey),
                1.0 - both.weight(point, grey),
                "{point:?}"
            );
        }
        // The components are uninverted, the invert in the first's slot.
        assert!(!inverted.shape.mask.invert);
        let uniform = inverted.uniform();
        assert_eq!(uniform[10], 1.0);
        assert_eq!(uniform[MaskField::PARTS_AT], 2.0);
        assert_eq!(both.uniform()[10], 0.0);
    }

    #[test]
    fn combined_culling_follows_the_modes() {
        let corner = radial((0.1, 0.1), (0.05, 0.05), 0.0, 0.5);
        let far = [5000.0, 3000.0, 5100.0, 3100.0];
        let near = [550.0, 350.0, 650.0, 450.0];
        let cull = |mask: LocalMask, rect: [f64; 4]| {
            mask.field(AS_SHOT, IDENTITY)
                .expect("field")
                .is_zero_over(rect)
        };
        // Intersected with a range: culled where the shape is.
        assert!(cull(
            combined(corner, &[(MaskMode::Intersect, bright())]),
            far
        ));
        assert!(!cull(
            combined(corner, &[(MaskMode::Intersect, bright())]),
            near
        ));
        // A range added reaches everywhere.
        assert!(!cull(combined(corner, &[(MaskMode::Add, bright())]), far));
        // A shape intersected with an elsewhere shape is nowhere.
        let elsewhere = LocalShape::Radial {
            centre: (0.9, 0.9),
            radius: (0.05, 0.05),
            angle: 0.0,
            feather: 0.5,
            roundness: 1.0,
        };
        assert!(cull(
            combined(corner, &[(MaskMode::Intersect, elsewhere)]),
            near
        ));
        assert!(!cull(combined(corner, &[(MaskMode::Add, elsewhere)]), near));
        // Inverted combinations reach everywhere.
        let inverted = LocalMask {
            invert: true,
            ..corner
        };
        assert!(!cull(
            combined(inverted, &[(MaskMode::Intersect, bright())]),
            far
        ));
        // And whatever is culled is 0 there.
        let mask = combined(corner, &[(MaskMode::Intersect, bright())]);
        let fields = LocalMasks::new([mask]).fields(AS_SHOT, IDENTITY);
        assert!(fields.restricted(far).is_empty());
        assert_eq!(fields.restricted(near).len(), 1);
    }

    #[test]
    fn a_degenerate_component_or_a_second_brush_weighs_nothing() {
        let dab = |x: f32| brush(&[(&[(x, 0.5)], 0.05, false)]).shape;
        let first = brush(&[(&[(0.25, 0.5)], 0.05, false)]);
        let mask = combined(
            first,
            &[
                (MaskMode::Add, dab(0.75)),
                (
                    MaskMode::Add,
                    LocalShape::Linear {
                        start: (0.5, 0.5),
                        end: (0.5, 0.5),
                    },
                ),
            ],
        );
        let field = mask.field(AS_SHOT, IDENTITY).expect("combined");
        let grey = [0.18; 3];
        assert_eq!(field.weight((1500.0, 2000.0), grey), 1.0);
        assert_eq!(field.weight((4500.0, 2000.0), grey), 0.0, "second brush");
        assert_eq!(field.brush().map(|(slot, _)| slot), Some(BrushSlot::First));
        // A brush in a further component is found there.
        let ranged = combined(
            LocalMask {
                shape: bright(),
                ..first
            },
            &[(MaskMode::Intersect, dab(0.25))],
        )
        .field(AS_SHOT, IDENTITY)
        .expect("combined");
        assert_eq!(
            ranged.brush().map(|(slot, _)| slot),
            Some(BrushSlot::Part(0))
        );
        let fields = LocalMasks::new([
            linear((0.5, 0.0), (0.5, 0.5)),
            combined(
                LocalMask {
                    shape: bright(),
                    ..first
                },
                &[(MaskMode::Intersect, dab(0.25))],
            ),
        ])
        .fields(AS_SHOT, IDENTITY);
        let brushes = fields.brushes();
        assert_eq!(brushes.len(), 1);
        assert_eq!(
            brushes[0].0,
            MASK_PARTS_AT + MAX_PARTS * PART_FLOATS + MaskField::BRUSH_LAYER
        );
    }

    #[test]
    fn the_uniform_puts_each_mask_s_parts_in_its_slots() {
        let sky = combined(
            linear((0.5, 0.0), (0.5, 0.5)),
            &[(MaskMode::Intersect, bright())],
        );
        let plain = radial((0.5, 0.5), (0.1, 0.1), 0.0, 0.5);
        let fields = LocalMasks::new([plain, sky]).fields(AS_SHOT, IDENTITY);
        let values = fields.uniform(&ToneAdjustments::default());
        assert_eq!(values[8 + MaskField::PARTS_AT], 0.0);
        assert_eq!(values[8 + MASK_FLOATS + MaskField::PARTS_AT], 1.0);
        assert!(
            values[MASK_PARTS_AT..MASK_PARTS_AT + MAX_PARTS * PART_FLOATS]
                .iter()
                .all(|&value| value == 0.0)
        );
        let part = MASK_PARTS_AT + MAX_PARTS * PART_FLOATS;
        assert_eq!(values[part + 7], crate::RangeField::LUMINANCE_KIND);
        assert_eq!(values[part + 16], MaskMode::Intersect.code());
        // A mask without parts writes exactly what step 5 wrote.
        let alone = LocalMasks::new([plain]).fields(AS_SHOT, IDENTITY);
        let field = alone.as_slice()[0];
        assert_eq!(field.uniform()[..16], field.shape.uniform());
        assert_eq!(field.uniform()[MaskField::PARTS_AT], 0.0);
    }

    #[test]
    fn the_detail_key_follows_parts_ranges_and_the_scene() {
        let key = |mask: LocalMask, exposure: f32| {
            let scene = RangeScene {
                exposure,
                ..RangeScene::IDENTITY
            };
            LocalMasks::new([detail(mask, 40.0, 0.0)])
                .detail_fields(AS_SHOT, IDENTITY)
                .detail_key_with(&scene.key_bits())
        };
        let plain = linear((0.5, 0.0), (0.5, 0.5));
        let sky = combined(plain, &[(MaskMode::Intersect, bright())]);
        assert_ne!(key(plain, 1.0), key(sky, 1.0));
        assert_ne!(key(sky, 1.0), key(sky, 2.0));
        let softer = combined(
            plain,
            &[(
                MaskMode::Intersect,
                LocalShape::Luminance {
                    low: 60.0,
                    high: 100.0,
                    feather: 0.5,
                },
            )],
        );
        assert_ne!(key(sky, 1.0), key(softer, 1.0));
        let colour = |hue: f32| {
            combined(
                plain,
                &[(
                    MaskMode::Intersect,
                    LocalShape::Colour {
                        hue,
                        saturation: 0.3,
                        range: 0.2,
                        feather: 0.2,
                    },
                )],
            )
        };
        assert_ne!(key(colour(240.0), 1.0), key(colour(250.0), 1.0));
        assert_ne!(key(colour(240.0), 1.0), key(colour(240.0), 2.0));
        assert!(sky.has_range() && colour(240.0).has_range() && !plain.has_range());
        assert_eq!(
            LocalMasks::new([detail(plain, 40.0, 0.0)])
                .detail_fields(AS_SHOT, IDENTITY)
                .detail_key_with(&[]),
            LocalMasks::new([detail(plain, 40.0, 0.0)])
                .detail_fields(AS_SHOT, IDENTITY)
                .detail_key(),
        );
    }
}
