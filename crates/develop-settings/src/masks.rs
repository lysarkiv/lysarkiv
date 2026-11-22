//! Masked local adjustments (#198): the document type of
//! `adjustments.masks` and its controls.
//!
//! A mask is a linear or radial gradient placed in the *as-shot* frame (the
//! stored frame under its EXIF orientation, before the user's quarter turns
//! and flip): points are fractions of that frame's width and height, radii
//! fractions of its long side, so a mask stays on the content through every
//! geometry edit and a pasted sky gradient lands at the top of a
//! portrait-oriented shot too. Each mask carries a few edits that apply in
//! proportion to its weight; [`Mask::local`] resolves one into
//! `image_domain::LocalMask` for the renderer.
//!
//! A mask may also be a luminance or colour range, and may combine further
//! components with its first (step 6): each added, subtracted or
//! intersected in turn ([`MaskComponent`]). A mask of one component is
//! written exactly as before; a combined one as `"kind": "combined"` with
//! its `components`, which older builds refuse rather than misread.

use image_domain::{
    BrushStrokes, LocalEdits, LocalMask, LocalMasks, LocalParts, LocalShape, MAX_MASKS, MAX_PARTS,
};
use serde::{Deserialize, Serialize};

use crate::registry::ControlId;

/// The longest mask name kept, in characters.
pub const MAX_MASK_NAME: usize = 64;

/// How far outside the frame a point may lie, in frame fractions: a
/// gradient's ends may sit beyond the edge (a soft sky that starts above
/// the picture), up to one frame's size away.
pub const MASK_POINT_REACH: f32 = 1.0;

/// The radial radius range, per axis, in fractions of the long side.
pub const MIN_MASK_RADIUS: f32 = 0.002;
pub const MAX_MASK_RADIUS: f32 = 2.0;

/// A point in the as-shot frame, in fractions of its width and height.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MaskPoint {
    pub x: f32,
    pub y: f32,
}

impl MaskPoint {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    fn sanitized(self, fallback: Self) -> Self {
        let clamp = |value: f32, fallback: f32| {
            if value.is_finite() {
                value.clamp(-MASK_POINT_REACH, 1.0 + MASK_POINT_REACH) + 0.0
            } else {
                fallback
            }
        };
        Self {
            x: clamp(self.x, fallback.x),
            y: clamp(self.y, fallback.y),
        }
    }

    const fn pair(self) -> (f32, f32) {
        (self.x, self.y)
    }
}

/// A mask's shape, `kind` in the document.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MaskShape {
    /// The full effect at `start` (and beyond it), none at `end` (and
    /// beyond).
    Linear { start: MaskPoint, end: MaskPoint },
    /// An ellipse about `centre` with `radius` per axis (fractions of the
    /// long side), turned `angle` degrees clockwise; the weight falls over
    /// the outer `feather` percent of the radius; `roundness` 100 is the
    /// ellipse and lower values square it towards a rounded rectangle.
    Radial {
        centre: MaskPoint,
        radius: MaskPoint,
        #[serde(default)]
        angle: f32,
        #[serde(default = "default_feather")]
        feather: f32,
        #[serde(default = "default_roundness")]
        roundness: f32,
    },
    /// Painted strokes (step 5), each `{radius, feather, flow, erase,
    /// points}`: the radius a fraction of the long side, feather and flow
    /// `0..=100`, `erase` written only while true, and the points a flat
    /// `[x, y, …]` list on the 1/65535 grid of the frame's width and
    /// height ([`BrushStroke`]).
    Brush {
        #[serde(default, with = "stroke_list")]
        strokes: BrushStrokes,
    },
    /// A luminance range (step 6): the pixels whose lightness (CIE L*,
    /// `0..=100`) lies in `low..=high`, the edges softened by `feather`
    /// (`0..=100`).
    Luminance {
        #[serde(default = "default_low")]
        low: f32,
        #[serde(default = "default_high")]
        high: f32,
        #[serde(default = "default_range_feather")]
        feather: f32,
    },
    /// A colour range (step 6): the pixels near `hue` (degrees) and
    /// `saturation` (`0..=100`), `range` (`0..=100`) wide, softened by
    /// `feather` (`0..=100`). Brightness does not matter.
    Colour {
        #[serde(default = "default_hue")]
        hue: f32,
        #[serde(default = "default_saturation")]
        saturation: f32,
        #[serde(default = "default_range")]
        range: f32,
        #[serde(default = "default_range_feather")]
        feather: f32,
    },
}

/// `MaskShape::Brush`'s strokes in the document. A stroke being painted
/// is not data: while one is, the list ends with `{"live": [painter,
/// step]}` (so a preview's render key follows it), which loading skips.
mod stroke_list {
    use image_domain::{BrushStroke, BrushStrokes};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize)]
    #[serde(untagged)]
    enum Written {
        Stroke {
            radius: f32,
            feather: f32,
            flow: f32,
            #[serde(skip_serializing_if = "std::ops::Not::not")]
            erase: bool,
            points: Vec<u16>,
        },
        Live {
            live: [u64; 2],
        },
    }

    #[derive(Deserialize)]
    struct Read {
        #[serde(default)]
        live: Option<serde::de::IgnoredAny>,
        #[serde(default = "radius")]
        radius: f32,
        #[serde(default = "feather")]
        feather: f32,
        #[serde(default = "flow")]
        flow: f32,
        #[serde(default)]
        erase: bool,
        #[serde(default)]
        points: Vec<u16>,
    }

    const fn radius() -> f32 {
        BrushStroke::DEFAULT_RADIUS
    }

    const fn feather() -> f32 {
        BrushStroke::DEFAULT_FEATHER
    }

    const fn flow() -> f32 {
        BrushStroke::DEFAULT_FLOW
    }

    pub fn serialize<S: Serializer>(
        strokes: &BrushStrokes,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut written: Vec<Written> = strokes
            .strokes()
            .into_iter()
            .map(|stroke| Written::Stroke {
                radius: stroke.radius,
                feather: stroke.feather,
                flow: stroke.flow,
                erase: stroke.erase,
                points: stroke.points.iter().flatten().copied().collect(),
            })
            .collect();
        if let Some(live) = strokes.live() {
            written.push(Written::Live {
                live: [live.id, live.generation],
            });
        }
        written.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BrushStrokes, D::Error> {
        let read = Vec::<Read>::deserialize(deserializer)?;
        Ok(BrushStrokes::new(
            read.into_iter()
                .filter(|stroke| stroke.live.is_none())
                .map(|stroke| BrushStroke {
                    points: stroke
                        .points
                        .chunks_exact(2)
                        .map(|pair| [pair[0], pair[1]])
                        .collect(),
                    radius: stroke.radius,
                    feather: stroke.feather,
                    flow: stroke.flow,
                    erase: stroke.erase,
                }),
        ))
    }
}

const fn default_feather() -> f32 {
    MaskShape::DEFAULT_FEATHER
}

const fn default_roundness() -> f32 {
    MaskShape::DEFAULT_ROUNDNESS
}

const fn default_low() -> f32 {
    MaskShape::DEFAULT_LOW
}

const fn default_high() -> f32 {
    MaskShape::DEFAULT_HIGH
}

const fn default_range_feather() -> f32 {
    MaskShape::DEFAULT_RANGE_FEATHER
}

