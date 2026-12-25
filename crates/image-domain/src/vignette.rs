//! Vignetting (#189): the manual lens vignetting correction of process 10
//! and the creative post-crop vignette.
//!
//! Both are position-only: a pixel's change depends on its colour and on
//! where it is in a frame, never on its neighbours, so a region, a tile or a
//! binned level renders exactly the pixels of the whole image there.
//!
//! **Lens vignetting** ([`LensVignetting`]) is a scene-linear gain in the
//! developed (stored) frame, centred on the sensor, applied before exposure
//! and on top of any lens profile the RAW embeds (process 5). Its log2 gain
//! is `amount · CORNER_STOPS · f(d)`, where `d` is the distance from the
//! centre (1 at the frame's corners) and `f` is the falloff shape: 0 at the
//! centre and 1 at the corners, so the corners gain exactly the amount.
//!
//! **The post-crop vignette** ([`PostCropVignette`]) darkens or lightens the
//! edges of the cropped frame through a [`RadialMask`]. It follows the crop,
//! as a frame around the picture does. Its default style (#197,
//! [`VignetteStyle::Exposure`]) is a [`MaskedExposure`]: a scene-linear
//! exposure offset with highlight protection, after the photo's exposure
//! and before the tone controls, the curve and the LUT. The Paint style
//! (#189's vignette, kept for the photos that used it) works on
//! display-referred values instead, the last step of the final pass.
//!
//! The shapes are this project's own: an ellipse through the frame's
//! corners that the Roundness control blends towards a circle (and, for the
//! post-crop vignette, towards a rounded rectangle), a power-law falloff
//! hardened towards a smoothstep band for small, hard vignettes. The radial
//! shape, the mask and the local exposure live in [`crate::mask`], for
//! masked local adjustments (#198) to share.

use crate::film::FilmField;
use crate::grain::{GrainField, GrainPlan, GrainPlans};
use crate::local::{MaskFields, OverlayField};
use crate::mask::{
    LocalExposure, MAX_DISTANCE, MaskedExposure, RadialMask, RadialShape, smoothstep,
};

/// Manual lens vignetting (#189, process 10), in Develop ▸ Lens ▸
/// Vignetting Correction. Values are the controls' own: `amount` in
/// `-400..=400` (positive brightens the corners, removing vignetting;
/// negative darkens them, e.g. to undo an over-correcting profile; #204
/// widened it from `-100..=100` and #384 from `-200..=200`, every 100
/// still being [`Self::CORNER_STOPS`]), the rest in `0..=100` apart from the centre
/// offset in `-100..=100` (percent of the half-size).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LensVignetting {
    pub amount: f32,
    /// Where the falloff is half its corner value: higher keeps it nearer
    /// the corners.
    pub midpoint: f32,
    /// 0 is a gradual falloff; higher hardens it into a narrow band around
    /// the midpoint, for small, hard vignettes (a hood, a filter ring).
    pub hardness: f32,
    /// 100 is a circle (optical vignetting); 0 follows the frame's aspect.
    pub roundness: f32,
    /// The centre's offset across the photo as shown before any edit (its
    /// EXIF orientation), in percent of the half-width and half-height.
    pub offset_x: f32,
    pub offset_y: f32,
}

impl LensVignetting {
    /// ±8 EV at the corners of the uncropped frame (#204, #384): strong
    /// vignetting (a fast lens wide open, an adapted or medium-format lens)
    /// needs more than ±2 EV, and a photo cropped to 1:1 or tighter only
    /// sees part of it (a 1:1 crop's corners get about 60–70 % of the
    /// stops at Midpoint 50).
    pub const AMOUNT_MIN: f32 = -400.0;
    pub const AMOUNT_MAX: f32 = 400.0;
    /// The corners' gain at an amount of 100: +2 EV (+8 EV at 400).
    pub const CORNER_STOPS: f32 = 2.0;
    pub const OFF: Self = Self {
        amount: 0.0,
        midpoint: 50.0,
        hardness: 0.0,
        roundness: 100.0,
        offset_x: 0.0,
        offset_y: 0.0,
    };

    pub fn is_active(&self) -> bool {
        self.amount != 0.0
    }

    /// The falloff shape these controls describe.
    pub fn falloff(&self) -> Falloff {
        Falloff::new(self.midpoint / 100.0, self.hardness / 100.0)
    }

