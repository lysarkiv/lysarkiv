//! A photo's own Lightroom develop settings (#319): the preset mapping
//! plus the fields presets skip as per-photo ([`Skip::PerPhoto`]), carried
//! onto Lysarkiv's own tools as a starting point, not as an emulation of
//! Lightroom:
//!
//! - the crop and its angle onto Geometry's crop and straighten, and
//!   Lightroom's orientation onto the quarter turns and flip;
//! - lens profile corrections on or off (Lysarkiv corrects with its own lens
//!   data, not Adobe's profiles);
//! - linear and radial gradient masks, with the local adjustments Lysarkiv's
//!   masks have (#198);
//! - heal and clone spots (#131).
//!
//! Never carried: AI masks (Subject, Sky, People, Objects…), AI Denoise
//! and Lens Blur, by the no-AI rule ([`Skip::NoAi`]). Brush masks and
//! range masks are listed as not carried. Every one is a row of the report.
//!
//! Coordinates. Lightroom writes the crop, masks and spots normalised to
//! the *stored* frame (the sensor's, before any orientation), as Camera
//! Raw's XMP fields are documented. The crop rectangle is rotated by
//! `CropAngle` about its centre: `(CropLeft, CropTop)` is its top-left
//! corner and `(CropRight, CropBottom)` its bottom-right, so its sides
//! follow from the diagonal. Lysarkiv's spots are in the stored frame too; its
//! masks are in the as-shot frame (the stored frame under the file's EXIF
//! orientation) and its crop in the oriented frame.

use develop_settings::{
    Adjustments, CropRect, Geometry, MASK_EDITS, Mask, MaskEdits, MaskMode, MaskPoint, MaskShape,
    Section, SectionSwitch, Spot, SpotMode,
};
use image_domain::{MAX_MASKS, MAX_PARTS, MAX_SPOT_RADIUS, MAX_SPOTS, MIN_SPOT_RADIUS};

use super::{Builder, Conversion, FieldReport, Outcome, Skip};
use crate::fields::{FieldValue, LightroomSettings, format_number};
use crate::lua::{LuaTable, LuaValue};

/// How Lightroom shows a photo, for its geometry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhotoFrame {
    /// The stored (sensor) frame in pixels as Lightroom recorded it
    /// (`fileWidth`, `fileHeight`); `None` when unknown.
    pub stored: Option<(f64, f64)>,
    /// Lightroom's orientation of the image, as an EXIF orientation
    /// `1..=8` (`Adobe_images.orientation`).
    pub lightroom: u8,
    /// The file's own EXIF orientation as Lysarkiv applies it, when known;
    /// `None` takes Lightroom's, so no turn is added.
    pub exif: Option<u8>,
}

impl Default for PhotoFrame {
    fn default() -> Self {
        Self {
            stored: None,
            lightroom: 1,
            exif: None,
        }
    }
}

/// Converts one photo's Lightroom develop `settings` (a catalog's
/// `Adobe_imageDevelopSettings`): every field [`super::convert`] maps,
/// plus its crop, orientation, lens profile switch, masks and spots. The
/// preset holds the photo's whole develop:
/// [`Conversion::photo_adjustments`].
pub fn convert_photo(name: &str, settings: &LightroomSettings, frame: &PhotoFrame) -> Conversion {
    let mut builder = Builder {
        settings,
        controls: Vec::new(),
        parts: Vec::new(),
        source: Adjustments::default(),
        curve_channels: Vec::new(),
        fields: Vec::new(),
    };
    let mut photo = Photo::new(settings, *frame);
    let mut disabled_sections = Vec::new();
    for (field, value) in &settings.fields {
        let switches = photo_switches(field);
        if !switches.is_empty()
            && let Some(on) = value.as_bool()
        {
            let outcome = if on {
                Outcome::Neutral
            } else {
                disabled_sections.extend_from_slice(switches);
                let labels = switches
                    .iter()
                    .map(|switch| switch.label())
                    .collect::<Vec<_>>()
                    .join(" and ");
                Outcome::Mapped {
                    to: format!("{labels} off"),
                }
            };
            builder.fields.push(FieldReport {
                field: field.clone(),
                value: value.to_string(),
                outcome,
            });
            continue;
        }
        if let Some(rows) = photo.field(field, value) {
            builder.fields.extend(rows);
            continue;
        }
        let outcome =
            builder.field_with_switches(field, value, |flag| !photo_switches(flag).is_empty());
        let outcome = photo.adjusted(field, value, outcome);
        builder.fields.push(FieldReport {
            field: field.clone(),
            value: value.to_string(),
            outcome,
        });
    }
    photo.finish(&mut builder);
    let mut conversion = builder.finish(name);
    conversion.disabled_sections = disabled_sections;
    if conversion.preset.name().is_empty() {
        conversion.preset.set_name("Lightroom");
    }
    conversion
}

fn photo_switches(field: &str) -> &'static [SectionSwitch] {
    use SectionSwitch::*;

    match field {
        "EnableCalibration" => &[Calibration],
        // Lightroom's Detail holds sharpening and noise reduction, not
        // this app's Presence.
        "EnableDetail" => &[Sharpening, NoiseReduction],
        "EnableLensCorrections" => &[Lens],
        "EnableEffects" => &[Effects],
        "EnableSplitToning" => &[ColorGrading],
        "EnableToneCurve" => &[ToneCurve],
        "EnableTransform" => &[Transform],
        _ => &[],
    }
}