const fn default_hue() -> f32 {
    MaskShape::DEFAULT_HUE
}

const fn default_saturation() -> f32 {
    MaskShape::DEFAULT_SATURATION
}

const fn default_range() -> f32 {
    MaskShape::DEFAULT_RANGE
}

impl MaskShape {
    pub const DEFAULT_FEATHER: f32 = 50.0;
    pub const DEFAULT_ROUNDNESS: f32 = 100.0;
    /// A new luminance range: the brighter half, softly.
    pub const DEFAULT_LOW: f32 = 50.0;
    pub const DEFAULT_HIGH: f32 = 100.0;
    pub const DEFAULT_RANGE_FEATHER: f32 = 30.0;
    /// A new colour range: a clear-sky blue, until picked.
    pub const DEFAULT_HUE: f32 = 220.0;
    pub const DEFAULT_SATURATION: f32 = 40.0;
    pub const DEFAULT_RANGE: f32 = 30.0;

    /// A linear gradient from the top of the frame to a third of the way
    /// down: what `develop.mask.add` makes without points.
    pub const LINEAR: Self = Self::Linear {
        start: MaskPoint::new(0.5, 0.0),
        end: MaskPoint::new(0.5, 0.35),
    };

    /// A circle in the middle of the frame, a quarter of the long side
    /// across.
    pub const RADIAL: Self = Self::Radial {
        centre: MaskPoint::new(0.5, 0.5),
        radius: MaskPoint::new(0.125, 0.125),
        angle: 0.0,
        feather: Self::DEFAULT_FEATHER,
        roundness: Self::DEFAULT_ROUNDNESS,
    };

    /// A brush mask without strokes: what `develop.mask.add` makes for
    /// `"brush"`.
    pub const BRUSH: Self = Self::Brush {
        strokes: BrushStrokes::EMPTY,
    };

    /// A luminance range over the brighter half.
    pub const LUMINANCE: Self = Self::Luminance {
        low: Self::DEFAULT_LOW,
        high: Self::DEFAULT_HIGH,
        feather: Self::DEFAULT_RANGE_FEATHER,
    };

    /// A colour range about a clear-sky blue.
    pub const COLOUR: Self = Self::Colour {
        hue: Self::DEFAULT_HUE,
        saturation: Self::DEFAULT_SATURATION,
        range: Self::DEFAULT_RANGE,
        feather: Self::DEFAULT_RANGE_FEATHER,
    };

    /// The shape of a kind's document name, with its defaults.
    pub fn of_kind(kind: &str) -> Option<Self> {
        Some(match kind {
            "linear" => Self::LINEAR,
            "radial" => Self::RADIAL,
            "brush" => Self::BRUSH,
            "luminance" => Self::LUMINANCE,
            "colour" => Self::COLOUR,
            _ => return None,
        })
    }

    /// The kinds' document names, in the order they are offered.
    pub const KINDS: [&'static str; 5] = ["linear", "radial", "brush", "luminance", "colour"];

    /// The kind's document name: `linear`, `radial`, `brush`, `luminance`
    /// or `colour`.
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Linear { .. } => "linear",
            Self::Radial { .. } => "radial",
            Self::Brush { .. } => "brush",
            Self::Luminance { .. } => "luminance",
            Self::Colour { .. } => "colour",
        }
    }

    /// The kind's default name prefix: "Linear", "Radial", "Brush",
    /// "Luminance" or "Colour".
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Linear { .. } => "Linear",
            Self::Radial { .. } => "Radial",
            Self::Brush { .. } => "Brush",
            Self::Luminance { .. } => "Luminance",
            Self::Colour { .. } => "Colour",
        }
    }

    /// Whether the shape is a range, which selects by the pixel's value.
    pub const fn is_range(&self) -> bool {
        matches!(self, Self::Luminance { .. } | Self::Colour { .. })
    }

    /// Whether the shape is a brush.
    pub const fn is_brush(&self) -> bool {
        matches!(self, Self::Brush { .. })
    }

    /// The kinds' single-number parameters, by their document names, with
    /// their ranges: a radial mask's `angle`, `feather` and `roundness`, a
    /// luminance range's `low`, `high` and `feather`, and a colour range's
    /// `hue`, `saturation`, `range` and `feather`.
    pub const NUMBERS: [(&'static str, f32, f32); 8] = [
        ("angle", -180.0, 180.0),
        ("feather", 0.0, 100.0),
        ("roundness", 0.0, 100.0),
        ("low", 0.0, 100.0),
        ("high", 0.0, 100.0),
        ("hue", 0.0, 360.0),
        ("saturation", 0.0, 100.0),
        ("range", 0.0, 100.0),
    ];

    /// The single-number parameter `name` ([`Self::NUMBERS`]), or `None`
    /// when this kind has none of that name.
    pub fn number(&self, name: &str) -> Option<f32> {
        Some(match (*self, name) {
            (Self::Radial { angle, .. }, "angle") => angle,
            (
                Self::Radial { feather, .. }
                | Self::Luminance { feather, .. }
                | Self::Colour { feather, .. },
                "feather",
            ) => feather,
            (Self::Radial { roundness, .. }, "roundness") => roundness,
            (Self::Luminance { low, .. }, "low") => low,
            (Self::Luminance { high, .. }, "high") => high,
            (Self::Colour { hue, .. }, "hue") => hue,
            (Self::Colour { saturation, .. }, "saturation") => saturation,
            (Self::Colour { range, .. }, "range") => range,
            _ => return None,
        })
    }

    /// The shape with the parameter `name` set to `value`, sanitised;
    /// `None` when this kind has none of that name.
    pub fn with_number(mut self, name: &str, value: f32) -> Option<Self> {
        let slot = match (&mut self, name) {
            (Self::Radial { angle, .. }, "angle") => angle,
            (
                Self::Radial { feather, .. }
                | Self::Luminance { feather, .. }
                | Self::Colour { feather, .. },
                "feather",
            ) => feather,
            (Self::Radial { roundness, .. }, "roundness") => roundness,
            (Self::Luminance { low, .. }, "low") => low,
            (Self::Luminance { high, .. }, "high") => high,
            (Self::Colour { hue, .. }, "hue") => hue,
            (Self::Colour { saturation, .. }, "saturation") => saturation,
            (Self::Colour { range, .. }, "range") => range,
            _ => return None,
        };
        *slot = value;
        Some(self.sanitized())
    }

    /// Every value in range; non-finite values reset to the defaults.
    pub fn sanitized(self) -> Self {
        let finite = |value: f32, fallback: f32| {
            if value.is_finite() { value } else { fallback }
        };
        match self {
            Self::Linear { start, end } => {
                let Self::Linear {
                    start: default_start,
                    end: default_end,
                } = Self::LINEAR
                else {
                    unreachable!()
                };
                Self::Linear {
                    start: start.sanitized(default_start),
                    end: end.sanitized(default_end),
                }
            }
            Self::Radial {
                centre,
                radius,
                angle,
                feather,
                roundness,
            } => {
                let radius_of =
                    |value: f32| finite(value, 0.125).clamp(MIN_MASK_RADIUS, MAX_MASK_RADIUS) + 0.0;
                // An angle wraps into -180..=180, as a turn does.
                let angle = finite(angle, 0.0);
                let angle = if (-180.0..=180.0).contains(&angle) {
                    angle
                } else {
                    (angle + 180.0).rem_euclid(360.0) - 180.0
                };
                Self::Radial {
                    centre: centre.sanitized(MaskPoint::new(0.5, 0.5)),
                    radius: MaskPoint::new(radius_of(radius.x), radius_of(radius.y)),
                    angle: angle + 0.0,
                    feather: finite(feather, Self::DEFAULT_FEATHER).clamp(0.0, 100.0) + 0.0,
                    roundness: finite(roundness, Self::DEFAULT_ROUNDNESS).clamp(0.0, 100.0) + 0.0,
                }
            }
            // Strokes are sanitised as they are made.
            Self::Brush { strokes } => Self::Brush { strokes },
            Self::Luminance { low, high, feather } => {
                let percent =
                    |value: f32, fallback: f32| finite(value, fallback).clamp(0.0, 100.0) + 0.0;
                Self::Luminance {
                    low: percent(low, Self::DEFAULT_LOW),
                    high: percent(high, Self::DEFAULT_HIGH),
                    feather: percent(feather, Self::DEFAULT_RANGE_FEATHER),
                }
            }
            Self::Colour {
                hue,
                saturation,
                range,
                feather,
            } => {
                let percent =
                    |value: f32, fallback: f32| finite(value, fallback).clamp(0.0, 100.0) + 0.0;
                let hue = finite(hue, Self::DEFAULT_HUE);
                let hue = if (0.0..360.0).contains(&hue) {
                    hue
                } else {
                    hue.rem_euclid(360.0) % 360.0
                };
                Self::Colour {
                    hue: hue + 0.0,
                    saturation: percent(saturation, Self::DEFAULT_SATURATION),
                    range: percent(range, Self::DEFAULT_RANGE),
                    feather: percent(feather, Self::DEFAULT_RANGE_FEATHER),
                }
            }
        }
    }

    /// The renderer's shape: feather and roundness as fractions.
    pub fn local(self) -> LocalShape {
        match self {
            Self::Linear { start, end } => LocalShape::Linear {
                start: start.pair(),
                end: end.pair(),
            },
            Self::Radial {
                centre,
                radius,
                angle,
                feather,
                roundness,
            } => LocalShape::Radial {
                centre: centre.pair(),
                radius: radius.pair(),
                angle,
                feather: feather / 100.0,
                roundness: roundness / 100.0,
            },
            Self::Brush { strokes } => LocalShape::Brush(strokes),
            Self::Luminance { low, high, feather } => LocalShape::Luminance {
                low,
                high,
                feather: feather / 100.0,
            },
            Self::Colour {
                hue,
                saturation,
                range,
                feather,
            } => LocalShape::Colour {
                hue,
                saturation: saturation / 100.0,
                range: range / 100.0,
                feather: feather / 100.0,
            },
        }
    }

    /// [`Self::local`]'s inverse (the Masks tool draws and edits the
    /// renderer's shapes), in range.
    pub fn from_local(shape: LocalShape) -> Self {
        let point = |(x, y): (f32, f32)| MaskPoint::new(x, y);
        match shape {
            LocalShape::Linear { start, end } => Self::Linear {
                start: point(start),
                end: point(end),
            },
            LocalShape::Radial {
                centre,
                radius,
                angle,
                feather,
                roundness,
            } => Self::Radial {
                centre: point(centre),
                radius: point(radius),
                angle,
                feather: feather * 100.0,
                roundness: roundness * 100.0,
            },
            LocalShape::Brush(strokes) => Self::Brush { strokes },
            LocalShape::Luminance { low, high, feather } => Self::Luminance {
                low,
                high,
                feather: feather * 100.0,
            },
            LocalShape::Colour {
                hue,
                saturation,
                range,
                feather,
            } => Self::Colour {
                hue,
                saturation: saturation * 100.0,
                range: range * 100.0,
                feather: feather * 100.0,
            },
        }
        .sanitized()
    }
}