    /// The correction over a developed frame of `stored` pixels, or `None`
    /// at an amount of 0 (an exact no-op). `offset` is the centre's offset
    /// as fractions of the stored half-size along the stored axes: the
    /// controls' offset mapped through the EXIF orientation.
    pub fn field(&self, stored: (f64, f64), offset: (f64, f64)) -> Option<LensVignettingField> {
        self.is_active().then(|| self.shape_field(stored, offset))
    }

    /// [`Self::field`] at any amount, for the falloff preview.
    pub fn shape_field(&self, stored: (f64, f64), offset: (f64, f64)) -> LensVignettingField {
        let centre = (
            stored.0 * 0.5 * (1.0 + offset.0),
            stored.1 * 0.5 * (1.0 + offset.1),
        );
        LensVignettingField {
            shape: RadialShape::new(stored, centre, self.roundness / 100.0),
            falloff: self.falloff(),
            stops: self.amount / 100.0 * Self::CORNER_STOPS,
        }
    }

    /// The offset controls as fractions of the half-size, `(x, y)` across
    /// the photo as shown.
    pub fn offset(&self) -> (f64, f64) {
        (
            f64::from(self.offset_x) / 100.0,
            f64::from(self.offset_y) / 100.0,
        )
    }
}

impl Default for LensVignetting {
    fn default() -> Self {
        Self::OFF
    }
}

/// A falloff `f(d)`: 0 at the centre and exactly 1 at `d = 1`, monotonic.
///
/// `f(d) = (1 - h)·d^p + h·(S(d) - S(0))/(S(1) - S(0))`, where `d^p`
/// reaches one half at the midpoint `m` (`p = ln ½ / ln m`) and `S` is a
/// smoothstep across a band around `m` that narrows as the hardness `h`
/// rises.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Falloff {
    pub power: f32,
    pub midpoint: f32,
    pub band: f32,
    pub hardness: f32,
    /// `S(0)` and `S(1)`, so the band term is 0 at the centre and 1 at the
    /// corners.
    pub band_at_centre: f32,
    pub band_at_corner: f32,
}

impl Falloff {
    /// `midpoint` and `hardness` in `0..=1`. The midpoint 0.5 is `f = d²`,
    /// which matches the shape of the embedded profile of the GFX 50R
    /// fixture (its log gain at 0.71 of the half-diagonal is 51 % of the
    /// corner's).
    pub fn new(midpoint: f32, hardness: f32) -> Self {
        let power = 2.0 * 4.0_f32.powf(midpoint.clamp(0.0, 1.0) * 2.0 - 1.0);
        let midpoint = 0.5_f32.powf(1.0 / power);
        let hardness = hardness.clamp(0.0, 1.0);
        let band = 0.06 + 0.29 * (1.0 - hardness);
        let band_at_centre = smoothstep(midpoint - band, midpoint + band, 0.0);
        let band_at_corner = smoothstep(midpoint - band, midpoint + band, 1.0);
        Self {
            power,
            midpoint,
            band,
            hardness,
            band_at_centre,
            band_at_corner,
        }
    }

    pub fn at(&self, distance: f32) -> f32 {
        let d = distance.clamp(0.0, MAX_DISTANCE);
        let soft = d.powf(self.power);
        if self.hardness == 0.0 {
            return soft;
        }
        let hard = (smoothstep(self.midpoint - self.band, self.midpoint + self.band, d)
            - self.band_at_centre)
            / (self.band_at_corner - self.band_at_centre);
        soft + (hard - soft) * self.hardness
    }

    fn uniform(&self) -> [f32; 4] {
        [self.power, self.midpoint, self.band, self.hardness]
    }
}

/// [`LensVignetting`] resolved over a developed frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LensVignettingField {
    pub shape: RadialShape,
    pub falloff: Falloff,
    /// The corners' log2 gain.
    pub stops: f32,
}

impl LensVignettingField {
    /// The falloff at a developed-frame point, in `0..` (1 at the corners).
    pub fn falloff_at(&self, stored: (f64, f64)) -> f32 {
        self.falloff.at(self.shape.distance(stored))
    }

    /// The linear gain at a developed-frame point.
    pub fn gain_at(&self, stored: (f64, f64)) -> f32 {
        (self.stops * self.falloff_at(stored)).exp2()
    }