/// What a photo's skipped `row` is, as one line of an import's "not
/// carried" list: AI masks, brush masks, a missing tool… shared by many
/// photos; `None` when the row is carried or nothing is lost.
pub fn not_carried(row: &FieldReport) -> Option<String> {
    let Outcome::Skipped(skip) = &row.outcome else {
        return None;
    };
    let mask_row = CORRECTION_FIELDS
        .iter()
        .any(|field| row.field.starts_with(field));
    let spot_row = row.field.starts_with("Retouch");
    Some(match skip {
        Skip::NoAi(what) => match *what {
            AI_MASK => "AI masks (never carried: no AI)".to_owned(),
            what => format!("{} (never carried: no AI)", without_article(what)),
        },
        Skip::MissingTool(tool) => format!("{} (not in Lysarkiv yet)", tool.label()),
        Skip::Unsupported(BRUSH_MASK) => "Brush masks (not carried yet)".to_owned(),
        Skip::Unsupported(RANGE_MASK) => "Range masks (not carried yet)".to_owned(),
        Skip::Unsupported(why) if mask_row => format!("Masks: {}", without_article(why)),
        Skip::Unsupported(why) if spot_row => format!("Spots: {}", without_article(why)),
        // The reason names what is lost, so fields that share one
        // (Upright's dozen) give one line.
        Skip::Unsupported(why) if *why != NOT_YET => capitalised(why),
        Skip::PanelOff(panel) => format!("{panel} (turned off in Lightroom)"),
        skip => format!("{}: {skip}", row.field),
    })
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

fn without_article(text: &str) -> &str {
    text.strip_prefix("an ")
        .or_else(|| text.strip_prefix("a "))
        .unwrap_or(text)
}

const AI_MASK: &str = "an AI mask (Subject, Sky, People, Objects…)";
const BRUSH_MASK: &str = "a Lightroom brush mask; paint it again with the Brush";
const NOT_YET: &str = "not carried for a photo yet";
const RANGE_MASK: &str = "a Lightroom range mask; add a Luminance or Colour range here";

/// A quarter-turn orientation: `quarters` clockwise, then mirrored left
/// to right when `flip` (the order of [`Geometry`]'s turns and flip).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Turn {
    quarters: u8,
    flip: bool,
}

impl Turn {
    const NONE: Self = Self {
        quarters: 0,
        flip: false,
    };

    const ALL: [Self; 8] = [
        Self::new(0, false),
        Self::new(1, false),
        Self::new(2, false),
        Self::new(3, false),
        Self::new(0, true),
        Self::new(1, true),
        Self::new(2, true),
        Self::new(3, true),
    ];

    const fn new(quarters: u8, flip: bool) -> Self {
        Self { quarters, flip }
    }

    /// An EXIF orientation (stored → shown); anything else is `1`.
    pub(crate) const fn of_exif(code: u8) -> Self {
        match code {
            2 => Self::new(0, true),
            3 => Self::new(2, false),
            4 => Self::new(2, true),
            5 => Self::new(1, true),
            6 => Self::new(1, false),
            7 => Self::new(3, true),
            8 => Self::new(3, false),
            _ => Self::NONE,
        }
    }

    /// A normalised point of the frame before, in the frame after.
    pub(crate) fn point(self, (mut u, mut v): (f64, f64)) -> (f64, f64) {
        for _ in 0..self.quarters {
            (u, v) = (1.0 - v, u);
        }
        if self.flip {
            u = 1.0 - u;
        }
        (u, v)
    }

    const fn swaps(self) -> bool {
        self.quarters % 2 == 1
    }

    fn size(self, (width, height): (f64, f64)) -> (f64, f64) {
        if self.swaps() {
            (height, width)
        } else {
            (width, height)
        }
    }

    /// A direction's angle (degrees clockwise, mod 180) after the turn.
    fn direction(self, degrees: f64) -> f64 {
        let turned = degrees + 90.0 * f64::from(self.quarters);
        if self.flip { -turned } else { turned }
    }

    /// A rotation's angle (clockwise) after the turn: mirroring reverses
    /// it.
    fn rotation(self, degrees: f64) -> f64 {
        if self.flip { -degrees } else { degrees }
    }

    /// `self`, then `next`.
    fn then(self, next: Self) -> Self {
        let probes = [(0.25, 0.1), (0.7, 0.4)];
        Self::ALL
            .into_iter()
            .find(|candidate| {
                probes.iter().all(|probe| {
                    let (a, b) = (candidate.point(*probe), next.point(self.point(*probe)));
                    (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
                })
            })
            .unwrap_or(Self::NONE)
    }

    fn inverse(self) -> Self {
        Self::ALL
            .into_iter()
            .find(|candidate| self.then(*candidate) == Self::NONE)
            .unwrap_or(Self::NONE)
    }
}

/// The local adjustment fields Lysarkiv's masks carry: Lightroom's field, the
/// mask control, and the factor from Lightroom's stored value (`−1..1`;
/// exposure in quarter stops of the `±4` EV slider).
const LOCAL_FIELDS: &[(&str, &str, f64)] = &[
    ("LocalExposure2012", "exposure", 4.0),
    ("LocalContrast2012", "contrast", 100.0),
    ("LocalHighlights2012", "highlights", 100.0),
    ("LocalShadows2012", "shadows", 100.0),
    ("LocalTemperature", "temperature", 100.0),
    ("LocalTint", "tint", 100.0),
    ("LocalSaturation", "saturation", 100.0),
    ("LocalTexture", "texture", 100.0),
    ("LocalClarity2012", "clarity", 100.0),
];

/// Process 2010's local fields, read when the 2012 one is absent.
const LOCAL_2010: &[(&str, &str)] = &[
    ("LocalExposure", "LocalExposure2012"),
    ("LocalContrast", "LocalContrast2012"),
    ("LocalClarity", "LocalClarity2012"),
];

/// Local fields that are not adjustments, or neutral at these values.
const LOCAL_NEUTRAL: &[(&str, f64)] = &[("LocalCurveRefineSaturation", 100.0)];

/// The process 2012 Basic tone fields: carried onto Lysarkiv's own tone
/// controls, which respond alike but not identically.
const TONE_2012: &[&str] = &[
    "Exposure2012",
    "Contrast2012",
    "Highlights2012",
    "Shadows2012",
    "Whites2012",
    "Blacks2012",
];

const CROP_FIELDS: &[&str] = &[
    "CropLeft",
    "CropTop",
    "CropRight",
    "CropBottom",
    "CropAngle",
];

const CORRECTION_FIELDS: &[&str] = &[
    "MaskGroupBasedCorrections",
    "GradientBasedCorrections",
    "CircularGradientBasedCorrections",
    "PaintBasedCorrections",
];

/// The stored frame's aspect assumed when Lightroom recorded none.
const ASSUMED_FRAME: (f64, f64) = (3.0, 2.0);

struct Photo<'a> {
    settings: &'a LightroomSettings,
    frame: PhotoFrame,
    /// Lightroom's orientation (stored → shown).
    lightroom: Turn,
    /// The file's EXIF orientation (stored → as shot).
    exif: Turn,
    geometry: Geometry,
    geometry_set: bool,
    lens_set: bool,
    masks: Vec<Mask>,
    spots: Vec<Spot>,
}