/// A mask's edits at full weight: Exposure in stops (`-4..=4`), the rest
/// in `-100..=100`. Each is omitted while 0, and `edits` while all are.
/// Temp and Tint (step 3) and Texture and Clarity (step 4) came without a
/// schema bump: absent is 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaskEdits {
    #[serde(skip_serializing_if = "is_zero")]
    pub exposure: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub contrast: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub highlights: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub shadows: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub temperature: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub tint: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub saturation: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub texture: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub clarity: f32,
}

impl MaskEdits {
    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }

    fn local(self) -> LocalEdits {
        LocalEdits {
            exposure: self.exposure,
            contrast: self.contrast,
            highlights: self.highlights,
            shadows: self.shadows,
            saturation: self.saturation,
            temperature: self.temperature,
            tint: self.tint,
            texture: self.texture,
            clarity: self.clarity,
        }
    }
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

fn is_true(value: &bool) -> bool {
    *value
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn is_full(value: &f32) -> bool {
    *value == Mask::FULL_AMOUNT
}

const fn yes() -> bool {
    true
}

const fn full() -> f32 {
    Mask::FULL_AMOUNT
}

/// How a further component combines with the mask so far (step 6),
/// `mode` in the document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaskMode {
    /// Also where the component is: the union.
    #[default]
    Add,
    /// Not where the component is, as a brush's erase.
    Subtract,
    /// Only where the component is too: a range over a gradient.
    Intersect,
}

impl MaskMode {
    pub const ALL: [Self; 3] = [Self::Add, Self::Subtract, Self::Intersect];

    /// The document name: `add`, `subtract` or `intersect`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Subtract => "subtract",
            Self::Intersect => "intersect",
        }
    }

    /// The panel's and undo's word: "Add", "Subtract" or "Intersect".
    pub const fn label(self) -> &'static str {
        match self {
            Self::Add => "Add",
            Self::Subtract => "Subtract",
            Self::Intersect => "Intersect",
        }
    }

    pub fn of_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.name() == name)
    }

    const fn local(self) -> image_domain::MaskMode {
        match self {
            Self::Add => image_domain::MaskMode::Add,
            Self::Subtract => image_domain::MaskMode::Subtract,
            Self::Intersect => image_domain::MaskMode::Intersect,
        }
    }
}

/// A mask's further component (step 6): a shape, brush or range and how
/// it combines with the components before it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaskComponent {
    pub mode: MaskMode,
    pub shape: MaskShape,
}

/// One masked local adjustment, an entry of `adjustments.masks`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "written::Mask", into = "written::Mask")]
pub struct Mask {
    /// Shown only; not in the render key. Omitted while empty.
    pub name: String,
    /// The first component: the whole mask while `components` is empty.
    pub shape: MaskShape,
    /// Further components, each combined with the mask so far in turn
    /// (step 6): at most [`MAX_PARTS`], and one brush in the whole mask.
    pub components: Vec<MaskComponent>,
    /// A hidden mask is skipped by the renderer and the render key.
    /// Written only while `false`.
    pub visible: bool,
    /// `0..=100` %, scaling every edit. Written only while not 100.
    pub amount: f32,
    /// Swaps inside and outside (of the combined mask). Written only while
    /// `true`.
    pub invert: bool,
    pub edits: MaskEdits,
}

/// [`Mask`] as written: one component flattened into the mask, as before
/// step 6, or `"kind": "combined"` and the `components`, the first
/// without a mode.
mod written {
    use serde::{Deserialize, Serialize};