    /// `rgb` corrected at a developed-frame point.
    pub fn apply(&self, rgb: [f32; 3], stored: (f64, f64)) -> [f32; 3] {
        let gain = self.gain_at(stored);
        rgb.map(|channel| channel * gain)
    }

    /// The shader's uniform (`tiled.wgsl`), three vec4s: `[cx, cy, sx, sy]`,
    /// `[power, midpoint, band, hardness]`, `[S(0), S(1), stops, 0]`.
    pub fn uniform(&self) -> [f32; 12] {
        let [cx, cy, sx, sy, _] = self.shape.uniform();
        let [power, midpoint, band, hardness] = self.falloff.uniform();
        [
            cx,
            cy,
            sx,
            sy,
            power,
            midpoint,
            band,
            hardness,
            self.falloff.band_at_centre,
            self.falloff.band_at_corner,
            self.stops,
            0.0,
        ]
    }

    /// The field over a frame `factor` times coarser (its points divided
    /// by `factor`).
    pub fn scaled(&self, factor: f64) -> Self {
        Self {
            shape: self.shape.scaled(factor),
            ..*self
        }
    }
}

/// How the post-crop vignette changes the edges of the frame (#197).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum VignetteStyle {
    /// A scene-linear exposure offset ([`LocalExposure`]) before the tone
    /// controls, the base tone curve and the LUT: brightened edges gain
    /// real exposure and roll off below white, darkened ones lose it
    /// (sparing highlights by Highlights). The default.
    #[default]
    Exposure,
    /// An overlay on the finished picture, after the LUT (#189's vignette):
    /// darkening scales towards black, lightening blends towards white.
    /// Vignettes saved before #197 keep it.
    Paint,
}

impl VignetteStyle {
    pub const ALL: [Self; 2] = [Self::Exposure, Self::Paint];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Exposure => "Exposure",
            Self::Paint => "Paint",
        }
    }

    /// The stored and command name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Exposure => "exposure",
            Self::Paint => "paint",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|style| style.name() == name)
    }
}

/// The creative post-crop vignette (#189, #197), in Develop ▸ Effects ▸
/// Post-Crop Vignette: `amount` in `-200..=200` (negative darkens the edges
/// of the cropped frame, positive lightens them; #204 widened it from
/// `-100..=100`), `roundness` in `-100..=100` (0 is the ellipse through
/// the corners, 100 a circle, -100 nearly the frame's rectangle), the rest
/// in `0..=100`.
///
/// Beyond ±100 the Exposure style goes on at [`Self::STOPS`] per 100 (±4 EV
/// at ±200). Paint is already black or white at the full mask at ±100;
/// beyond it the same formula saturates sooner, so the black or white
/// reaches further into the frame (the clamp to `0..=1` on encoding).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PostCropVignette {
    pub amount: f32,
    /// How far from the centre the vignette begins: higher keeps it nearer
    /// the corners.
    pub midpoint: f32,
    pub roundness: f32,
    /// The width of the transition: 0 is a hard edge.
    pub feather: f32,
    /// How much bright areas (a lamp, the sky) are spared.
    pub highlights: f32,
    pub style: VignetteStyle,
}

impl PostCropVignette {
    pub const AMOUNT_MIN: f32 = -200.0;
    pub const AMOUNT_MAX: f32 = 200.0;
    /// The Exposure style's offset at the full mask and an amount of ±100
    /// (±4 EV at ±200).
    pub const STOPS: f32 = 2.0;
    pub const OFF: Self = Self {
        amount: 0.0,
        midpoint: 50.0,
        roundness: 0.0,
        feather: 50.0,
        highlights: 0.0,
        style: VignetteStyle::Exposure,
    };

    pub fn is_active(&self) -> bool {
        self.amount != 0.0
    }

    /// The vignette over the cropped frame `[x0, y0, x1, y1]` (in whatever
    /// coordinates it is evaluated in: screen pixels in Develop, output
    /// pixels in an export), or `None` at an amount of 0 (an exact no-op).
    pub fn field(&self, frame: [f64; 4]) -> Option<PostCropField> {
        self.is_active().then(|| self.shape_field(frame))
    }