impl<'a> Photo<'a> {
    fn new(settings: &'a LightroomSettings, frame: PhotoFrame) -> Self {
        let lightroom = Turn::of_exif(frame.lightroom);
        let exif = frame.exif.map_or(lightroom, Turn::of_exif);
        Self {
            settings,
            frame,
            lightroom,
            exif,
            geometry: Geometry::default(),
            geometry_set: false,
            lens_set: false,
            masks: Vec::new(),
            spots: Vec::new(),
        }
    }

    fn number(&self, field: &str) -> Option<f64> {
        self.settings.get(field).and_then(FieldValue::as_number)
    }

    fn stored(&self) -> (f64, f64) {
        self.frame
            .stored
            .filter(|(width, height)| *width > 0.0 && *height > 0.0)
            .unwrap_or(ASSUMED_FRAME)
    }

    /// The rows of a field a photo carries differently from a preset, or
    /// `None` for the preset mapping.
    fn field(&mut self, field: &str, value: &FieldValue) -> Option<Vec<FieldReport>> {
        let row = |outcome: Outcome| {
            vec![FieldReport {
                field: field.to_owned(),
                value: value.to_string(),
                outcome,
            }]
        };
        if CROP_FIELDS.contains(&field) {
            return Some(row(self.crop_field(field)));
        }
        if CORRECTION_FIELDS.contains(&field) {
            return Some(self.corrections(field, value));
        }
        match field {
            "RetouchAreas" | "RetouchInfo" => return Some(self.retouch(field, value)),
            "HasCrop"
            | "CropConstrainToWarp"
            | "CropConstrainToUnitSquare"
            | "CropWidth"
            | "CropHeight"
            | "CropUnit" => {
                return Some(row(Outcome::Ignored("information on the crop")));
            }
            "orientation" | "Orientation" => {
                return Some(row(Outcome::Ignored(
                    "Lightroom's orientation, read from its catalog",
                )));
            }
            "LensProfileEnable" => return Some(row(self.lens_profile(value))),
            "LensBlur" => return Some(row(self.lens_blur(value))),
            "AutoWhiteVersion"
            | "CompatibleVersion"
            | "HealVersion"
            | "GrainSeed"
            | "CropConstrainAspectRatio"
            | "HDRMaxValue" => {
                return Some(row(Outcome::Ignored("information, not a setting")));
            }
            "AutoGrayscaleMix" => {
                return Some(row(Outcome::Ignored(
                    "Lightroom's automatic B&W mix; the mix itself is carried",
                )));
            }
            "CustomTemperature" | "CustomTint" => {
                return Some(row(Outcome::Ignored(
                    "Lightroom's last Custom white balance; Temperature and Tint are carried",
                )));
            }
            "CustomIncrementalTemperature" | "CustomIncrementalTint" => {
                return Some(row(Outcome::Ignored(
                    "Lightroom's last Custom white balance for JPEG and TIFF files",
                )));
            }
            "CurveRefineSaturation" => {
                return Some(row(
                    if value.as_number().is_none_or(|refine| refine == 100.0) {
                        Outcome::Neutral
                    } else {
                        Outcome::Skipped(Skip::Unsupported(
                            "Lightroom's saturation refinement of the tone curve",
                        ))
                    },
                ));
            }
            "ToneCurveRed" | "ToneCurveGreen" | "ToneCurveBlue" => {
                return Some(row(self.channel_curve_2010(field, value)));
            }
            "Preset" => {
                return Some(row(Outcome::Ignored(
                    "the preset Lightroom last applied; its settings are carried",
                )));
            }
            "ToggleStyleAmount" | "ToggleStyleDigest" => {
                return Some(row(Outcome::Ignored("information on Lightroom's Look")));
            }
            _ => {}
        }
        if field.starts_with("ExtendedToneCurvePV2012") {
            return Some(row(if identity_curve(value) {
                Outcome::Neutral
            } else {
                Outcome::Skipped(Skip::Unsupported(
                    "Lightroom's HDR extended tone curve, not carried",
                ))
            }));
        }
        if (field.starts_with("Upright") && field != "UprightPreview")
            && self
                .number("PerspectiveUpright")
                .is_none_or(|upright| upright == 0.0)
        {
            return Some(row(Outcome::Ignored("Upright's settings; Upright is off")));
        }
        if field.starts_with("Enhance") || field.starts_with("Denoise") {
            let neutral = match value {
                FieldValue::Number(number) => *number == 0.0,
                FieldValue::Bool(on) => !on,
                FieldValue::Text(text) => text.trim().is_empty(),
                _ => false,
            };
            return Some(row(if neutral {
                Outcome::Neutral
            } else {
                Outcome::Skipped(Skip::NoAi("AI Denoise and Enhance"))
            }));
        }
        if field.starts_with("LensProfile") || field.starts_with("CustomLensProfile") {
            return Some(row(Outcome::Ignored(
                "Adobe's lens profile; Lysarkiv corrects with its own lens data",
            )));
        }
        None
    }

    /// Process 2010's channel curves: identity, or superseded by process
    /// 2012's.
    fn channel_curve_2010(&self, field: &str, value: &FieldValue) -> Outcome {
        if identity_curve(value) {
            Outcome::Neutral
        } else if self
            .settings
            .has(&field.replace("ToneCurve", "ToneCurvePV2012"))
        {
            Outcome::Ignored("process 2010's curve, superseded by process 2012's")
        } else {
            Outcome::Skipped(Skip::Unsupported(
                "a process 2010 colour channel curve, not carried",
            ))
        }
    }