    use super::{
        MaskComponent, MaskEdits, MaskMode, MaskShape, full, is_false, is_full, is_true, yes,
    };

    #[derive(Serialize, Deserialize)]
    pub struct Mask {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        name: String,
        #[serde(flatten)]
        body: Body,
        #[serde(default = "yes", skip_serializing_if = "is_true")]
        visible: bool,
        #[serde(default = "full", skip_serializing_if = "is_full")]
        amount: f32,
        #[serde(default, skip_serializing_if = "is_false")]
        invert: bool,
        #[serde(default, skip_serializing_if = "MaskEdits::is_none")]
        edits: MaskEdits,
    }

    #[derive(Serialize, Deserialize)]
    #[serde(untagged)]
    enum Body {
        Combined {
            kind: Combined,
            components: Vec<Component>,
        },
        Single(MaskShape),
    }

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Combined {
        Combined,
    }

    #[derive(Serialize, Deserialize)]
    struct Component {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<MaskMode>,
        #[serde(flatten)]
        shape: MaskShape,
    }

    impl TryFrom<Mask> for super::Mask {
        type Error = String;

        fn try_from(mask: Mask) -> Result<Self, String> {
            let (shape, components) = match mask.body {
                Body::Single(shape) => (shape, Vec::new()),
                Body::Combined { components, .. } => {
                    let mut components = components.into_iter();
                    let first = components
                        .next()
                        .ok_or("a combined mask needs a component")?;
                    let rest = components
                        .map(|component| MaskComponent {
                            mode: component.mode.unwrap_or_default(),
                            shape: component.shape,
                        })
                        .collect();
                    (first.shape, rest)
                }
            };
            Ok(Self {
                name: mask.name,
                shape,
                components,
                visible: mask.visible,
                amount: mask.amount,
                invert: mask.invert,
                edits: mask.edits,
            })
        }
    }

    impl From<super::Mask> for Mask {
        fn from(mask: super::Mask) -> Self {
            let body = if mask.components.is_empty() {
                Body::Single(mask.shape)
            } else {
                Body::Combined {
                    kind: Combined::Combined,
                    components: std::iter::once(Component {
                        mode: None,
                        shape: mask.shape,
                    })
                    .chain(mask.components.into_iter().map(|component| Component {
                        mode: Some(component.mode),
                        shape: component.shape,
                    }))
                    .collect(),
                }
            };
            Self {
                name: mask.name,
                body,
                visible: mask.visible,
                amount: mask.amount,
                invert: mask.invert,
                edits: mask.edits,
            }
        }
    }
}

impl Mask {
    pub const FULL_AMOUNT: f32 = 100.0;

    /// A visible mask of `shape` at full amount, without edits.
    pub fn new(name: impl Into<String>, shape: MaskShape) -> Self {
        Self {
            name: name.into(),
            shape,
            components: Vec::new(),
            visible: true,
            amount: Self::FULL_AMOUNT,
            invert: false,
            edits: MaskEdits::default(),
        }
    }

    /// Whether the mask renders anything: visible, with a non-zero amount
    /// and a non-zero edit, and, a lone brush, painted or inverted. Only
    /// these are in the render key.
    pub fn renders(&self) -> bool {
        let paints = match self.shape {
            MaskShape::Brush { strokes } if self.components.is_empty() => {
                self.invert || strokes.paints()
            }
            _ => true,
        };
        self.visible && self.amount > 0.0 && !self.edits.is_none() && paints
    }

    /// Whether the mask combines several components.
    pub fn is_combined(&self) -> bool {
        !self.components.is_empty()
    }

    /// The `index`th component's shape: 0 the first, then
    /// [`Self::components`].
    pub fn component(&self, index: usize) -> Option<MaskShape> {
        match index {
            0 => Some(self.shape),
            _ => self
                .components
                .get(index - 1)
                .map(|component| component.shape),
        }
    }

    /// Stores the `index`th component's shape; false out of range.
    pub fn set_component(&mut self, index: usize, shape: MaskShape) -> bool {
        match index {
            0 => self.shape = shape,
            _ => match self.components.get_mut(index - 1) {
                Some(component) => component.shape = shape,
                None => return false,
            },
        }
        true
    }

    /// The number of components, the first included.
    pub fn component_count(&self) -> usize {
        1 + self.components.len()
    }

    /// Whether some component is a brush.
    pub fn has_brush(&self) -> bool {
        self.shape.is_brush()
            || self
                .components
                .iter()
                .any(|component| component.shape.is_brush())
    }

    /// The brush component's index, if any.
    pub fn brush_component(&self) -> Option<usize> {
        (0..self.component_count())
            .find(|&index| self.component(index).is_some_and(|shape| shape.is_brush()))
    }

    /// The kind as the document names it: the first component's, or
    /// `combined`.
    pub const fn kind(&self) -> &'static str {
        if self.components.is_empty() {
            self.shape.kind()
        } else {
            "combined"
        }
    }

    /// Every value in range: non-finite values reset to their defaults,
    /// the name cut to [`MAX_MASK_NAME`] characters.
    pub fn sanitized(mut self) -> Self {
        if self.name.chars().count() > MAX_MASK_NAME {
            self.name = self.name.chars().take(MAX_MASK_NAME).collect();
        }
        self.shape = self.shape.sanitized();
        // At most MAX_PARTS further components, and one brush (the
        // renderer's raster layers are budgeted one per mask).
        let mut brush = self.shape.is_brush();
        self.components.truncate(MAX_PARTS);
        self.components.retain_mut(|component| {
            component.shape = component.shape.sanitized();
            let second = brush && component.shape.is_brush();
            brush |= component.shape.is_brush();
            !second
        });
        if let Some(amount) = MASK_AMOUNT.clamp(self.amount) {
            self.amount = amount;
        } else {
            self.amount = MASK_AMOUNT.default;
        }
        for control in MASK_EDITS {
            let value = control.get(&self);
            control.store(&mut self, control.clamp(value).unwrap_or(control.default));
        }
        self
    }

    /// The renderer's mask, its edits scaled by Amount; `None` while it
    /// renders nothing.
    pub fn local(&self) -> Option<LocalMask> {
        self.renders().then(|| LocalMask {
            shape: self.shape.local(),
            parts: self.local_parts(),
            invert: self.invert,
            edits: self.edits.local().scaled(self.amount / 100.0),
        })
    }

    /// The renderer's further components (the Masks tool's tint shows
    /// the combined mask).
    pub fn local_parts(&self) -> LocalParts {
        LocalParts::new(
            self.components
                .iter()
                .map(|component| (component.mode.local(), component.shape.local())),
        )
    }

    /// Adds a component combined by `mode`; false when the mask holds
    /// [`MAX_PARTS`] further components already, or a second brush.
    pub fn add_component(&mut self, mode: MaskMode, shape: MaskShape) -> bool {
        if self.components.len() >= MAX_PARTS || (shape.is_brush() && self.has_brush()) {
            return false;
        }
        self.components.push(MaskComponent { mode, shape });
        true
    }

    /// Removes the `index`th component; the next one becomes the first
    /// when it is 0. False out of range or for a mask's only component.
    pub fn remove_component(&mut self, index: usize) -> bool {
        if index >= self.component_count() || self.components.is_empty() {
            return false;
        }
        if index == 0 {
            self.shape = self.components.remove(0).shape;
        } else {
            self.components.remove(index - 1);
        }
        true
    }

    /// How the `index`th component combines: `None` for the first, which
    /// starts the mask, and out of range.
    pub fn component_mode(&self, index: usize) -> Option<MaskMode> {
        index
            .checked_sub(1)
            .and_then(|index| self.components.get(index))
            .map(|component| component.mode)
    }
}