    /// [`Self::field`] at any amount, for the mask preview.
    pub fn shape_field(&self, frame: [f64; 4]) -> PostCropField {
        let [x0, y0, x1, y1] = frame;
        PostCropField {
            mask: RadialMask {
                shape: RadialShape::new(
                    (x1 - x0, y1 - y0),
                    ((x0 + x1) * 0.5, (y0 + y1) * 0.5),
                    self.roundness / 100.0,
                ),
                centre: 0.25 + 0.9 * self.midpoint / 100.0,
                width: 0.05 + 0.95 * self.feather / 100.0,
            },
            amount: self.amount / 100.0,
            highlights: self.highlights / 100.0,
            style: self.style,
        }
    }
}

impl Default for PostCropVignette {
    fn default() -> Self {
        Self::OFF
    }
}

/// [`PostCropVignette`] resolved over a cropped frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PostCropField {
    pub mask: RadialMask,
    /// `-2..=2`.
    pub amount: f32,
    /// `0..=1`.
    pub highlights: f32,
    pub style: VignetteStyle,
}

impl PostCropField {
    /// The vignette's mask at a frame point: 0 inside, 1 where it is full.
    pub fn mask_at(&self, point: (f64, f64)) -> f32 {
        self.mask.at(point)
    }

    /// The Exposure style as a masked local exposure; `None` for Paint.
    pub fn exposure(&self) -> Option<MaskedExposure> {
        (self.style == VignetteStyle::Exposure).then(|| MaskedExposure {
            mask: self.mask,
            exposure: LocalExposure::new(self.amount * PostCropVignette::STOPS, self.highlights),
        })
    }

    /// Exposed scene-linear `rgb` at a frame point: the Exposure style's
    /// offset, before the tone controls, the curve and the LUT. Paint
    /// leaves it alone.
    pub fn apply_exposed(&self, rgb: [f32; 3], point: (f64, f64)) -> [f32; 3] {
        match self.exposure() {
            Some(exposure) => exposure.apply(rgb, point),
            None => rgb,
        }
    }

    /// Display-referred (encoded sRGB, `0..=1`) `rgb` at a frame point: the
    /// Paint style, after the LUT. Exposure leaves it alone.
    pub fn apply_display(&self, rgb: [f32; 3], point: (f64, f64)) -> [f32; 3] {
        match self.style {
            VignetteStyle::Paint => self.paint(rgb, self.mask_at(point)),
            VignetteStyle::Exposure => rgb,
        }
    }

    /// Display-referred `rgb` at a frame point after the film stage
    /// (#479), which takes the place of the display step: Paint as
    /// [`Self::apply_display`]; the Exposure style's offset on the
    /// display-linear values, since the film has already developed the
    /// scene.
    pub fn apply_after_film(&self, rgb: [f32; 3], point: (f64, f64)) -> [f32; 3] {
        match self.exposure() {
            Some(exposure) => exposure
                .apply(rgb.map(srgb_to_linear), point)
                .map(linear_to_srgb),
            None => self.apply_display(rgb, point),
        }
    }

    /// `rgb` painted at `mask`: in linear light, darkening scales towards
    /// black and lightening blends towards white; Highlights spares bright
    /// pixels from darkening. Beyond an amount of ±1 the result passes
    /// black or white sooner and is clamped on encoding.
    pub fn paint(&self, rgb: [f32; 3], mask: f32) -> [f32; 3] {
        let luma = crate::LUMINANCE[0] * rgb[0]
            + crate::LUMINANCE[1] * rgb[1]
            + crate::LUMINANCE[2] * rgb[2];
        let linear = rgb.map(srgb_to_linear);
        let out = if self.amount < 0.0 {
            let spared = self.highlights * smoothstep(0.5, 1.0, luma);
            let k = 1.0 + self.amount * mask * (1.0 - spared);
            linear.map(|channel| channel * k)
        } else {
            let k = self.amount * mask;
            linear.map(|channel| channel + (1.0 - channel) * k)
        };
        out.map(linear_to_srgb)
    }