    /// A preset mapping's outcome as a photo's.
    fn adjusted(&self, field: &str, value: &FieldValue, outcome: Outcome) -> Outcome {
        match outcome {
            // Zero is zero on either scale.
            Outcome::Approximated { to, .. } if value.as_number() == Some(0.0) => {
                Outcome::Mapped { to }
            }
            Outcome::Mapped { to }
                if TONE_2012.contains(&field) && value.as_number().is_some_and(|v| v != 0.0) =>
            {
                Outcome::Approximated {
                    to,
                    note: "Lightroom's process 2012 tone onto Lysarkiv's own: close, not identical"
                        .to_owned(),
                }
            }
            Outcome::Skipped(Skip::PerPhoto | Skip::Unknown)
                if field.starts_with("Perspective") || field.starts_with("Upright") =>
            {
                Outcome::Skipped(Skip::Unsupported(
                    "Lightroom's Upright and Transform; level it with Geometry here",
                ))
            }
            Outcome::Skipped(Skip::PerPhoto) => {
                if field == "AutoLateralCA" {
                    Outcome::Skipped(Skip::Unsupported(
                        "Lightroom's chromatic aberration removal; Lysarkiv has Defringe",
                    ))
                } else {
                    Outcome::Skipped(Skip::Unsupported(NOT_YET))
                }
            }
            Outcome::Ignored("the preset's white balance is not Custom") => {
                Outcome::Ignored("the white balance is not Custom")
            }
            Outcome::Skipped(_) if self.empty_structure(field) => Outcome::Neutral,
            outcome => outcome,
        }
    }

    fn empty_structure(&self, field: &str) -> bool {
        self.settings
            .structure(field)
            .and_then(LuaValue::as_table)
            .is_some_and(|table| table.fields.is_empty())
    }

    fn crop_field(&mut self, field: &str) -> Outcome {
        if self
            .settings
            .get("HasCrop")
            .and_then(FieldValue::as_bool)
            .is_some_and(|on| !on)
        {
            return Outcome::Ignored("Lightroom's crop is off (HasCrop)");
        }
        let crop = self.crop();
        if !self.geometry_set {
            self.geometry.crop = crop.rect;
            self.geometry.straighten_degrees = crop.straighten;
            self.geometry_set = true;
        }
        let neutral = match field {
            "CropAngle" => crop.angle == 0.0,
            _ => crop.rect.is_none(),
        };
        if neutral {
            return Outcome::Neutral;
        }
        let to = if field == "CropAngle" {
            "Geometry ▸ Straighten"
        } else {
            "Geometry ▸ Crop"
        }
        .to_owned();
        match crop.note {
            Some(note) => Outcome::Approximated {
                to,
                note: note.to_owned(),
            },
            None => Outcome::Mapped { to },
        }
    }

    /// Lightroom's crop in Lysarkiv's oriented frame.
    fn crop(&self) -> Crop {
        let left = self.number("CropLeft").unwrap_or(0.0);
        let top = self.number("CropTop").unwrap_or(0.0);
        let right = self.number("CropRight").unwrap_or(1.0);
        let bottom = self.number("CropBottom").unwrap_or(1.0);
        let angle = self.number("CropAngle").unwrap_or(0.0);
        let finite = [left, top, right, bottom, angle]
            .iter()
            .all(|value| value.is_finite());
        if !finite {
            return Crop::default();
        }
        let mut note = None;
        let (width, height) = self.stored();
        if self.frame.stored.is_none() && angle != 0.0 {
            note = Some("Lightroom recorded no frame size; a 3:2 frame is assumed");
        }
        let theta = angle.to_radians();
        let (dx, dy) = ((right - left) * width, (bottom - top) * height);
        let along = dx * theta.cos() + dy * theta.sin();
        let across = -dx * theta.sin() + dy * theta.cos();
        let centre = ((left + right) / 2.0, (top + bottom) / 2.0);
        let turn = self.lightroom;
        let (cx, cy) = turn.point(centre);
        let (oriented_width, oriented_height) = turn.size((width, height));
        let (side_x, side_y) = turn.size((along, across));
        let mut rect = [
            cx,
            cy,
            (side_x / oriented_width).abs(),
            (side_y / oriented_height).abs(),
        ];
        // Kept inside the frame, about the same centre.
        for axis in 0..2 {
            let half = (rect[axis + 2] / 2.0)
                .min(rect[axis])
                .min(1.0 - rect[axis])
                .max(0.0);
            if half * 2.0 < rect[axis + 2] - 1e-4 {
                note = Some("kept inside the frame");
            }
            rect[axis + 2] = half * 2.0;
        }
        let mut straighten = turn.rotation(-angle);
        if straighten.abs() > f64::from(Geometry::MAX_STRAIGHTEN) {
            straighten = straighten.clamp(
                -f64::from(Geometry::MAX_STRAIGHTEN),
                f64::from(Geometry::MAX_STRAIGHTEN),
            );
            note = Some("Lysarkiv straightens up to 45°");
        }
        let crop = CropRect::new(
            (rect[0] - rect[2] / 2.0) as f32,
            (rect[1] - rect[3] / 2.0) as f32,
            rect[2] as f32,
            rect[3] as f32,
        );
        let whole = crop.width >= 1.0 - 1e-5 && crop.height >= 1.0 - 1e-5;
        let rect = if whole || !crop.is_valid() {
            None
        } else {
            Some(crop)
        };
        Crop {
            rect,
            straighten: straighten as f32 + 0.0,
            angle,
            note,
        }
    }

    fn lens_profile(&mut self, value: &FieldValue) -> Outcome {
        let Some(on) = value.as_bool() else {
            return Outcome::Skipped(Skip::Unsupported("not on or off"));
        };
        // Lightroom's Lens Corrections switch becomes the Lens switch.
        self.geometry.profile_corrections = on;
        self.lens_set = true;
        if self.geometry.profile_corrections {
            Outcome::Approximated {
                to: "Lens ▸ Profile corrections on".to_owned(),
                note: "Lysarkiv corrects with its own lens data, not Adobe's profile".to_owned(),
            }
        } else {
            Outcome::Mapped {
                to: "Lens ▸ Profile corrections off".to_owned(),
            }
        }
    }

    fn lens_blur(&self, value: &FieldValue) -> Outcome {
        let active = match value {
            FieldValue::Structure => self
                .settings
                .structure("LensBlur")
                .and_then(LuaValue::as_table)
                .is_some_and(|table| {
                    !table.fields.is_empty() && table.get("Active").is_none_or(truthy)
                }),
            other => other.as_bool().unwrap_or(false),
        };
        if active {
            Outcome::Skipped(Skip::NoAi("Lens Blur"))
        } else {
            Outcome::Neutral
        }
    }