/// The renderer's masks of a list: those that render, the first
/// [`MAX_MASKS`].
pub fn local_masks(masks: &[Mask]) -> LocalMasks {
    LocalMasks::new(masks.iter().filter_map(Mask::local))
}

/// Loaded masks in range ([`Mask::sanitized`]), the first [`MAX_MASKS`].
pub(crate) fn sanitized_masks(masks: &[Mask]) -> Vec<Mask> {
    masks
        .iter()
        .take(MAX_MASKS)
        .cloned()
        .map(Mask::sanitized)
        .collect()
}

/// The masks as the render key sees them: those that render, nameless.
pub(crate) fn rendered_masks(masks: &[Mask]) -> Vec<Mask> {
    masks
        .iter()
        .filter(|mask| mask.renders())
        .map(|mask| Mask {
            name: String::new(),
            ..mask.clone()
        })
        .collect()
}

/// One numeric mask control (#198), the per-mask counterpart of
/// [`crate::ControlSpec`]: its stable id, label, range, step and display
/// precision, read from and written to a [`Mask`].
#[derive(Debug)]
pub struct MaskControlSpec {
    pub id: ControlId,
    pub label: &'static str,
    pub minimum: f32,
    pub maximum: f32,
    pub default: f32,
    pub step: f32,
    pub precision: u8,
    pub unit: &'static str,
    getter: fn(&Mask) -> f32,
    setter: fn(&mut Mask, f32),
}

impl MaskControlSpec {
    pub fn get(&self, mask: &Mask) -> f32 {
        (self.getter)(mask)
    }

    /// Clamps a finite value into range; `None` for a non-finite one.
    pub fn clamp(&self, value: f32) -> Option<f32> {
        value
            .is_finite()
            .then(|| value.clamp(self.minimum, self.maximum) + 0.0)
    }

    /// Clamps and rounds an interactive value to [`Self::precision`].
    pub fn normalize(&self, value: f32) -> Option<f32> {
        let clamped = self.clamp(value)?;
        let scale = 10_f64.powi(i32::from(self.precision));
        self.clamp(((f64::from(clamped) * scale).round() / scale) as f32)
    }

    /// Stores a value as it is (callers normalise or clamp first).
    pub fn store(&self, mask: &mut Mask, value: f32) {
        (self.setter)(mask, value);
    }

    /// Formats a value for display, with an explicit sign for signed
    /// ranges.
    pub fn format(&self, value: f32) -> String {
        let value = self.clamp(value).unwrap_or(self.default);
        let precision = usize::from(self.precision);
        let sign = if self.minimum < 0.0 && value > 0.0 {
            "+"
        } else {
            ""
        };
        let text = format!("{sign}{value:.precision$}{}", self.unit);
        // Rounding can turn a tiny negative into "-0.00"; show it unsigned.
        let negative_zero = format!("-{:.precision$}", 0.0);
        match text.strip_prefix(&negative_zero) {
            Some(rest) => format!("{:.precision$}{rest}", 0.0),
            None => text,
        }
    }
}

/// A mask's Amount (`mask.amount`).
pub static MASK_AMOUNT: MaskControlSpec = MaskControlSpec {
    id: ControlId::MASK_AMOUNT,
    label: "Amount",
    minimum: 0.0,
    maximum: 100.0,
    default: Mask::FULL_AMOUNT,
    step: 5.0,
    precision: 0,
    unit: " %",
    getter: |mask| mask.amount,
    setter: |mask, value| mask.amount = value,
};

/// A mask's tone or colour edit: `-100..=100` in whole steps, neutral 0.
macro_rules! mask_edit {
    ($id:expr, $label:literal, $field:ident) => {
        MaskControlSpec {
            id: $id,
            label: $label,
            minimum: image_domain::ToneAdjustments::MIN,
            maximum: image_domain::ToneAdjustments::MAX,
            default: 0.0,
            step: 5.0,
            precision: 0,
            unit: "",
            getter: |mask| mask.edits.$field,
            setter: |mask, value| mask.edits.$field = value,
        }
    };
}

/// A mask's edits, in the panel's order (#198): Exposure, Contrast,
/// Highlights, Shadows, Temp, Tint, Saturation, Texture and Clarity. Ids
/// are never renamed or reused.
pub static MASK_EDITS: &[MaskControlSpec] = &[
    MaskControlSpec {
        id: ControlId::MASK_EXPOSURE,
        label: "Exposure",
        minimum: -image_domain::LOCAL_EXPOSURE_MAX,
        maximum: image_domain::LOCAL_EXPOSURE_MAX,
        default: 0.0,
        step: 0.1,
        precision: 2,
        unit: " EV",
        getter: |mask| mask.edits.exposure,
        setter: |mask, value| mask.edits.exposure = value,
    },
    mask_edit!(ControlId::MASK_CONTRAST, "Contrast", contrast),
    mask_edit!(ControlId::MASK_HIGHLIGHTS, "Highlights", highlights),
    mask_edit!(ControlId::MASK_SHADOWS, "Shadows", shadows),
    mask_edit!(ControlId::MASK_TEMPERATURE, "Temp", temperature),
    mask_edit!(ControlId::MASK_TINT, "Tint", tint),
    mask_edit!(ControlId::MASK_SATURATION, "Saturation", saturation),
    mask_edit!(ControlId::MASK_TEXTURE, "Texture", texture),
    mask_edit!(ControlId::MASK_CLARITY, "Clarity", clarity),
];