    /// The shader's uniform (`tiled.wgsl`), three vec4s: the mask's
    /// `[cx, cy, sx, sy]` and `[exponent, centre, width, amount]` (the
    /// stops for Exposure), then `[highlights, style, p, 0]` with style 1
    /// for Exposure and `p` its roll-off knee.
    pub fn uniform(&self) -> [f32; 12] {
        let [cx, cy, sx, sy, exponent, centre, width, _] = self.mask.uniform();
        let (amount, style, rolloff) = match self.exposure() {
            Some(masked) => {
                let [stops, _, rolloff] = masked.exposure.uniform();
                (stops, 1.0, rolloff)
            }
            None => (self.amount, 0.0, 0.0),
        };
        [
            cx,
            cy,
            sx,
            sy,
            exponent,
            centre,
            width,
            amount,
            self.highlights,
            style,
            rolloff,
            0.0,
        ]
    }

    /// The field over a frame `factor` times coarser.
    pub fn scaled(&self, factor: f64) -> Self {
        Self {
            mask: self.mask.scaled(factor),
            ..*self
        }
    }
}

fn srgb_to_linear(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    if value <= 0.040_45 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

/// What the viewport's vignetting view shows instead of the photo (#189):
/// a display mode while a vignetting slider is dragged, never an edit.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum FalloffPreview {
    #[default]
    Off,
    /// The lens correction's falloff in greys: black where it changes
    /// nothing, white where it gains the full amount (the corners).
    Lens,
    /// The post-crop vignette's mask: white where it is full.
    Vignette,
}

impl FalloffPreview {
    pub const fn code(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Lens => 1.0,
            Self::Vignette => 2.0,
        }
    }
}

/// The vignettes of one frame, as the final pass evaluates them: the lens
/// correction in developed-frame (stored) coordinates and the post-crop
/// vignette in the coordinates of the pixels drawn (screen or output).
/// They also carry the frame's masked local adjustments (#198), the other
/// position-dependent step, in stored coordinates like the lens field.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vignettes {
    pub lens: Option<LensVignettingField>,
    pub post_crop: Option<PostCropField>,
    /// The local masks (#198), resolved into the stored frame.
    pub masks: MaskFields,
    /// The falloff view: with it the frame shows the named field's grey
    /// (which is then present at any amount) and no photo.
    pub preview: FalloffPreview,
    /// The Masks tool's tint over the photo on screen (#198), last.
    pub overlay: Option<OverlayField>,
    /// Effects ▸ Grain (#265) in the stored frame, after the painted
    /// vignette and before the overlay; each view resolves it for its
    /// pixels' sizes ([`Self::grain_plans`]).
    pub grain: Option<GrainField>,
    /// The film stage (#479) over the cropped frame, after the tone and
    /// colour controls; the final pass splits around it.
    pub film: Option<FilmField>,
}

impl Vignettes {
    pub const OFF: Self = Self {
        lens: None,
        post_crop: None,
        masks: MaskFields::NONE,
        preview: FalloffPreview::Off,
        overlay: None,
        grain: None,
        film: None,
    };

    /// The grain for pixels `footprint` stored pixels wide; `None` without
    /// grain or while the falloff view shows instead of the photo.
    pub fn grain_plan(&self, footprint: f64) -> Option<GrainPlan> {
        self.grain_field().map(|grain| grain.plan(footprint))
    }

    /// [`Self::grain_plan`] for pixels all `footprint` stored pixels wide,
    /// or (`None`) each its own (through a warp).
    pub fn grain_plans(&self, footprint: Option<f64>) -> Option<GrainPlans> {
        self.grain_field()
            .map(|grain| GrainPlans::new(grain, footprint))
    }

    /// The film stage, unless the falloff view shows instead of the photo.
    pub fn film_field(&self) -> Option<FilmField> {
        self.film.filter(|_| self.preview == FalloffPreview::Off)
    }

    /// The grain's field, as [`Self::grain_plan`] shows it.
    pub fn grain_field(&self) -> Option<GrainField> {
        self.grain.filter(|_| self.preview == FalloffPreview::Off)
    }

    /// The falloff view's grey at a pixel, when it is on: the lens
    /// falloff at `stored`, or the post-crop mask at `point`.
    pub fn preview_grey(&self, stored: Option<(f64, f64)>, point: (f64, f64)) -> Option<f32> {
        match self.preview {
            FalloffPreview::Off => None,
            FalloffPreview::Lens => Some(
                self.lens
                    .zip(stored)
                    .map_or(0.0, |(lens, stored)| lens.falloff_at(stored).min(1.0)),
            ),
            FalloffPreview::Vignette => Some(
                self.post_crop
                    .map_or(0.0, |vignette| vignette.mask_at(point)),
            ),
        }
    }

