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

use image_domain::{BrushStrokes, LocalEdits, LocalMask, LocalMasks, LocalShape, MAX_MASKS};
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

impl MaskShape {
    pub const DEFAULT_FEATHER: f32 = 50.0;
    pub const DEFAULT_ROUNDNESS: f32 = 100.0;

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

    /// The kind's document name: `linear`, `radial` or `brush`.
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Linear { .. } => "linear",
            Self::Radial { .. } => "radial",
            Self::Brush { .. } => "brush",
        }
    }

    /// The kind's default name prefix: "Linear", "Radial" or "Brush".
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Linear { .. } => "Linear",
            Self::Radial { .. } => "Radial",
            Self::Brush { .. } => "Brush",
        }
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

/// One masked local adjustment, an entry of `adjustments.masks`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mask {
    /// Shown only; not in the render key. Omitted while empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(flatten)]
    pub shape: MaskShape,
    /// A hidden mask is skipped by the renderer and the render key.
    /// Written only while `false`.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub visible: bool,
    /// `0..=100` %, scaling every edit. Written only while not 100.
    #[serde(default = "full", skip_serializing_if = "is_full")]
    pub amount: f32,
    /// Swaps inside and outside. Written only while `true`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub invert: bool,
    #[serde(default, skip_serializing_if = "MaskEdits::is_none")]
    pub edits: MaskEdits,
}

impl Mask {
    pub const FULL_AMOUNT: f32 = 100.0;

    /// A visible mask of `shape` at full amount, without edits.
    pub fn new(name: impl Into<String>, shape: MaskShape) -> Self {
        Self {
            name: name.into(),
            shape,
            visible: true,
            amount: Self::FULL_AMOUNT,
            invert: false,
            edits: MaskEdits::default(),
        }
    }

    /// Whether the mask renders anything: visible, with a non-zero amount
    /// and a non-zero edit, and, a brush, painted or inverted. Only these
    /// are in the render key.
    pub fn renders(&self) -> bool {
        let paints = match self.shape {
            MaskShape::Brush { strokes } => self.invert || strokes.paints(),
            MaskShape::Linear { .. } | MaskShape::Radial { .. } => true,
        };
        self.visible && self.amount > 0.0 && !self.edits.is_none() && paints
    }

    /// Every value in range: non-finite values reset to their defaults,
    /// the name cut to [`MAX_MASK_NAME`] characters.
    pub fn sanitized(mut self) -> Self {
        if self.name.chars().count() > MAX_MASK_NAME {
            self.name = self.name.chars().take(MAX_MASK_NAME).collect();
        }
        self.shape = self.shape.sanitized();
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
            invert: self.invert,
            edits: self.edits.local().scaled(self.amount / 100.0),
        })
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
}