/// Looks up a mask control (Amount or an edit) by its stable id.
pub fn mask_control(id: &str) -> Option<&'static MaskControlSpec> {
    std::iter::once(&MASK_AMOUNT)
        .chain(MASK_EDITS)
        .find(|control| control.id.as_str() == id)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn sky() -> Mask {
        Mask {
            edits: MaskEdits {
                exposure: -0.7,
                highlights: -40.0,
                ..MaskEdits::default()
            },
            ..Mask::new(
                "Sky",
                MaskShape::Linear {
                    start: MaskPoint::new(0.5, 0.1),
                    end: MaskPoint::new(0.5, 0.42),
                },
            )
        }
    }

    #[test]
    fn a_mask_writes_only_what_differs_from_the_defaults() {
        let json = serde_json::to_string(&sky()).expect("json");
        assert_eq!(
            json,
            r#"{"name":"Sky","kind":"linear","start":{"x":0.5,"y":0.1},"end":{"x":0.5,"y":0.42},"edits":{"exposure":-0.7,"highlights":-40.0}}"#
        );
        let face = Mask {
            amount: 80.0,
            invert: true,
            visible: false,
            ..Mask::new("", MaskShape::RADIAL)
        };
        let json = serde_json::to_string(&face).expect("json");
        assert_eq!(
            json,
            r#"{"kind":"radial","centre":{"x":0.5,"y":0.5},"radius":{"x":0.125,"y":0.125},"angle":0.0,"feather":50.0,"roundness":100.0,"visible":false,"amount":80.0,"invert":true}"#
        );
        for mask in [sky(), face] {
            let json = serde_json::to_string(&mask).expect("json");
            assert_eq!(serde_json::from_str::<Mask>(&json).expect("mask"), mask);
        }
    }

    #[test]
    fn loading_fills_defaults_and_rejects_an_unknown_kind() {
        let mask: Mask = serde_json::from_str(
            r#"{"kind":"radial","centre":{"x":0.2,"y":0.3},"radius":{"x":0.1,"y":0.2}}"#,
        )
        .expect("mask");
        assert_eq!(
            mask.shape,
            MaskShape::Radial {
                centre: MaskPoint::new(0.2, 0.3),
                radius: MaskPoint::new(0.1, 0.2),
                angle: 0.0,
                feather: 50.0,
                roundness: 100.0,
            }
        );
        assert!(mask.visible && mask.amount == 100.0 && !mask.invert);
        assert!(serde_json::from_str::<Mask>(r#"{"kind":"lasso"}"#).is_err());
        assert!(serde_json::from_str::<Mask>(r#"{"name":"x"}"#).is_err());
    }

    /// Temp and Tint (#198 step 3) need no schema bump: a mask without
    /// them writes exactly what step 1 wrote, one with them writes them
    /// beside the other edits, and step 1's masks load as Temp and Tint 0.
    #[test]
    fn temp_and_tint_are_written_only_while_set() {
        let step_1 = r#"{"name":"Sky","kind":"linear","start":{"x":0.5,"y":0.1},"end":{"x":0.5,"y":0.42},"edits":{"exposure":-0.7,"highlights":-40.0}}"#;
        let loaded: Mask = serde_json::from_str(step_1).expect("mask");
        assert_eq!(loaded, sky());
        assert_eq!((loaded.edits.temperature, loaded.edits.tint), (0.0, 0.0));
        let warm = Mask {
            edits: MaskEdits {
                temperature: 35.0,
                tint: -10.0,
                ..sky().edits
            },
            ..sky()
        };
        let json = serde_json::to_string(&warm).expect("json");
        assert_eq!(
            json,
            r#"{"name":"Sky","kind":"linear","start":{"x":0.5,"y":0.1},"end":{"x":0.5,"y":0.42},"edits":{"exposure":-0.7,"highlights":-40.0,"temperature":35.0,"tint":-10.0}}"#
        );
        assert_eq!(serde_json::from_str::<Mask>(&json).expect("mask"), warm);
        // A Temp-only mask renders, scaled by Amount like the rest.
        let only = Mask {
            amount: 50.0,
            edits: MaskEdits {
                tint: 60.0,
                ..MaskEdits::default()
            },
            ..sky()
        };
        assert!(only.renders());
        let local = only.local().expect("renders");
        assert_eq!((local.edits.temperature, local.edits.tint), (0.0, 30.0));
        let clamped = Mask {
            edits: MaskEdits {
                temperature: -400.0,
                tint: f32::NAN,
                ..MaskEdits::default()
            },
            ..sky()
        }
        .sanitized();
        assert_eq!(
            (clamped.edits.temperature, clamped.edits.tint),
            (-100.0, 0.0)
        );
        assert_eq!(
            mask_control("mask.temperature").map(|control| control.label),
            Some("Temp")
        );
        assert_eq!(
            mask_control("mask.tint").map(|control| (control.minimum, control.maximum)),
            Some((-100.0, 100.0))
        );
    }

    /// Texture and Clarity (#198 step 4) need no schema bump either: a
    /// mask without them writes exactly what step 3 wrote.
    #[test]
    fn texture_and_clarity_are_written_only_while_set() {
        let step_3 = serde_json::to_string(&sky()).expect("json");
        let loaded: Mask = serde_json::from_str(&step_3).expect("mask");
        assert_eq!((loaded.edits.texture, loaded.edits.clarity), (0.0, 0.0));
        let smooth = Mask {
            amount: 50.0,
            edits: MaskEdits {
                texture: -60.0,
                clarity: 20.0,
                ..MaskEdits::default()
            },
            ..sky()
        };
        let json = serde_json::to_string(&smooth).expect("json");
        assert_eq!(
            json,
            r#"{"name":"Sky","kind":"linear","start":{"x":0.5,"y":0.1},"end":{"x":0.5,"y":0.42},"amount":50.0,"edits":{"texture":-60.0,"clarity":20.0}}"#
        );
        assert_eq!(serde_json::from_str::<Mask>(&json).expect("mask"), smooth);
        assert!(smooth.renders());
        let local = smooth.local().expect("renders");
        assert_eq!((local.edits.texture, local.edits.clarity), (-30.0, 10.0));
        assert!(!local.edits.changes_final() && local.edits.changes_detail());
        let clamped = Mask {
            edits: MaskEdits {
                texture: 400.0,
                clarity: f32::NAN,
                ..MaskEdits::default()
            },
            ..sky()
        }
        .sanitized();
        assert_eq!((clamped.edits.texture, clamped.edits.clarity), (100.0, 0.0));
        let labels: Vec<_> = ["mask.texture", "mask.clarity"]
            .iter()
            .map(|id| mask_control(id).map(|control| control.label))
            .collect();
        assert_eq!(labels, [Some("Texture"), Some("Clarity")]);
    }

    #[test]
    fn sanitising_clamps_resets_and_cuts_the_name() {
        let mask = Mask {
            name: "n".repeat(100),
            shape: MaskShape::Radial {
                centre: MaskPoint::new(f32::NAN, 9.0),
                radius: MaskPoint::new(0.0, 5.0),
                angle: 270.0,
                feather: 140.0,
                roundness: -3.0,
            },
            components: Vec::new(),
            visible: true,
            amount: 300.0,
            invert: false,
            edits: MaskEdits {
                exposure: 9.0,
                contrast: -300.0,
                saturation: f32::INFINITY,
                ..MaskEdits::default()
            },
        }
        .sanitized();
        assert_eq!(mask.name.chars().count(), MAX_MASK_NAME);
        assert_eq!(
            mask.shape,
            MaskShape::Radial {
                centre: MaskPoint::new(0.5, 2.0),
                radius: MaskPoint::new(MIN_MASK_RADIUS, MAX_MASK_RADIUS),
                angle: -90.0,
                feather: 100.0,
                roundness: 0.0,
            }
        );
        assert_eq!(mask.amount, 100.0);
        assert_eq!(mask.edits.exposure, 4.0);
        assert_eq!(mask.edits.contrast, -100.0);
        assert_eq!(mask.edits.saturation, 0.0);
    }

    #[test]
    fn only_visible_masks_with_an_edit_render_scaled_by_amount() {
        assert!(Mask::new("", MaskShape::LINEAR).local().is_none());
        let hidden = Mask {
            visible: false,
            ..sky()
        };
        assert!(hidden.local().is_none());
        let none = Mask {
            amount: 0.0,
            ..sky()
        };
        assert!(none.local().is_none());
        let half = Mask {
            amount: 50.0,
            ..sky()
        };
        let local = half.local().expect("renders");
        assert!((local.edits.exposure + 0.35).abs() < 1e-6);
        assert_eq!(local.edits.highlights, -20.0);
        assert_eq!(local_masks(&[hidden, half.clone(), none]).len(), 1);
    }

    #[test]
    fn controls_are_found_by_id() {
        assert_eq!(
            mask_control("mask.exposure").map(|control| control.label),
            Some("Exposure")
        );
        assert_eq!(
            mask_control("mask.amount").map(|control| control.unit),
            Some(" %")
        );
        assert!(mask_control("light.exposure").is_none());
        assert_eq!(MASK_EDITS[0].format(-0.7), "-0.70 EV");
        assert_eq!(MASK_EDITS[1].format(25.0), "+25");
    }

    /// A combined mask (step 6): a sky gradient only where bright, less
    /// the blue, and a radial added.
    pub(crate) fn combined() -> Mask {
        Mask {
            components: vec![
                MaskComponent {
                    mode: MaskMode::Intersect,
                    shape: MaskShape::Luminance {
                        low: 55.0,
                        high: 95.0,
                        feather: 20.0,
                    },
                },
                MaskComponent {
                    mode: MaskMode::Subtract,
                    shape: MaskShape::Colour {
                        hue: 215.0,
                        saturation: 35.0,
                        range: 25.0,
                        feather: 40.0,
                    },
                },
                MaskComponent {
                    mode: MaskMode::Add,
                    shape: MaskShape::RADIAL,
                },
            ],
            amount: 80.0,
            invert: true,
            edits: MaskEdits {
                exposure: -0.3,
                contrast: 6.0,
                highlights: -20.0,
                shadows: 4.0,
                temperature: -10.0,
                tint: 3.0,
                saturation: 7.0,
                texture: -6.0,
                clarity: 12.0,
            },
            ..Mask::new("Bright sky", MaskShape::LINEAR)
        }
    }

    #[test]
    fn a_single_component_mask_is_written_as_before() {
        let json = serde_json::to_string(&sky()).expect("written");
        assert!(
            json.starts_with(r#"{"name":"Sky","kind":"linear","start":"#),
            "{json}"
        );
        assert!(!json.contains("components"));
        let alone = Mask::new("Bright", MaskShape::LUMINANCE);
        let json = serde_json::to_string(&alone).expect("written");
        assert_eq!(
            json,
            r#"{"name":"Bright","kind":"luminance","low":50.0,"high":100.0,"feather":30.0}"#
        );
        assert_eq!(serde_json::from_str::<Mask>(&json).expect("read"), alone);
    }

    #[test]
    fn a_combined_mask_round_trips_with_its_modes() {
        let mask = combined();
        let json = serde_json::to_value(&mask).expect("written");
        assert_eq!(json["kind"], "combined");
        let components = json["components"].as_array().expect("components");
        assert_eq!(components.len(), 4);
        assert_eq!(components[0]["kind"], "linear");
        assert!(components[0].get("mode").is_none());
        assert_eq!(components[1]["mode"], "intersect");
        assert_eq!(components[1]["kind"], "luminance");
        assert_eq!(components[2]["mode"], "subtract");
        assert_eq!(components[2]["kind"], "colour");
        assert_eq!(components[3]["mode"], "add");
        assert!(json.get("start").is_none(), "nothing flattened: {json}");
        let read: Mask = serde_json::from_value(json).expect("read");
        assert_eq!(read, mask);
        assert_eq!(read.kind(), "combined");
        assert_eq!(read.component_count(), 4);
        // A mode missing on a further component is add; one combined
        // component is a single mask.
        let read: Mask = serde_json::from_str(
            r#"{"kind":"combined","components":[{"kind":"radial","centre":{"x":0.5,"y":0.5},"radius":{"x":0.1,"y":0.1}},{"kind":"luminance"}]}"#,
        )
        .expect("read");
        assert_eq!(read.components[0].mode, MaskMode::Add);
        assert_eq!(read.components[0].shape, MaskShape::LUMINANCE);
        let read: Mask = serde_json::from_str(
            r#"{"kind":"combined","components":[{"kind":"luminance","low":20}]}"#,
        )
        .expect("read");
        assert!(!read.is_combined());
        assert_eq!(
            serde_json::to_value(&read).expect("written")["kind"],
            "luminance"
        );
        // Malformed: no components, a nested combination, an unknown mode.
        for bad in [
            r#"{"kind":"combined","components":[]}"#,
            r#"{"kind":"combined"}"#,
            r#"{"kind":"combined","components":[{"kind":"combined","components":[{"kind":"brush"}]}]}"#,
            r#"{"kind":"combined","components":[{"kind":"brush"},{"kind":"linear","mode":"xor"}]}"#,
            r#"{"kind":"hexagon"}"#,
        ] {
            assert!(serde_json::from_str::<Mask>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn ranges_sanitise_into_range_and_reach_the_renderer_as_fractions() {
        let luminance = MaskShape::Luminance {
            low: -5.0,
            high: 140.0,
            feather: f32::NAN,
        }
        .sanitized();
        assert_eq!(
            luminance,
            MaskShape::Luminance {
                low: 0.0,
                high: 100.0,
                feather: MaskShape::DEFAULT_RANGE_FEATHER,
            }
        );
        let colour = MaskShape::Colour {
            hue: -30.0,
            saturation: 150.0,
            range: 40.0,
            feather: 10.0,
        }
        .sanitized();
        assert_eq!(
            colour,
            MaskShape::Colour {
                hue: 330.0,
                saturation: 100.0,
                range: 40.0,
                feather: 10.0,
            }
        );
        assert_eq!(
            colour.local(),
            LocalShape::Colour {
                hue: 330.0,
                saturation: 1.0,
                range: 0.4,
                feather: 0.1,
            }
        );
        let quarter = MaskShape::Luminance {
            low: 10.0,
            high: 90.0,
            feather: 25.0,
        };
        for shape in [quarter, colour] {
            assert_eq!(MaskShape::from_local(shape.local()), shape);
        }
        for shape in [luminance, colour, MaskShape::LUMINANCE, MaskShape::COLOUR] {
            assert_eq!(
                MaskShape::of_kind(shape.kind()).map(|s| s.kind()),
                Some(shape.kind())
            );
        }
    }

    #[test]
    fn components_are_capped_with_one_brush_and_reach_the_renderer() {
        let mut mask = combined();
        mask.components.extend([
            MaskComponent {
                mode: MaskMode::Add,
                shape: strokes(),
            },
            MaskComponent {
                mode: MaskMode::Add,
                shape: MaskShape::LINEAR,
            },
        ]);
        let mask = mask.sanitized();
        assert_eq!(mask.components.len(), MAX_PARTS);
        assert_eq!(mask.brush_component(), Some(4));
        let two = Mask {
            components: vec![
                MaskComponent {
                    mode: MaskMode::Add,
                    shape: strokes(),
                },
                MaskComponent {
                    mode: MaskMode::Intersect,
                    shape: MaskShape::LUMINANCE,
                },
            ],
            ..Mask::new("Two", strokes())
        }
        .sanitized();
        assert_eq!(two.component_count(), 2, "the second brush is dropped");
        let local = combined().local().expect("renders");
        assert_eq!(local.parts.len(), 3);
        assert_eq!(
            local.parts.as_slice()[0],
            (
                image_domain::MaskMode::Intersect,
                LocalShape::Luminance {
                    low: 55.0,
                    high: 95.0,
                    feather: 0.2,
                }
            )
        );
        // An empty brush combined with a range still renders.
        let unpainted = Mask {
            components: vec![MaskComponent {
                mode: MaskMode::Add,
                shape: MaskShape::LUMINANCE,
            }],
            edits: MaskEdits {
                exposure: 1.0,
                ..MaskEdits::default()
            },
            ..Mask::new("Brush", MaskShape::BRUSH)
        };
        assert!(unpainted.renders());
        assert!(
            !Mask {
                components: Vec::new(),
                ..unpainted
            }
            .renders()
        );
    }

    /// A brush mask's shape: a stroke of three points and an erasing dab.
    pub(crate) fn strokes() -> MaskShape {
        use image_domain::BrushStroke;
        MaskShape::Brush {
            strokes: BrushStrokes::new([
                BrushStroke {
                    points: vec![
                        BrushStroke::grid(0.25, 0.5),
                        BrushStroke::grid(0.5, 0.55),
                        BrushStroke::grid(0.75, 0.5),
                    ],
                    radius: 0.04,
                    feather: 30.0,
                    flow: 80.0,
                    erase: false,
                },
                BrushStroke {
                    points: vec![BrushStroke::grid(0.5, 0.55)],
                    radius: 0.02,
                    feather: 50.0,
                    flow: 100.0,
                    erase: true,
                },
            ]),
        }
    }

    /// Brush strokes (#198 step 5) need no schema bump: they are written
    /// as a list beside the kind, a stroke being painted is not written as
    /// data, and a brush without strokes loads as an empty one.
    #[test]
    fn brush_strokes_are_written_as_a_list_and_a_live_stroke_is_not_data() {
        let brush = Mask::new("Brush 1", strokes());
        let json = serde_json::to_string(&brush).expect("json");
        assert_eq!(
            json,
            r#"{"name":"Brush 1","kind":"brush","strokes":[{"radius":0.04,"feather":30.0,"flow":80.0,"points":[16384,32768,32768,36044,49151,32768]},{"radius":0.02,"feather":50.0,"flow":100.0,"erase":true,"points":[32768,36044]}]}"#
        );
        assert_eq!(serde_json::from_str::<Mask>(&json).expect("mask"), brush);
        let empty: Mask = serde_json::from_str(r#"{"kind":"brush"}"#).expect("mask");
        assert_eq!(empty.shape, MaskShape::BRUSH);
        // Loading sanitises: a radius past the range is clamped, an odd
        // last coordinate dropped.
        let loaded: Mask = serde_json::from_str(
            r#"{"kind":"brush","strokes":[{"radius":9.0,"points":[100,200,300]}]}"#,
        )
        .expect("mask");
        let MaskShape::Brush { strokes: clamped } = loaded.shape else {
            panic!("a brush");
        };
        let read = clamped.strokes();
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].points, vec![[100, 200]]);
        assert_eq!(read[0].radius, image_domain::MAX_BRUSH_RADIUS);

        // A live stroke changes the written form (so a preview's key
        // follows it) and is skipped on loading.
        let MaskShape::Brush { strokes: committed } = strokes() else {
            unreachable!()
        };
        let mut painter = image_domain::BrushPainter::new(
            committed,
            (6000.0, 4000.0),
            image_domain::BrushStroke {
                points: Vec::new(),
                radius: 0.05,
                feather: 50.0,
                flow: 100.0,
                erase: false,
            },
        );
        let live = painter.paint((0.2, 0.2)).expect("a dab");
        let painting = Mask::new("Brush 1", MaskShape::Brush { strokes: live });
        let written = serde_json::to_string(&painting).expect("json");
        assert!(written.contains(r#"{"live":["#), "{written}");
        assert_ne!(written, json);
        assert_eq!(serde_json::from_str::<Mask>(&written).expect("mask"), brush);
    }

    #[test]
    fn a_shape_survives_the_renderer_s_form() {
        let radial = MaskShape::Radial {
            centre: MaskPoint::new(0.3, 0.6),
            radius: MaskPoint::new(0.2, 0.1),
            angle: -30.0,
            feather: 70.0,
            roundness: 40.0,
        };
        for shape in [MaskShape::LINEAR, MaskShape::RADIAL, radial, strokes()] {
            assert_eq!(MaskShape::from_local(shape.local()), shape);
        }
    }

    #[test]
    fn numbers_are_read_and_set_by_name_per_kind() {
        assert_eq!(MaskShape::RADIAL.number("feather"), Some(50.0));
        assert_eq!(MaskShape::LUMINANCE.number("feather"), Some(30.0));
        assert_eq!(MaskShape::COLOUR.number("hue"), Some(220.0));
        assert_eq!(MaskShape::LINEAR.number("feather"), None);
        assert_eq!(MaskShape::LUMINANCE.number("hue"), None);
        assert_eq!(MaskShape::BRUSH.number("feather"), None);
        for kind in MaskShape::KINDS {
            let shape = MaskShape::of_kind(kind).expect("kind");
            for (name, minimum, maximum) in MaskShape::NUMBERS {
                let Some(value) = shape.number(name) else {
                    assert_eq!(shape.with_number(name, 1.0), None, "{kind} {name}");
                    continue;
                };
                assert!((minimum..=maximum).contains(&value), "{kind} {name}");
                let high = shape.with_number(name, maximum + 50.0).expect("set");
                assert!(
                    high.number(name).is_some_and(|v| v <= maximum),
                    "{kind} {name}"
                );
            }
        }
        let set = MaskShape::LUMINANCE.with_number("low", 20.0).expect("low");
        assert_eq!(
            set,
            MaskShape::Luminance {
                low: 20.0,
                high: 100.0,
                feather: 30.0
            }
        );
        // A hue wraps.
        let hue = MaskShape::COLOUR.with_number("hue", 370.0).expect("hue");
        assert_eq!(hue.number("hue"), Some(10.0));
    }

    #[test]
    fn components_are_added_capped_and_removed() {
        let mut mask = Mask::new("Sky", MaskShape::LINEAR);
        assert!(!mask.remove_component(0));
        assert_eq!(mask.component_count(), 1);
        assert!(mask.add_component(MaskMode::Intersect, MaskShape::LUMINANCE));
        assert!(mask.add_component(MaskMode::Add, MaskShape::BRUSH));
        assert!(
            !mask.add_component(MaskMode::Add, MaskShape::BRUSH),
            "one brush"
        );
        assert!(mask.add_component(MaskMode::Subtract, MaskShape::COLOUR));
        while mask.components.len() < MAX_PARTS {
            assert!(mask.add_component(MaskMode::Add, MaskShape::RADIAL));
        }
        assert!(
            !mask.add_component(MaskMode::Add, MaskShape::RADIAL),
            "capped"
        );
        assert_eq!(mask.component_mode(0), None);
        assert_eq!(mask.component_mode(1), Some(MaskMode::Intersect));
        assert_eq!(mask.kind(), "combined");
        assert_eq!(mask.local_parts().len(), MAX_PARTS);
        // The first goes: the next starts the mask, without its mode.
        assert!(mask.remove_component(0));
        assert_eq!(mask.shape, MaskShape::LUMINANCE);
        assert_eq!(mask.component_mode(1), Some(MaskMode::Add));
        while mask.is_combined() {
            assert!(mask.remove_component(1));
        }
        assert!(!mask.remove_component(0), "a mask keeps one component");
        assert_eq!(mask.kind(), "luminance");
    }
}