    /// The vignettes over pixels `factor` times coarser in the drawn
    /// frame (a reduced CPU draft): the post-crop field scales with the
    /// pixels, the lens field, the masks and the grain stay in the
    /// developed frame.
    pub fn reduced(&self, factor: f64) -> Self {
        Self {
            post_crop: self.post_crop.map(|field| field.scaled(factor)),
            ..*self
        }
    }

    /// The shader's uniform (`tiled.wgsl`): the lens field (three vec4s,
    /// enabled by `[11]`), the post-crop field (three vec4s, enabled by
    /// `[23]`) and the preview mode (`[24]`), padded to seven vec4s.
    pub fn uniform(&self) -> [f32; 28] {
        let mut values = [0.0_f32; 28];
        if let Some(lens) = self.lens {
            values[..12].copy_from_slice(&lens.uniform());
            values[11] = 1.0;
        }
        if let Some(post_crop) = self.post_crop {
            values[12..24].copy_from_slice(&post_crop.uniform());
            values[23] = 1.0;
        }
        values[24] = self.preview.code();
        values
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STORED: (f64, f64) = (6000.0, 4000.0);

    fn lens(amount: f32) -> LensVignetting {
        LensVignetting {
            amount,
            ..LensVignetting::OFF
        }
    }

    #[test]
    fn off_is_no_field() {
        assert!(LensVignetting::OFF.field(STORED, (0.0, 0.0)).is_none());
        assert!(
            PostCropVignette::OFF
                .field([0.0, 0.0, 10.0, 10.0])
                .is_none()
        );
        assert_eq!(Vignettes::OFF.uniform(), [0.0; 28]);
    }

    #[test]
    fn the_centre_is_unchanged_and_every_corner_gains_the_amount() {
        for roundness in [0.0, 50.0, 100.0] {
            for midpoint in [0.0, 25.0, 50.0, 75.0, 100.0] {
                for hardness in [0.0, 50.0, 100.0] {
                    let controls = LensVignetting {
                        amount: 50.0,
                        midpoint,
                        hardness,
                        roundness,
                        ..LensVignetting::OFF
                    };
                    let field = controls.field(STORED, (0.0, 0.0)).expect("on");
                    assert_eq!(field.gain_at((3000.0, 2000.0)), 1.0);
                    for corner in [(0.0, 0.0), (6000.0, 0.0), (0.0, 4000.0), (6000.0, 4000.0)] {
                        let gain = field.gain_at(corner);
                        assert!((gain - 2.0).abs() < 1e-4, "{controls:?} {corner:?} {gain}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_falloff_rises_monotonically_and_hardness_narrows_it() {
        for hardness in [0.0, 0.3, 0.7, 1.0] {
            let falloff = Falloff::new(0.6, hardness);
            let mut last = 0.0;
            for step in 0..=150 {
                let value = falloff.at(step as f32 / 100.0);
                assert!(value >= last - 1e-6, "{hardness} {step}");
                last = value;
            }
            assert!((falloff.at(1.0) - 1.0).abs() < 1e-6);
            assert_eq!(falloff.at(0.0), 0.0);
        }
        // A hard falloff leaves more of the middle alone and is steeper
        // around its midpoint.
        let (soft, hard) = (Falloff::new(0.8, 0.0), Falloff::new(0.8, 1.0));
        assert!(hard.at(0.5) < soft.at(0.5) * 0.1);
        let slope = |f: Falloff| f.at(f.midpoint + 0.02) - f.at(f.midpoint - 0.02);
        assert!(slope(hard) > 3.0 * slope(soft));
        // The default midpoint is d².
        let default = LensVignetting::OFF.falloff();
        assert!((default.at(0.5) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn roundness_blends_the_frame_ellipse_into_a_circle() {
        let size = (300.0, 200.0);
        let centre = (150.0, 100.0);
        let ellipse = RadialShape::new(size, centre, 0.0);
        let circle = RadialShape::new(size, centre, 1.0);
        // The ellipse meets the edges' midpoints at the same distance.
        assert!((ellipse.distance((300.0, 100.0)) - ellipse.distance((150.0, 200.0))).abs() < 1e-6);
        // The circle is the same distance at the same pixel radius.
        assert!((circle.distance((250.0, 100.0)) - circle.distance((150.0, 200.0))).abs() < 1e-6);
        for shape in [ellipse, circle, RadialShape::new(size, centre, -1.0)] {
            assert!((shape.distance((0.0, 0.0)) - 1.0).abs() < 1e-6);
            assert!((shape.distance((300.0, 200.0)) - 1.0).abs() < 1e-6);
        }
        // Squarer: the edge's midpoint is nearer the corners' distance.
        let square = RadialShape::new(size, centre, -1.0);
        assert!(square.distance((300.0, 100.0)) > 0.9);
    }

    #[test]
    fn the_offset_moves_the_centre() {
        let field = lens(100.0).field(STORED, (0.5, -0.25)).expect("on");
        assert_eq!(field.gain_at((4500.0, 1500.0)), 1.0);
        assert!(field.gain_at((3000.0, 2000.0)) > 1.0);
    }

    #[test]
    fn a_negative_amount_darkens_and_inverts_a_positive_one() {
        let up = lens(40.0).field(STORED, (0.0, 0.0)).expect("on");
        let down = lens(-40.0).field(STORED, (0.0, 0.0)).expect("on");
        let point = (500.0, 3500.0);
        assert!((up.gain_at(point) * down.gain_at(point) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn the_paint_style_darkens_edges_and_spares_highlights() {
        let frame = [10.0, 20.0, 310.0, 220.0];
        let dark = PostCropVignette {
            amount: -100.0,
            style: VignetteStyle::Paint,
            ..PostCropVignette::OFF
        };
        let field = dark.field(frame).expect("on");
        assert_eq!(field.mask_at((160.0, 120.0)), 0.0);
        assert!(field.mask_at((10.0, 20.0)) > 0.99);
        let grey = [0.5; 3];
        assert_eq!(field.apply_display(grey, (160.0, 120.0)), grey);
        assert!(field.apply_display(grey, (10.0, 20.0))[0] < 0.01);
        // Paint leaves the scene alone.
        assert_eq!(field.apply_exposed(grey, (10.0, 20.0)), grey);
        let spared = PostCropVignette {
            highlights: 100.0,
            ..dark
        }
        .field(frame)
        .expect("on");
        let bright = [0.98; 3];
        assert!(spared.apply_display(bright, (10.0, 20.0))[0] > 0.9);
        assert!(field.apply_display(bright, (10.0, 20.0))[0] < 0.05);
        let light = PostCropVignette {
            amount: 50.0,
            ..dark
        }
        .field(frame)
        .expect("on");
        let lifted = light.apply_display(grey, (10.0, 20.0))[0];
        assert!(lifted > 0.6 && lifted < 1.0, "{lifted}");
    }

    /// The default style is an exposure offset of up to ±2 EV in the
    /// scene, which leaves display values alone.
    #[test]
    fn the_exposure_style_offsets_the_scene_and_protects_white() {
        let frame = [10.0, 20.0, 310.0, 220.0];
        let (centre, corner) = ((160.0, 120.0), (10.0, 20.0));
        let field = |amount, highlights| {
            PostCropVignette {
                amount,
                highlights,
                ..PostCropVignette::OFF
            }
            .field(frame)
            .expect("on")
        };
        assert_eq!(PostCropVignette::OFF.style, VignetteStyle::Exposure);
        let dark = field(-100.0, 0.0);
        let shadow = [0.02, 0.01, 0.005];
        assert_eq!(dark.apply_exposed(shadow, centre), shadow);
        assert_eq!(dark.apply_display([0.5; 3], corner), [0.5; 3]);
        let darkened = dark.apply_exposed(shadow, corner);
        assert!(
            (darkened[0] / shadow[0] - 0.25).abs() < 1e-3,
            "{darkened:?}"
        );
        let half = field(-50.0, 0.0).apply_exposed(shadow, corner);
        assert!((half[0] / shadow[0] - 0.5).abs() < 1e-3, "{half:?}");
        // Highlights spares a bright sky from darkening.
        let sky = [0.9, 0.95, 1.0];
        assert!(field(-100.0, 100.0).apply_exposed(sky, corner)[2] > 0.95);
        // Brightening lifts shadows by up to 2 EV and rolls highlights off
        // below white.
        let light = field(100.0, 0.0);
        let lifted = light.apply_exposed(shadow, corner);
        assert!(lifted[0] / shadow[0] > 3.9, "{lifted:?}");
        let near_white = light.apply_exposed([0.8; 3], corner);
        assert!(near_white[0] > 0.8 && near_white[0] < 1.0, "{near_white:?}");
        assert_eq!(light.apply_exposed([1.5; 3], corner), [1.5; 3]);
    }

    /// Beyond ±100 (#204) each further 100 is another 2 EV: the lens
    /// corners gain ±8 EV at ±400 (#384), the Exposure vignette offsets the
    /// edges by ±4 EV at ±200, and Paint saturates further into the frame.
    #[test]
    fn amounts_beyond_100_go_on_at_the_same_rate() {
        assert_eq!(
            (LensVignetting::AMOUNT_MIN, LensVignetting::AMOUNT_MAX),
            (-400.0, 400.0)
        );
        assert_eq!(
            (PostCropVignette::AMOUNT_MIN, PostCropVignette::AMOUNT_MAX),
            (-200.0, 200.0)
        );
        let corner = (6000.0, 4000.0);
        for (amount, gain) in [
            (400.0, 256.0),
            (300.0, 64.0),
            (200.0, 16.0),
            (150.0, 8.0),
            (-200.0, 1.0 / 16.0),
            (-400.0, 1.0 / 256.0),
        ] {
            let field = lens(amount).field(STORED, (0.0, 0.0)).expect("on");
            assert!(
                (field.gain_at(corner) / gain - 1.0).abs() < 1e-4,
                "{amount}"
            );
            assert_eq!(field.gain_at((3000.0, 2000.0)), 1.0);
        }

        let frame = [10.0, 20.0, 310.0, 220.0];
        let (corner, inner) = ((10.0, 20.0), (60.0, 50.0));
        let vignette = |amount, style| {
            PostCropVignette {
                amount,
                style,
                ..PostCropVignette::OFF
            }
            .field(frame)
            .expect("on")
        };
        let shadow = [0.02, 0.01, 0.005];
        let darkened = vignette(-200.0, VignetteStyle::Exposure).apply_exposed(shadow, corner);
        assert!(
            (darkened[0] / shadow[0] - 1.0 / 16.0).abs() < 1e-4,
            "{darkened:?}"
        );
        let lifted = vignette(200.0, VignetteStyle::Exposure).apply_exposed(shadow, corner);
        assert!(lifted[0] / shadow[0] > 15.0, "{lifted:?}");
        assert!(vignette(200.0, VignetteStyle::Exposure).apply_exposed([0.9; 3], corner)[0] < 1.0);

        let grey = [0.5; 3];
        let mask = vignette(-100.0, VignetteStyle::Paint).mask_at(inner);
        assert!(mask > 0.05 && mask < 0.95, "{mask}");
        for (amount, bound) in [(-200.0, 0.0), (200.0, 1.0)] {
            let at_100 = vignette(amount / 2.0, VignetteStyle::Paint).apply_display(grey, inner);
            let beyond = vignette(amount, VignetteStyle::Paint).apply_display(grey, inner);
            assert!(
                (beyond[0] - bound).abs() < (at_100[0] - bound).abs(),
                "{amount}: {beyond:?} {at_100:?}"
            );
            let full = vignette(amount, VignetteStyle::Paint).apply_display(grey, corner);
            assert!((full[0] - bound).abs() < 0.01, "{amount}: {full:?}");
        }
    }

    #[test]
    fn styles_name_themselves() {
        for style in VignetteStyle::ALL {
            assert_eq!(VignetteStyle::from_name(style.name()), Some(style));
        }
        assert_eq!(VignetteStyle::from_name("overlay"), None);
        assert_eq!(VignetteStyle::default(), VignetteStyle::Exposure);
    }

    #[test]
    fn a_reduced_frame_samples_the_same_vignette() {
        let field = PostCropVignette {
            amount: -60.0,
            ..PostCropVignette::OFF
        }
        .field([0.0, 0.0, 900.0, 600.0])
        .expect("on");
        let small = field.scaled(3.0);
        for point in [(30.0, 40.0), (850.0, 20.0), (450.0, 300.0)] {
            let reduced = (point.0 / 3.0, point.1 / 3.0);
            assert!((field.mask_at(point) - small.mask_at(reduced)).abs() < 1e-5);
        }
    }
}