    /// One row per correction (mask) of a correction list, carried onto a
    /// mask or skipped and why.
    fn corrections(&mut self, field: &str, value: &FieldValue) -> Vec<FieldReport> {
        let Some(list) = self
            .settings
            .structure(field)
            .and_then(LuaValue::as_table)
            .and_then(LuaTable::list)
        else {
            return vec![FieldReport {
                field: field.to_owned(),
                value: value.to_string(),
                outcome: Outcome::Skipped(Skip::Unsupported("not a list of corrections")),
            }];
        };
        if list.is_empty() {
            return vec![FieldReport {
                field: field.to_owned(),
                value: "none".to_owned(),
                outcome: Outcome::Neutral,
            }];
        }
        let mut rows = Vec::new();
        for (index, correction) in list.into_iter().enumerate() {
            let Some(correction) = correction.as_table() else {
                continue;
            };
            let name = correction
                .get("CorrectionName")
                .and_then(LuaValue::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map_or_else(
                    || format!("Mask {}", self.masks.len() + rows.len() + 1),
                    str::to_owned,
                );
            let (kinds, outcome) = match self.correction(&name, correction) {
                Ok((mask, kinds, notes)) => {
                    if self.masks.len() >= MAX_MASKS {
                        (
                            kinds,
                            Outcome::Skipped(Skip::Unsupported(
                                "more masks than Lysarkiv holds (16)",
                            )),
                        )
                    } else {
                        self.masks.push(mask);
                        let to = format!("Masks ▸ {name}");
                        let outcome = if notes.is_empty() {
                            Outcome::Mapped { to }
                        } else {
                            Outcome::Approximated {
                                to,
                                note: notes.join("; "),
                            }
                        };
                        (kinds, outcome)
                    }
                }
                Err((kinds, skip)) => (kinds, Outcome::Skipped(skip)),
            };
            rows.push(FieldReport {
                field: format!("{field} {} “{name}”", index + 1),
                value: kinds,
                outcome,
            });
        }
        rows
    }

    /// One correction as a mask: the mask, its parts' kinds as written
    /// in the report, and what differs; or its kinds and why it is
    /// skipped.
    fn correction(
        &self,
        name: &str,
        correction: &LuaTable,
    ) -> Result<(Mask, String, Vec<String>), (String, Skip)> {
        let mut parts = Vec::new();
        if let Some(masks) = correction
            .get("CorrectionMasks")
            .and_then(LuaValue::as_table)
            .and_then(LuaTable::list)
        {
            for mask in masks {
                if let Some(mask) = mask.as_table() {
                    self.flatten(mask, None, &mut parts);
                }
            }
        }
        let kinds = parts
            .iter()
            .map(|part| part.kind.clone())
            .collect::<Vec<_>>()
            .join(" + ");
        let kinds = if kinds.is_empty() {
            "no mask".to_owned()
        } else {
            kinds
        };
        if let Some(skip) = parts.iter().find_map(|part| match &part.shape {
            Err(skip @ Skip::NoAi(_)) => Some(skip.clone()),
            _ => None,
        }) {
            return Err((kinds, skip));
        }
        if let Some(skip) = parts.iter().find_map(|part| part.shape.clone().err()) {
            return Err((kinds, skip));
        }
        if parts.is_empty() {
            return Err((kinds, Skip::Unsupported("a correction without a mask")));
        }
        if parts.len() > 1 + MAX_PARTS {
            return Err((
                kinds,
                Skip::Unsupported("more parts than a Lysarkiv mask combines"),
            ));
        }
        if parts.len() > 1 && parts.iter().any(|part| part.inverted) {
            return Err((
                kinds,
                Skip::Unsupported("an inverted part of a combined mask"),
            ));
        }
        if correction
            .get("RangeMask")
            .and_then(LuaValue::as_table)
            .is_some_and(range_mask_in_use)
        {
            return Err((
                kinds,
                Skip::Unsupported("refined by a range mask, not carried yet"),
            ));
        }
        let mut notes: Vec<String> = Vec::new();
        let mut mask = Mask::new(name, *parts[0].shape.as_ref().expect("checked above"));
        mask.invert = parts[0].inverted;
        for part in &parts[1..] {
            mask.add_component(part.mode, *part.shape.as_ref().expect("checked above"));
        }
        for part in &parts {
            if let Some(note) = part.note
                && !notes.iter().any(|known| known == note)
            {
                notes.push(note.to_owned());
            }
        }
        mask.visible = correction.get("CorrectionActive").is_none_or(truthy);
        let amount = correction
            .get("CorrectionAmount")
            .and_then(number)
            .unwrap_or(1.0);
        // Up to 100 % it is the mask's own amount; beyond, it scales the
        // adjustments.
        let (edits, edit_notes) = local_edits(correction, amount.max(1.0));
        mask.edits = edits;
        mask.amount = (amount.clamp(0.0, 1.0) * 100.0) as f32;
        notes.extend(edit_notes);
        let mask = mask.sanitized();
        if mask.edits.is_none() && !notes.iter().any(|note| note.contains("not carried")) {
            notes.push("no adjustment Lysarkiv's masks have".to_owned());
        }
        Ok((mask, kinds, notes))
    }

    /// The parts of a mask, an aggregate's flattened into its own.
    fn flatten(&self, mask: &LuaTable, mode: Option<MaskMode>, parts: &mut Vec<Part>) {
        if mask.get("MaskActive").is_some_and(|active| !truthy(active)) {
            return;
        }
        let what = mask.get("What").and_then(LuaValue::as_str).unwrap_or("");
        let mode = mode.unwrap_or_else(|| blend_mode(mask));
        let inverted = mask.get("MaskInverted").is_some_and(truthy);
        if what == "Mask/Aggregate" {
            let inner: Vec<&LuaTable> = mask
                .get("Masks")
                .and_then(LuaValue::as_table)
                .and_then(LuaTable::list)
                .unwrap_or_default()
                .into_iter()
                .filter_map(LuaValue::as_table)
                .collect();
            if inner.len() > 1 && mode != MaskMode::Add && !parts.is_empty() {
                parts.push(Part {
                    kind: "group".to_owned(),
                    mode,
                    inverted,
                    shape: Err(Skip::Unsupported(
                        "a group of parts subtracted or intersected as one",
                    )),
                    note: None,
                });
                return;
            }
            for (index, inner) in inner.into_iter().enumerate() {
                let start = parts.len();
                self.flatten(inner, (index == 0).then_some(mode), parts);
                if inverted {
                    for part in &mut parts[start..] {
                        part.inverted = !part.inverted;
                    }
                }
            }
            return;
        }
        let (kind, shape, note) = self.shape(what, mask);
        parts.push(Part {
            kind,
            mode,
            inverted: if what == "Mask/CircularGradient" {
                // Lightroom's radial filter worked outside the ellipse
                // unless inverted ("Flipped").
                !mask.get("Flipped").is_some_and(truthy) ^ inverted
            } else {
                inverted
            },
            shape,
            note,
        });
    }

    /// One mask part's kind for the report, its shape in the as-shot
    /// frame or why not, and what differs.
    fn shape(
        &self,
        what: &str,
        mask: &LuaTable,
    ) -> (String, Result<MaskShape, Skip>, Option<&'static str>) {
        let get = |name: &str| mask.get(name).and_then(number);
        let exif = self.exif;
        let point = |x: f64, y: f64| {
            let (x, y) = exif.point((x, y));
            MaskPoint::new(x as f32, y as f32)
        };
        match what {
            "Mask/Gradient" => {
                let (Some(zero_x), Some(zero_y), Some(full_x), Some(full_y)) =
                    (get("ZeroX"), get("ZeroY"), get("FullX"), get("FullY"))
                else {
                    return (
                        "linear gradient".to_owned(),
                        Err(Skip::Unsupported("a gradient without its points")),
                        None,
                    );
                };
                let shape = MaskShape::Linear {
                    start: point(full_x, full_y),
                    end: point(zero_x, zero_y),
                }
                .sanitized();
                ("linear gradient".to_owned(), Ok(shape), None)
            }
            "Mask/CircularGradient" | "Mask/Ellipse" => {
                let (width, height) = self.stored();
                let long = width.max(height);
                let bounds = (get("Left"), get("Top"), get("Right"), get("Bottom"));
                let (centre, radius) = match bounds {
                    (Some(left), Some(top), Some(right), Some(bottom)) => (
                        ((left + right) / 2.0, (top + bottom) / 2.0),
                        (
                            (right - left).abs() / 2.0 * width / long,
                            (bottom - top).abs() / 2.0 * height / long,
                        ),
                    ),
                    _ => match (get("X"), get("Y"), get("SizeX")) {
                        (Some(x), Some(y), Some(size_x)) => {
                            ((x, y), (size_x, get("SizeY").unwrap_or(size_x)))
                        }
                        _ => {
                            return (
                                "radial gradient".to_owned(),
                                Err(Skip::Unsupported("an ellipse without its bounds")),
                                None,
                            );
                        }
                    },
                };
                // A quarter turn swaps which axis is which; the angle
                // turns with the frame instead, so the radii stay.
                let angle = exif.direction(get("Angle").unwrap_or(0.0));
                let roundness = get("Roundness").map_or(MaskShape::DEFAULT_ROUNDNESS, |round| {
                    (100.0 + round.min(0.0)) as f32
                });
                let (x, y) = exif.point(centre);
                let shape = MaskShape::Radial {
                    centre: MaskPoint::new(x as f32, y as f32),
                    radius: MaskPoint::new(radius.0 as f32, radius.1 as f32),
                    angle: angle as f32,
                    feather: get("Feather").map_or(MaskShape::DEFAULT_FEATHER, |f| f as f32),
                    roundness,
                }
                .sanitized();
                (
                    "radial gradient".to_owned(),
                    Ok(shape),
                    Some("Lysarkiv's own radial falloff"),
                )
            }
            "Mask/Paint" => ("brush".to_owned(), Err(Skip::Unsupported(BRUSH_MASK)), None),
            "Mask/Image" => {
                let kind = mask
                    .get("MaskName")
                    .and_then(LuaValue::as_str)
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map_or_else(|| "AI mask".to_owned(), |name| format!("AI mask “{name}”"));
                (kind, Err(Skip::NoAi(AI_MASK)), None)
            }
            what if what.contains("Range") => {
                ("range".to_owned(), Err(Skip::Unsupported(RANGE_MASK)), None)
            }
            other => (
                other.trim_start_matches("Mask/").to_lowercase(),
                Err(Skip::Unsupported("a mask kind Lysarkiv does not have")),
                None,
            ),
        }
    }

    /// The spots: one row of those carried, one per reason others are not.
    fn retouch(&mut self, field: &str, value: &FieldValue) -> Vec<FieldReport> {
        let Some(list) = self
            .settings
            .structure(field)
            .and_then(LuaValue::as_table)
            .and_then(LuaTable::list)
        else {
            return vec![FieldReport {
                field: field.to_owned(),
                value: value.to_string(),
                outcome: Outcome::Skipped(Skip::Unsupported("not a list of spots")),
            }];
        };
        if list.is_empty() {
            return vec![FieldReport {
                field: field.to_owned(),
                value: "none".to_owned(),
                outcome: Outcome::Neutral,
            }];
        }
        let mut carried = 0;
        let mut notes: Vec<&'static str> = Vec::new();
        let mut skipped: Vec<(Skip, usize)> = Vec::new();
        for spot in list {
            let converted = match spot {
                LuaValue::Table(table) => retouch_area(table),
                LuaValue::String(text) => retouch_info(text),
                _ => Err(Skip::Unsupported("not a spot")),
            };
            let converted = converted.and_then(|spot| {
                if self.spots.len() >= MAX_SPOTS {
                    Err(Skip::Unsupported("more spots than Lysarkiv holds (100)"))
                } else {
                    Ok(spot)
                }
            });
            match converted {
                Ok((spot, note)) => {
                    self.spots.push(spot);
                    carried += 1;
                    if let Some(note) = note
                        && !notes.contains(&note)
                    {
                        notes.push(note);
                    }
                }
                Err(skip) => match skipped.iter_mut().find(|(known, _)| *known == skip) {
                    Some((_, count)) => *count += 1,
                    None => skipped.push((skip, 1)),
                },
            }
        }
        let spots = |count: usize| {
            if count == 1 {
                "1 spot".to_owned()
            } else {
                format!("{count} spots")
            }
        };
        let mut rows = Vec::new();
        if carried > 0 {
            let to = "Spots".to_owned();
            rows.push(FieldReport {
                field: field.to_owned(),
                value: spots(carried),
                outcome: if notes.is_empty() {
                    Outcome::Mapped { to }
                } else {
                    Outcome::Approximated {
                        to,
                        note: notes.join("; "),
                    }
                },
            });
        }
        for (skip, count) in skipped {
            rows.push(FieldReport {
                field: field.to_owned(),
                value: spots(count),
                outcome: Outcome::Skipped(skip),
            });
        }
        rows
    }

    fn finish(self, builder: &mut Builder<'_>) {
        let turn = self.exif.inverse().then(self.lightroom);
        let mut geometry = self.geometry;
        geometry.quarter_turns = turn.quarters;
        geometry.flip_horizontal = turn.flip;
        let turned = turn != Turn::NONE;
        if turned {
            builder.fields.push(FieldReport {
                field: "Orientation".to_owned(),
                value: format!(
                    "{} quarter turn{}{}",
                    turn.quarters,
                    if turn.quarters == 1 { "" } else { "s" },
                    if turn.flip { ", flipped" } else { "" }
                ),
                outcome: Outcome::Mapped {
                    to: "Geometry ▸ Rotate and Flip".to_owned(),
                },
            });
        }
        builder.source.geometry = geometry;
        if self.geometry_set || turned {
            builder.part(Section::Geometry);
        }
        if self.lens_set {
            builder.part(Section::Lens);
        }
        if !self.masks.is_empty() {
            builder.source.masks = self.masks;
            builder.part(Section::Masks);
        }
        if !self.spots.is_empty() {
            builder.source.spots = self.spots;
            builder.part(Section::Spots);
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Crop {
    rect: Option<CropRect>,
    straighten: f32,
    /// Lightroom's `CropAngle`.
    angle: f64,
    note: Option<&'static str>,
}

/// One part of a correction's mask.
struct Part {
    kind: String,
    mode: MaskMode,
    inverted: bool,
    shape: Result<MaskShape, Skip>,
    note: Option<&'static str>,
}

/// Whether a curve field is the identity (or empty).
fn identity_curve(value: &FieldValue) -> bool {
    match value {
        FieldValue::Points(points) => {
            points.is_empty() || points.iter().all(|[x, y]| (x - y).abs() < 1e-3)
        }
        _ => false,
    }
}

fn number(value: &LuaValue) -> Option<f64> {
    match value {
        LuaValue::Number(number) if number.is_finite() => Some(*number),
        LuaValue::String(text) => text.trim().parse().ok().filter(|n: &f64| n.is_finite()),
        _ => None,
    }
}

fn truthy(value: &LuaValue) -> bool {
    match value {
        LuaValue::Bool(on) => *on,
        LuaValue::Number(number) => *number != 0.0,
        LuaValue::String(text) => matches!(text.trim(), "true" | "True" | "1"),
        _ => false,
    }
}

/// `MaskBlendMode` 0 adds; 1 takes away where the part paints nothing
/// (`MaskValue` 0, Lightroom's Subtract), else intersects.
fn blend_mode(mask: &LuaTable) -> MaskMode {
    match mask.get("MaskBlendMode").and_then(number).map(|m| m as i64) {
        Some(1) if mask.get("MaskValue").and_then(number) == Some(0.0) => MaskMode::Subtract,
        Some(1) => MaskMode::Intersect,
        Some(2) => MaskMode::Subtract,
        _ => MaskMode::Add,
    }
}

fn range_mask_in_use(range: &LuaTable) -> bool {
    range
        .get("Type")
        .and_then(number)
        .is_some_and(|kind| kind != 0.0)
        || range.get("Masks").and_then(LuaValue::as_table).is_some()
}

/// Lightroom's local adjustments (a correction's, or a local adjustment
/// preset's, #417) on a mask's edits.
pub(crate) struct LocalAdjustments {
    pub edits: MaskEdits,
    /// The adjustments Lysarkiv's masks lack, as labels ("Dehaze"), sorted.
    pub missing: Vec<String>,
    /// A value was beyond Lysarkiv's range and is at its limit.
    pub clamped: bool,
}

/// `fields` (Lightroom's `Local*` names) onto a mask's edits, scaled by
/// `amount`, and what is not carried.
pub(crate) fn local_adjustments(correction: &LuaTable, amount: f64) -> LocalAdjustments {
    let mut clamped = false;
    let mut probe = Mask::new("", MaskShape::LINEAR);
    for (field, control, factor) in LOCAL_FIELDS {
        let value = correction.get(field).and_then(number).or_else(|| {
            LOCAL_2010
                .iter()
                .find(|(_, modern)| modern == field)
                .and_then(|(legacy, _)| correction.get(legacy).and_then(number))
        });
        let Some(value) = value.filter(|value| *value != 0.0) else {
            continue;
        };
        let Some(spec) = MASK_EDITS
            .iter()
            .find(|spec| spec.id.as_str().ends_with(&format!(".{control}")))
        else {
            continue;
        };
        let wanted = (value * factor * amount) as f32;
        let kept = spec.clamp(wanted).unwrap_or(0.0);
        clamped |= (kept - wanted).abs() > 1e-3;
        spec.store(&mut probe, kept);
    }
    let edits: MaskEdits = probe.edits;
    let carried = |name: &str| {
        LOCAL_FIELDS.iter().any(|(field, ..)| *field == name)
            || LOCAL_2010.iter().any(|(legacy, _)| *legacy == name)
    };
    let mut missing: Vec<String> = correction
        .fields
        .iter()
        .filter_map(|(key, value)| {
            let crate::lua::LuaKey::Name(name) = key else {
                return None;
            };
            let local = name.strip_prefix("Local")?;
            if carried(name) {
                return None;
            }
            let value = number(value)?;
            if name == "LocalToningHue"
                && correction
                    .get("LocalToningSaturation")
                    .and_then(number)
                    .is_none_or(|saturation| saturation == 0.0)
            {
                return None;
            }
            let neutral = LOCAL_NEUTRAL
                .iter()
                .find(|(known, _)| *known == name)
                .map_or(0.0, |(_, neutral)| *neutral);
            (value != neutral).then(|| local_label(local))
        })
        .collect();
    missing.sort();
    missing.dedup();
    LocalAdjustments {
        edits,
        missing,
        clamped,
    }
}

/// A correction's local adjustments onto a mask's, scaled by its amount,
/// and what is not carried.
fn local_edits(correction: &LuaTable, amount: f64) -> (MaskEdits, Vec<String>) {
    let LocalAdjustments {
        edits,
        missing,
        clamped,
    } = local_adjustments(correction, amount);
    let mut notes = Vec::new();
    if !missing.is_empty() {
        notes.push(format!("{} not carried", missing.join(", ")));
    }
    if clamped {
        notes.push("an adjustment beyond Lysarkiv's range, at its limit".to_owned());
    }
    if amount > 1.0 {
        notes.push(format!(
            "Lightroom's amount {} applied to the adjustments",
            format_number(amount * 100.0).trim_start_matches('+')
        ));
    }
    (edits, notes)
}

/// `Whites2012` → `Whites`, `ToningSaturation` → `Toning Saturation`.
fn local_label(name: &str) -> String {
    let name = name.trim_end_matches("2012");
    let mut label = String::new();
    for (index, character) in name.chars().enumerate() {
        if index > 0 && character.is_uppercase() {
            label.push(' ');
        }
        label.push(character);
    }
    label
}

/// A `RetouchAreas` spot: an ellipse (dust, a blemish) healed or cloned.
fn retouch_area(spot: &LuaTable) -> Result<(Spot, Option<&'static str>), Skip> {
    let kind = spot
        .get("SpotType")
        .or_else(|| spot.get("spotType"))
        .and_then(LuaValue::as_str)
        .unwrap_or("heal");
    let method = spot.get("Method").and_then(LuaValue::as_str).unwrap_or("");
    if kind.contains("generative") || method.contains("generative") {
        return Err(Skip::NoAi("Generative Remove"));
    }
    let (mode, note) = match kind {
        "heal" => (SpotMode::Heal, None),
        "clone" => (SpotMode::Clone, None),
        "heal_patchmatch" => (
            SpotMode::Heal,
            Some("Lightroom's content-aware remove, as a heal from its source"),
        ),
        _ => return Err(Skip::Unsupported("a spot kind Lysarkiv does not have")),
    };
    let shape = spot
        .get("Masks")
        .and_then(LuaValue::as_table)
        .and_then(LuaTable::list)
        .and_then(|masks| masks.first().and_then(|mask| mask.as_table()));
    if let Some(shape) = shape {
        match shape.get("What").and_then(LuaValue::as_str) {
            Some("Mask/Ellipse") | None => {}
            Some("Mask/Paint") => {
                return Err(Skip::Unsupported(
                    "a brushed spot; Lysarkiv's spots are circles",
                ));
            }
            Some(_) => return Err(Skip::Unsupported("a spot shape Lysarkiv does not have")),
        }
    }
    let get = |names: &[&str]| {
        names.iter().find_map(|name| {
            shape
                .and_then(|shape| shape.get(name))
                .or_else(|| spot.get(name))
                .and_then(number)
        })
    };
    let (Some(x), Some(y), Some(radius)) = (
        get(&["X", "centerX"]),
        get(&["Y", "centerY"]),
        get(&["SizeX", "radius"]),
    ) else {
        return Err(Skip::Unsupported("a spot without its place"));
    };
    let source_x = spot
        .get("sourceX")
        .or_else(|| spot.get("SourceX"))
        .and_then(number);
    let source_y = spot
        .get("sourceY")
        .or_else(|| spot.get("OffsetY"))
        .and_then(number);
    let (Some(source_x), Some(source_y)) = (source_x, source_y) else {
        return Err(Skip::Unsupported("a spot without its source"));
    };
    let feather = spot.get("Feather").and_then(number).unwrap_or(0.0);
    let opacity = spot
        .get("Opacity")
        .or_else(|| spot.get("opacity"))
        .and_then(number)
        .unwrap_or(1.0);
    make_spot(mode, [x, y, source_x, source_y, radius, feather, opacity]).map(|(spot, clamped)| {
        (
            spot,
            note.or(clamped.then_some("a radius beyond Lysarkiv's, at its limit")),
        )
    })
}

/// A `RetouchInfo` spot of older catalogs: `"centerX = 0.5, centerY =
/// 0.4, radius = 0.01, sourceState = …, sourceX = …, sourceY = …,
/// spotType = heal"`.
fn retouch_info(text: &str) -> Result<(Spot, Option<&'static str>), Skip> {
    let value = |name: &str| {
        text.split(',').find_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            (key.trim() == name).then(|| value.trim().to_owned())
        })
    };
    let number = |name: &str| value(name).and_then(|value| value.parse::<f64>().ok());
    let mode = match value("spotType").as_deref() {
        Some("clone") => SpotMode::Clone,
        Some("heal") | None => SpotMode::Heal,
        Some(_) => return Err(Skip::Unsupported("a spot kind Lysarkiv does not have")),
    };
    let (Some(x), Some(y), Some(radius), Some(source_x), Some(source_y)) = (
        number("centerX"),
        number("centerY"),
        number("radius"),
        number("sourceX"),
        number("sourceY"),
    ) else {
        return Err(Skip::Unsupported("a spot without its place"));
    };
    make_spot(mode, [x, y, source_x, source_y, radius, 0.0, 1.0]).map(|(spot, clamped)| {
        (
            spot,
            clamped.then_some("a radius beyond Lysarkiv's, at its limit"),
        )
    })
}

/// `[x, y, source x, source y, radius, feather, opacity]` as a spot, and
/// whether its radius was clamped.
fn make_spot(mode: SpotMode, values: [f64; 7]) -> Result<(Spot, bool), Skip> {
    let [x, y, source_x, source_y, radius, feather, opacity] = values.map(|value| value as f32);
    let unit = |value: f32| value.is_finite() && (0.0..=1.0).contains(&value);
    if ![x, y, source_x, source_y].into_iter().all(unit) {
        return Err(Skip::Unsupported("a spot outside the frame"));
    }
    if !radius.is_finite() || radius <= 0.0 {
        return Err(Skip::Unsupported("a spot without a size"));
    }
    let kept = radius.clamp(MIN_SPOT_RADIUS, MAX_SPOT_RADIUS);
    let spot = Spot {
        mode,
        x,
        y,
        source_x,
        source_y,
        radius: kept,
        feather: if feather.is_finite() {
            feather.clamp(0.0, 1.0)
        } else {
            0.0
        },
        opacity: if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        },
    };
    Ok((spot, (kept - radius).abs() > 1e-6))
}

#[cfg(test)]
mod tests;
