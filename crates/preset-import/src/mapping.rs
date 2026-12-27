//! The one Lightroom develop-field → Lysarkiv mapping (#175), shared by the
//! preset import and the Lightroom catalog import
//! (`lightroom_import::develop_settings`).
//!
//! Every field a preset holds gets an [`Outcome`]: carried onto its Lysarkiv
//! control on the same scale ([`Outcome::Mapped`]), carried with a caveat
//! ([`Outcome::Approximated`]), not carried ([`Outcome::Skipped`], with
//! why: a tool Lysarkiv lacks, a per-photo value, a panel the preset turns
//! off), not carried but at its neutral value so nothing is lost
//! ([`Outcome::Neutral`]), or information only ([`Outcome::Ignored`]).
//!
//! A converted preset holds exactly the fields the Lightroom preset held,
//! as Lysarkiv presets do: a partial preset (a toolkit that only lifts the
//! blacks, say) leaves everything else on the photo alone. Field names are
//! Lightroom's and Camera Raw's, as written in presets and catalogs
//! (observed behaviour and Adobe's published XMP namespace); no Adobe
//! code is used.

use std::fmt;

use develop_settings::presets::Preset;
use develop_settings::{
    Adjustments, ControlId, ControlSpec, CurveChannel, ProfileAdjustments, Section, SectionSwitch,
    WhiteBalanceAdjustments, WhiteBalanceMode, control, sanitized_points,
};
use image_domain::{TemperatureTint, VignetteStyle};

use crate::fields::{FieldValue, LightroomSettings, format_number};

mod photo;

pub(crate) use photo::local_adjustments;
pub use photo::{PhotoFrame, convert_photo, not_carried};

/// A develop tool Lysarkiv does not have yet, which a field needs.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Tool {
    /// Lightroom's creative and "raw" profiles (`Look`, e.g. Adobe Color):
    /// XMP looks on top of a camera profile. DCP camera profiles
    /// (`CameraProfile`) are carried (#254).
    CreativeProfiles,
    Dehaze,
    AutoTone,
    ManualChromaticAberration,
}

impl Tool {
    pub const fn label(self) -> &'static str {
        match self {
            Self::CreativeProfiles => "Creative profiles (Look)",
            Self::Dehaze => "Dehaze",
            Self::AutoTone => "Auto tone",
            Self::ManualChromaticAberration => "Manual chromatic aberration",
        }
    }
}

/// Why a field is not carried.
#[derive(Clone, Debug, PartialEq)]
pub enum Skip {
    /// Lysarkiv has no such tool yet.
    MissingTool(Tool),
    /// It belongs to one photo, not to a look (a crop, a lens profile).
    PerPhoto,
    /// The preset turns its panel off (`Enable… = false`).
    PanelOff(&'static str),
    /// Lysarkiv has the tool but the value cannot be carried, and why.
    Unsupported(&'static str),
    /// Made by machine learning (an AI mask, AI Denoise, Lens Blur):
    /// never carried, by Lysarkiv's no-AI rule (#319).
    NoAi(&'static str),
    /// A field this converter does not know.
    Unknown,
}

impl fmt::Display for Skip {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingTool(tool) => write!(formatter, "no {} in Lysarkiv yet", tool.label()),
            Self::PerPhoto => write!(formatter, "per photo, not part of a look"),
            Self::PanelOff(panel) => write!(formatter, "the preset turns {panel} off"),
            Self::Unsupported(why) => write!(formatter, "{why}"),
            Self::NoAi(what) => write!(formatter, "{what}: never carried, Lysarkiv uses no AI"),
            Self::Unknown => write!(formatter, "not a field this import knows"),
        }
    }
}

/// What became of one field.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// Carried onto `to` on the same scale.
    Mapped { to: String },
    /// Carried onto `to`, with `note` on what differs.
    Approximated { to: String, note: String },
    /// Not carried.
    Skipped(Skip),
    /// Not carried, but at its neutral value: nothing is lost.
    Neutral,
    /// Information about the preset, not a setting.
    Ignored(&'static str),
}

impl Outcome {
    /// A short word for the review: Mapped, Approximated, Skipped,
    /// Neutral or Ignored.
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Mapped { .. } => "mapped",
            Self::Approximated { .. } => "approximated",
            Self::Skipped(_) => "skipped",
            Self::Neutral => "neutral",
            Self::Ignored(_) => "ignored",
        }
    }

    /// The Lysarkiv control or why not, for the review.
    pub fn detail(&self) -> String {
        match self {
            Self::Mapped { to } => to.clone(),
            Self::Approximated { to, note } => format!("{to} ({note})"),
            Self::Skipped(skip) => skip.to_string(),
            Self::Neutral => "neutral, nothing lost".to_owned(),
            Self::Ignored(why) => (*why).to_owned(),
        }
    }
}

/// One field of a Lightroom preset and what became of it.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldReport {
    pub field: String,
    /// The value as Lightroom shows it.
    pub value: String,
    pub outcome: Outcome,
}

/// A Lightroom preset converted: the Lysarkiv preset and a report on every
/// field.
#[derive(Clone, Debug, PartialEq)]
pub struct Conversion {
    pub preset: Preset,
    pub fields: Vec<FieldReport>,
    pub(crate) disabled_sections: Vec<SectionSwitch>,
}

/// How many fields had each outcome.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Counts {
    pub mapped: usize,
    pub approximated: usize,
    pub skipped: usize,
    pub neutral: usize,
    pub ignored: usize,
}

impl Conversion {
    /// The settings of a Lightroom photo, including any preserved switch
    /// states. Imported preset files still apply only their preset values.
    pub fn photo_adjustments(&self) -> Adjustments {
        let mut adjustments = self.preset.apply_to(&Adjustments::default());
        for &switch in &self.disabled_sections {
            adjustments.set_section_enabled(switch, false);
        }
        adjustments
    }

    pub fn counts(&self) -> Counts {
        let mut counts = Counts::default();
        for field in &self.fields {
            match field.outcome {
                Outcome::Mapped { .. } => counts.mapped += 1,
                Outcome::Approximated { .. } => counts.approximated += 1,
                Outcome::Skipped(_) => counts.skipped += 1,
                Outcome::Neutral => counts.neutral += 1,
                Outcome::Ignored(_) => counts.ignored += 1,
            }
        }
        counts
    }

    /// The missing tools its skipped fields need, in order.
    pub fn missing_tools(&self) -> Vec<Tool> {
        let mut tools: Vec<Tool> = self
            .fields
            .iter()
            .filter_map(|field| match field.outcome {
                Outcome::Skipped(Skip::MissingTool(tool)) => Some(tool),
                _ => None,
            })
            .collect();
        tools.sort();
        tools.dedup();
        tools
    }

    /// Whether the preset carries anything.
    pub fn is_empty(&self) -> bool {
        self.preset.controls().len() == 0 && self.preset.parts().is_empty()
    }
}

const BANDS: [&str; 8] = [
    "Red", "Orange", "Yellow", "Green", "Aqua", "Blue", "Purple", "Magenta",
];

/// Fields carried onto one control on the same scale.
const SAME_SCALE: &[(&str, &str)] = &[
    ("Exposure2012", "light.exposure"),
    ("Contrast2012", "light.contrast"),
    ("Highlights2012", "light.highlights"),
    ("Shadows2012", "light.shadows"),
    ("Whites2012", "light.whites"),
    ("Blacks2012", "light.blacks"),
    ("Vibrance", "color.vibrance"),
    ("Saturation", "color.saturation"),
    ("Clarity2012", "detail.clarity"),
    ("Texture", "detail.texture"),
    ("Sharpness", "detail.sharpen_amount"),
    ("SharpenRadius", "detail.sharpen_radius"),
    ("SharpenDetail", "detail.sharpen_detail"),
    ("SharpenEdgeMasking", "detail.sharpen_masking"),
    ("ParametricShadows", "tone_curve.shadows"),
    ("ParametricDarks", "tone_curve.darks"),
    ("ParametricLights", "tone_curve.lights"),
    ("ParametricHighlights", "tone_curve.highlights"),
    ("RedHue", "calibration.red_hue"),
    ("RedSaturation", "calibration.red_saturation"),
    ("GreenHue", "calibration.green_hue"),
    ("GreenSaturation", "calibration.green_saturation"),
    ("BlueHue", "calibration.blue_hue"),
    ("BlueSaturation", "calibration.blue_saturation"),
    ("ShadowTint", "calibration.shadows_tint"),
    // Split Toning's shadow and highlight hue and saturation, and its
    // balance, are Colour Grading's (Lightroom writes no
    // `ColorGradeShadowSat` or `ColorGradeHighlightSat`).
    ("SplitToningShadowHue", "color_grading.shadow_hue"),
    (
        "SplitToningShadowSaturation",
        "color_grading.shadow_saturation",
    ),
    ("SplitToningHighlightHue", "color_grading.highlight_hue"),
    (
        "SplitToningHighlightSaturation",
        "color_grading.highlight_saturation",
    ),
    ("SplitToningBalance", "color_grading.balance"),
    ("ColorGradeBalance", "color_grading.balance"),
    ("ColorGradeShadowLum", "color_grading.shadow_luminance"),
    ("ColorGradeMidtoneHue", "color_grading.midtone_hue"),
    ("ColorGradeMidtoneSat", "color_grading.midtone_saturation"),
    ("ColorGradeMidtoneLum", "color_grading.midtone_luminance"),
    (
        "ColorGradeHighlightLum",
        "color_grading.highlight_luminance",
    ),
    ("ColorGradeGlobalHue", "color_grading.global_hue"),
    ("ColorGradeGlobalSat", "color_grading.global_saturation"),
    ("ColorGradeGlobalLum", "color_grading.global_luminance"),
    ("ColorGradeBlending", "color_grading.blending"),
    ("VignetteMidpoint", "lens.vignetting_midpoint"),
    ("DefringePurpleAmount", "lens.defringe_purple_amount"),
    ("DefringeGreenAmount", "lens.defringe_green_amount"),
    ("PostCropVignetteMidpoint", "effects.vignette_midpoint"),
    ("PostCropVignetteFeather", "effects.vignette_feather"),
    ("PostCropVignetteRoundness", "effects.vignette_roundness"),
    (
        "PostCropVignetteHighlightContrast",
        "effects.vignette_highlights",
    ),
    ("GrainAmount", "effects.grain_amount"),
    ("GrainSize", "effects.grain_size"),
];

/// Fields carried onto one control whose definition differs, and how.
const APPROXIMATE: &[(&str, &str, &str)] = &[
    (
        "VignetteAmount",
        "lens.vignetting",
        "carried as is; Lysarkiv's +100 lifts the corners 2 EV",
    ),
    (
        "PostCropVignetteAmount",
        "effects.vignette",
        "carried as is; Lysarkiv's ±100 is ±2 EV at the edges",
    ),
    (
        "LensManualDistortionAmount",
        "geometry.distortion",
        "carried as is; Lysarkiv's own distortion model",
    ),
    (
        "PerspectiveVertical",
        "geometry.perspective_vertical",
        "carried as is; Lysarkiv's own perspective model",
    ),
    (
        "PerspectiveHorizontal",
        "geometry.perspective_horizontal",
        "carried as is; Lysarkiv's own perspective model",
    ),
    (
        "GrainFrequency",
        "effects.grain_roughness",
        "carried as Grain Roughness, the slider it is",
    ),
    ("LuminanceSmoothing", "detail.noise_luminance", NOISE_NOTE),
    (
        "LuminanceNoiseReductionDetail",
        "detail.noise_luminance_detail",
        NOISE_NOTE,
    ),
    (
        "LuminanceNoiseReductionContrast",
        "detail.noise_luminance_contrast",
        NOISE_NOTE,
    ),
    ("ColorNoiseReduction", "detail.noise_color", NOISE_NOTE),
    (
        "ColorNoiseReductionDetail",
        "detail.noise_color_detail",
        NOISE_NOTE,
    ),
    (
        "ColorNoiseReductionSmoothness",
        "detail.noise_color_smoothness",
        NOISE_NOTE,
    ),
];

/// Detail ▸ Noise Reduction (#321): Lightroom's sliders and defaults, Lysarkiv's
/// own classical filter.
const NOISE_NOTE: &str =
    "carried as is; Lysarkiv's own noise reduction, which renders from process 17";

/// Lightroom's panel switches and the fields each covers (by prefix).
const PANELS: &[(&str, &str, &[&str])] = &[
    (
        "EnableCalibration",
        "Calibration",
        &[
            "RedHue",
            "RedSaturation",
            "GreenHue",
            "GreenSaturation",
            "BlueHue",
            "BlueSaturation",
            "ShadowTint",
        ],
    ),
    (
        "EnableColorAdjustments",
        "HSL / Colour",
        &[
            "HueAdjustment",
            "SaturationAdjustment",
            "LuminanceAdjustment",
        ],
    ),
    (
        "EnableDetail",
        "Detail",
        &[
            "Sharp",
            "LuminanceSmoothing",
            "LuminanceNoiseReduction",
            "ColorNoiseReduction",
        ],
    ),
    (
        "EnableEffects",
        "Effects",
        &["PostCropVignette", "Grain", "Dehaze"],
    ),
    ("EnableGrayscaleMix", "B&W Mix", &["GrayMixer"]),
    (
        "EnableSplitToning",
        "Split Toning / Colour Grading",
        &["SplitToning", "ColorGrade"],
    ),
    (
        "EnableLensCorrections",
        "Lens Corrections",
        &[
            "LensProfile",
            "LensManualDistortionAmount",
            "VignetteAmount",
            "VignetteMidpoint",
            "Defringe",
            "AutoLateralCA",
            "ChromaticAberration",
        ],
    ),
    (
        "EnableToneCurve",
        "Tone Curve",
        &["Parametric", "ToneCurvePV2012"],
    ),
    ("EnableTransform", "Transform", &["Perspective", "Upright"]),
];

/// Fields that describe a preset or process, not a look.
const INFORMATION: &[&str] = &[
    "ProcessVersion",
    "Version",
    "ToneCurveName",
    "ToneCurveName2012",
    "CameraProfileDigest",
    "ConverterName",
    "OverrideLookVignette",
    "AlreadyApplied",
    "RawFileName",
    "HasSettings",
];

/// Per-photo fields and their neutral values (`None`: never neutral).
const PER_PHOTO: &[(&str, Option<f64>)] = &[
    ("CropTop", Some(0.0)),
    ("CropLeft", Some(0.0)),
    ("CropBottom", Some(1.0)),
    ("CropRight", Some(1.0)),
    ("CropAngle", Some(0.0)),
    ("CropConstrainToWarp", Some(0.0)),
    ("CropConstrainToUnitSquare", Some(0.0)),
    ("CropWidth", None),
    ("CropHeight", None),
    ("CropUnit", None),
    ("HasCrop", Some(0.0)),
    ("orientation", None),
    ("Orientation", None),
    ("AutoLateralCA", Some(0.0)),
    ("LensProfileEnable", Some(0.0)),
    ("PerspectiveRotate", Some(0.0)),
    ("PerspectiveScale", Some(100.0)),
    ("PerspectiveAspect", Some(0.0)),
    ("PerspectiveX", Some(0.0)),
    ("PerspectiveY", Some(0.0)),
    ("PerspectiveUpright", Some(0.0)),
    ("UprightVersion", None),
    ("UprightCenterMode", None),
    ("UprightCenterNormX", None),
    ("UprightCenterNormY", None),
    ("UprightFocalMode", None),
    ("UprightFocalLength35mm", None),
    ("UprightPreview", Some(0.0)),
    ("UprightTransformCount", Some(0.0)),
    ("UprightDependentDigest", None),
    ("UprightFourSegmentsCount", Some(0.0)),
];

/// Lightroom's default Defringe hue ranges, on its own 0–100 scale.
const DEFRINGE_HUE_DEFAULTS: &[(&str, f64)] = &[
    ("DefringePurpleHueLo", 30.0),
    ("DefringePurpleHueHi", 70.0),
    ("DefringeGreenHueLo", 40.0),
    ("DefringeGreenHueHi", 60.0),
];

/// Converts Lightroom develop `settings` into a Lysarkiv preset named `name`
/// (the settings' own name when they have one), with a report on every
/// field.
pub fn convert(name: &str, settings: &LightroomSettings) -> Conversion {
    let mut builder = Builder {
        settings,
        controls: Vec::new(),
        parts: Vec::new(),
        source: Adjustments::default(),
        curve_channels: Vec::new(),
        fields: Vec::new(),
    };
    for (field, value) in &settings.fields {
        let outcome = builder.field(field, value);
        builder.fields.push(FieldReport {
            field: field.clone(),
            value: value.to_string(),
            outcome,
        });
    }
    let mut conversion = builder.finish(settings.name.as_deref().unwrap_or(name));
    // A title of nothing but control characters or spaces cleans to "".
    for fallback in [name, "Preset"] {
        if conversion.preset.name().is_empty() {
            conversion.preset.set_name(fallback);
        }
    }
    conversion
}

struct Builder<'a> {
    settings: &'a LightroomSettings,
    controls: Vec<(&'static str, f32)>,
    parts: Vec<Section>,
    source: Adjustments,
    curve_channels: Vec<CurveChannel>,
    fields: Vec<FieldReport>,
}

impl Builder<'_> {
    fn number(&self, field: &str) -> Option<f64> {
        self.settings.get(field).and_then(FieldValue::as_number)
    }

    /// Whether the settings are process 2012 (`ProcessVersion` 6.7) or
    /// later, or hold any process 2012 Basic field.
    fn is_process_2012(&self) -> bool {
        let version = self
            .settings
            .get("ProcessVersion")
            .and_then(|value| match value {
                FieldValue::Text(text) => text.trim().parse::<f64>().ok(),
                FieldValue::Number(number) => Some(*number),
                _ => None,
            });
        version.is_some_and(|version| version >= 6.7)
            || self
                .settings
                .fields
                .iter()
                .any(|(field, _)| field.ends_with("2012") && field != "ToneCurveName2012")
    }

    /// Whether the settings are Split Toning's from before Colour Grading,
    /// in use: a split toning tint carried, but no Colour Grading field.
    /// (Lightroom keeps Blending 50 for split toning left at 0.)
    fn is_legacy_split_toning(&self) -> bool {
        !self
            .settings
            .fields
            .iter()
            .any(|(field, _)| field.starts_with("ColorGrade"))
            && self.controls.iter().any(|(id, value)| {
                id.starts_with("color_grading.") && id.ends_with("_saturation") && *value > 0.0
            })
    }

    fn part(&mut self, section: Section) {
        if !self.parts.contains(&section) {
            self.parts.push(section);
        }
    }

    /// Stores `value` on `id`, reporting `Mapped` (or `Approximated` with
    /// `note`, or when Lysarkiv's range clamps it).
    fn store(&mut self, id: &str, value: f64, note: Option<&str>) -> Outcome {
        let Some(spec) = control(id) else {
            return Outcome::Skipped(Skip::Unknown);
        };
        let value = value as f32;
        let Some(clamped) = spec.clamp(value) else {
            return Outcome::Skipped(Skip::Unsupported("not a finite number"));
        };
        self.controls.push((spec.id.as_str(), clamped));
        let to = label(spec);
        if clamped != value {
            Outcome::Approximated {
                to,
                note: format!(
                    "outside Lysarkiv's range, {}",
                    format_number(f64::from(clamped))
                ),
            }
        } else if let Some(note) = note {
            Outcome::Approximated {
                to,
                note: note.to_owned(),
            }
        } else {
            Outcome::Mapped { to }
        }
    }

    fn field(&mut self, field: &str, value: &FieldValue) -> Outcome {
        self.field_with_switches(field, value, |_| false)
    }

    fn field_with_switches(
        &mut self,
        field: &str,
        value: &FieldValue,
        preserves_switch: impl Fn(&str) -> bool,
    ) -> Outcome {
        if field.starts_with("Enable") {
            return match value.as_bool() {
                Some(true) | None => Outcome::Ignored("a panel switch; the panel is on"),
                Some(false) => Outcome::Ignored("a panel switch; the panel's fields are skipped"),
            };
        }
        if let Some((_, panel, _)) = PANELS.iter().find(|(switch, _, prefixes)| {
            !preserves_switch(switch)
                && prefixes.iter().any(|prefix| field.starts_with(prefix))
                && self
                    .settings
                    .get(switch)
                    .and_then(FieldValue::as_bool)
                    .is_some_and(|on| !on)
        }) {
            return Outcome::Skipped(Skip::PanelOff(panel));
        }
        if INFORMATION.contains(&field) {
            return Outcome::Ignored("information, not a setting");
        }
        if let Some(outcome) = self.numeric(field, value) {
            return outcome;
        }
        match field {
            "ToneCurvePV2012" => self.curve(CurveChannel::Rgb, value, None),
            "ToneCurvePV2012Red" => self.curve(CurveChannel::Red, value, None),
            "ToneCurvePV2012Green" => self.curve(CurveChannel::Green, value, None),
            "ToneCurvePV2012Blue" => self.curve(CurveChannel::Blue, value, None),
            "ToneCurve" if self.settings.has("ToneCurvePV2012") => {
                Outcome::Ignored("process 2010's curve, superseded by ToneCurvePV2012")
            }
            "ToneCurve" => self.curve(
                CurveChannel::Rgb,
                value,
                Some("process 2010's point curve, read as the RGB curve"),
            ),
            "ParametricShadowSplit" | "ParametricMidtoneSplit" | "ParametricHighlightSplit" => {
                self.split(value)
            }
            "WhiteBalance" => self.white_balance_mode(value),
            "Temperature" | "Tint" => self.white_balance_value(field, value),
            "ConvertToGrayscale" => match value.as_bool() {
                Some(on) => {
                    self.source.black_white.enabled = on;
                    self.part(Section::BlackWhite);
                    Outcome::Mapped {
                        to: format!("{} on or off", Section::BlackWhite.label()),
                    }
                }
                None => Outcome::Skipped(Skip::Unsupported("not true or false")),
            },
            "PostCropVignetteStyle" => self.vignette_style(value),
            "CameraProfile" => self.camera_profile(value),
            "LookName" => self.look_name(value),
            "Look" if self.settings.has("LookName") => {
                Outcome::Ignored("read through its name (LookName)")
            }
            "Look" => Outcome::Skipped(Skip::MissingTool(Tool::CreativeProfiles)),
            _ => self.unmapped(field, value),
        }
    }

    /// The same-scale and approximate one-to-one fields, the HSL and B&W
    /// mix bands, and process 2010's Basic fields.
    fn numeric(&mut self, field: &str, value: &FieldValue) -> Option<Outcome> {
        let target = SAME_SCALE
            .iter()
            .find(|(name, _)| *name == field)
            .map(|(_, id)| ((*id).to_owned(), None))
            .or_else(|| {
                APPROXIMATE
                    .iter()
                    .find(|(name, ..)| *name == field)
                    .map(|(_, id, note)| ((*id).to_owned(), Some(*note)))
            })
            .or_else(|| band_control(field).map(|id| (id, None)))
            .or_else(|| match field {
                "Exposure" if !self.settings.has("Exposure2012") => {
                    Some(("light.exposure".to_owned(), Some("process 2010's Exposure")))
                }
                "Clarity" if !self.settings.has("Clarity2012") => {
                    Some(("detail.clarity".to_owned(), Some("process 2010's Clarity")))
                }
                _ => None,
            })?;
        let (id, note) = target;
        if id.starts_with("black_white.") && !self.settings.has("ConvertToGrayscale") {
            // Alone, a mix value would turn black & white on in Lysarkiv; in
            // Lightroom it waits for the treatment.
            return Some(Outcome::Skipped(Skip::Unsupported(
                "a B&W mix value without the preset's treatment",
            )));
        }
        Some(match value.as_number() {
            Some(number) => self.store(&id, number, note),
            None => Outcome::Skipped(Skip::Unsupported("not a number")),
        })
    }

    fn curve(&mut self, channel: CurveChannel, value: &FieldValue, note: Option<&str>) -> Outcome {
        let FieldValue::Points(points) = value else {
            return Outcome::Skipped(Skip::Unsupported("not a list of points"));
        };
        match sanitized_points(points) {
            Ok(points) => {
                // The fields are Lightroom's point lists, stored 1:1 (#248).
                let curve = &mut self.source.tone_curve;
                match channel {
                    CurveChannel::Red => curve.red = points,
                    CurveChannel::Green => curve.green = points,
                    CurveChannel::Blue => curve.blue = points,
                    _ => curve.point = points,
                }
                let channel = if channel == CurveChannel::Parametric {
                    CurveChannel::Rgb
                } else {
                    channel
                };
                if !self.curve_channels.contains(&channel) {
                    self.curve_channels.push(channel);
                }
                self.part(Section::ToneCurve);
                let to = format!("Tone Curve ▸ {}", channel.label());
                match note {
                    Some(note) => Outcome::Approximated {
                        to,
                        note: note.to_owned(),
                    },
                    None => Outcome::Mapped { to },
                }
            }
            Err(_) => {
                Outcome::Skipped(Skip::Unsupported("more points than Lysarkiv's curves hold"))
            }
        }
    }

    fn split(&mut self, value: &FieldValue) -> Outcome {
        if value.as_number().is_none() {
            return Outcome::Skipped(Skip::Unsupported("not a number"));
        }
        // All three are set together in `finish`; a missing one is
        // Lightroom's default.
        if !self.curve_channels.contains(&CurveChannel::Parametric) {
            self.curve_channels.push(CurveChannel::Parametric);
        }
        self.part(Section::ToneCurve);
        Outcome::Mapped {
            to: "Tone Curve ▸ Parametric splits".to_owned(),
        }
    }

    fn white_balance_mode(&mut self, value: &FieldValue) -> Outcome {
        let mode = match value.as_text() {
            Some("As Shot") => WhiteBalanceMode::AsShot,
            Some("Auto") => WhiteBalanceMode::Auto,
            Some("Daylight") => WhiteBalanceMode::Daylight,
            Some("Cloudy") => WhiteBalanceMode::Cloudy,
            Some("Shade") => WhiteBalanceMode::Shade,
            Some("Tungsten") => WhiteBalanceMode::Tungsten,
            Some("Fluorescent") => WhiteBalanceMode::Fluorescent,
            Some("Flash") => WhiteBalanceMode::Flash,
            Some("Custom") => {
                return match (self.number("Temperature"), self.number("Tint")) {
                    (Some(_), _) | (_, Some(_)) => Outcome::Mapped {
                        to: "White Balance ▸ Custom".to_owned(),
                    },
                    _ => Outcome::Skipped(Skip::Unsupported("Custom without a temperature")),
                };
            }
            _ => return Outcome::Skipped(Skip::Unsupported("an unknown white balance")),
        };
        self.source.white_balance.mode = mode;
        self.part(Section::WhiteBalance);
        Outcome::Mapped {
            to: format!("White Balance ▸ {}", value.as_text().unwrap_or_default()),
        }
    }

    fn white_balance_value(&mut self, field: &str, value: &FieldValue) -> Outcome {
        match self
            .settings
            .get("WhiteBalance")
            .and_then(FieldValue::as_text)
        {
            None | Some("Custom") => {}
            Some(_) => return Outcome::Ignored("the preset's white balance is not Custom"),
        }
        let Some(number) = value.as_number() else {
            return Outcome::Skipped(Skip::Unsupported("not a number"));
        };
        let id = if field == "Temperature" {
            "white_balance.temperature"
        } else {
            "white_balance.tint"
        };
        let outcome = self.store(id, number, None);
        // With both, the white balance is one Custom part; alone, a value
        // makes the photo's white balance Custom as its slider does.
        if self.settings.has("Temperature") && self.settings.has("Tint") {
            let temperature = self.number("Temperature").unwrap_or(5500.0) as f32;
            let tint = self.number("Tint").unwrap_or(0.0) as f32;
            let clamp = |id: &str, value: f32| {
                control(id)
                    .and_then(|spec| spec.clamp(value))
                    .unwrap_or(value)
            };
            self.source.white_balance = WhiteBalanceAdjustments::custom(TemperatureTint::new(
                clamp("white_balance.temperature", temperature),
                clamp("white_balance.tint", tint),
            ));
            self.part(Section::WhiteBalance);
        }
        outcome
    }

    fn vignette_style(&mut self, value: &FieldValue) -> Outcome {
        let (style, note) = match value.as_number().map(|style| style as i64) {
            Some(1) => (
                VignetteStyle::Exposure,
                Some("Highlight Priority, as Lysarkiv's Exposure style"),
            ),
            Some(2) => (
                VignetteStyle::Exposure,
                Some("Color Priority, as Lysarkiv's Exposure style"),
            ),
            Some(3) => (VignetteStyle::Paint, None),
            _ => return Outcome::Skipped(Skip::Unsupported("an unknown vignette style")),
        };
        self.source.effects.vignette_style = style;
        self.part(Section::Effects);
        let to = format!("Effects ▸ Post-Crop Vignette Style ▸ {}", style.label());
        match note {
            Some(note) => Outcome::Approximated {
                to,
                note: note.to_owned(),
            },
            None => Outcome::Mapped { to },
        }
    }

    /// `CameraProfile` (#254): a DCP by name ("Adobe Standard", a
    /// camera-matching or a third-party profile), which each photo finds
    /// for its own camera. "Embedded" is the file's own (#293), which
    /// process 14 and later render for a LinearRaw DNG; Lightroom's
    /// built-in legacy profiles ("ACR 4.4") are no DCP file.
    fn camera_profile(&mut self, value: &FieldValue) -> Outcome {
        let Some(name) = value
            .as_text()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            return Outcome::Skipped(Skip::Unsupported("not a profile name"));
        };
        if name == "Embedded" {
            self.source.profile = ProfileAdjustments::embedded();
            self.part(Section::Profile);
            return Outcome::Approximated {
                to: format!("{} ▸ Embedded", Section::Profile.label()),
                note: "process 14 and later render with the file's embedded profile only \
                       for a LinearRaw DNG with an embedded tone curve; other photos \
                       render without a profile"
                    .to_owned(),
            };
        }
        if is_legacy_acr(name) {
            return Outcome::Skipped(Skip::Unsupported(
                "a profile built into Lightroom, not a DCP file",
            ));
        }
        if self.adobe_look().is_some() {
            return Outcome::Ignored("Lightroom showed its Look (LookName) as the profile");
        }
        let name = camera_profiles::canonical_profile_name(name);
        self.source.profile = ProfileAdjustments::named(name);
        self.part(Section::Profile);
        let to = format!("{} ▸ {name}", Section::Profile.label());
        if camera_profiles::has_profile_named(name) {
            Outcome::Mapped { to }
        } else {
            Outcome::Approximated {
                to,
                note: "no DCP of this name is installed; photos render without it until one is"
                    .to_owned(),
            }
        }
    }

    /// The preset's Look when it is one of Adobe's profiles (Adobe Color,
    /// Camera Matching, creative), which Lightroom shows as the profile.
    fn adobe_look(&self) -> Option<&str> {
        match self.settings.get("LookName") {
            Some(FieldValue::Text(name)) if camera_profiles::is_adobe_profile_name(name) => {
                Some(name.trim())
            }
            _ => None,
        }
    }

    /// `LookName` (#368): one of Adobe's profiles (Adobe Color…) is kept
    /// by name, so Develop says calmly that Lightroom used it and shows
    /// the app's own colour; any other Look is a creative profile in
    /// Adobe's `.xmp` format, which Lysarkiv does not read.
    fn look_name(&mut self, value: &FieldValue) -> Outcome {
        let Some(name) = value
            .as_text()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            return Outcome::Neutral;
        };
        if !camera_profiles::is_adobe_profile_name(name) {
            return Outcome::Skipped(Skip::MissingTool(Tool::CreativeProfiles));
        }
        let name = camera_profiles::canonical_profile_name(name);
        self.source.profile = ProfileAdjustments::named(name);
        self.part(Section::Profile);
        Outcome::Approximated {
            to: format!("{} ▸ {name}", Section::Profile.label()),
            note: "Adobe's own profile: photos keep its name and show Lysarkiv colour".to_owned(),
        }
    }

    /// A field with no Lysarkiv control: neutral, or skipped and why.
    fn unmapped(&self, field: &str, value: &FieldValue) -> Outcome {
        let neutral_number = |neutral: f64| value.as_number().is_some_and(|v| v == neutral);
        let off = || match value {
            FieldValue::Number(number) => *number == 0.0,
            FieldValue::Bool(on) => !on,
            FieldValue::Text(text) => text.trim().is_empty(),
            FieldValue::Points(points) => points.is_empty(),
            FieldValue::Structure => false,
        };
        let skip = |skip: Skip, neutral: bool| {
            if neutral {
                Outcome::Neutral
            } else {
                Outcome::Skipped(skip)
            }
        };
        if let Some((_, neutral)) = PER_PHOTO.iter().find(|(name, _)| *name == field) {
            let neutral = neutral.is_some_and(|neutral| match value {
                FieldValue::Bool(on) => !on && neutral == 0.0,
                _ => neutral_number(neutral),
            });
            return skip(Skip::PerPhoto, neutral);
        }
        if field.starts_with("LensProfile") || field.starts_with("UprightTransform") {
            return skip(
                Skip::PerPhoto,
                !self
                    .settings
                    .get("LensProfileEnable")
                    .and_then(FieldValue::as_bool)
                    .unwrap_or(true)
                    && field.starts_with("LensProfile"),
            );
        }
        if let Some((_, neutral)) = DEFRINGE_HUE_DEFAULTS
            .iter()
            .find(|(name, _)| *name == field)
        {
            return skip(
                Skip::Unsupported("Lightroom's hue range is on another scale"),
                neutral_number(*neutral),
            );
        }
        match field {
            "Dehaze" => return skip(Skip::MissingTool(Tool::Dehaze), off()),
            "ChromaticAberrationR" | "ChromaticAberrationB" => {
                return skip(Skip::MissingTool(Tool::ManualChromaticAberration), off());
            }
            "Defringe" => {
                return skip(
                    Skip::Unsupported("Lightroom's older Defringe; Lysarkiv's uses amounts"),
                    off(),
                );
            }
            "IncrementalTemperature" | "IncrementalTint" => {
                return skip(
                    Skip::Unsupported("for JPEG and TIFF files; Lysarkiv develops RAW files"),
                    off(),
                );
            }
            "Brightness" | "Contrast" | "FillLight" | "HighlightRecovery" | "Shadows" => {
                // Lightroom keeps process 2010's values beside the 2012
                // ones; a process 2012 or later preset does not use them.
                return if self.is_process_2012() {
                    Outcome::Ignored("process 2010's, unused by process 2012 and later")
                } else {
                    Outcome::Skipped(Skip::Unsupported(
                        "a process 2010 control with no Lysarkiv equivalent",
                    ))
                };
            }
            "Exposure" | "Clarity" => {
                return Outcome::Ignored("process 2010's, superseded by the 2012 field");
            }
            "GradientBasedCorrections"
            | "CircularGradientBasedCorrections"
            | "PaintBasedCorrections"
            | "MaskGroupBasedCorrections"
            | "RetouchInfo"
            | "RetouchAreas"
            | "RedEyeInfo" => {
                return skip(
                    Skip::Unsupported("local corrections are not converted"),
                    off(),
                );
            }
            _ => {}
        }
        if field.starts_with("Auto") {
            return skip(Skip::MissingTool(Tool::AutoTone), off());
        }
        skip(Skip::Unknown, off())
    }

    fn finish(mut self, name: &str) -> Conversion {
        if self.curve_channels.contains(&CurveChannel::Parametric) {
            let split = |field: &str, default: f32| {
                self.number(field).map_or(default, |value| value as f32)
            };
            let splits = [
                split("ParametricShadowSplit", 25.0),
                split("ParametricMidtoneSplit", 50.0),
                split("ParametricHighlightSplit", 75.0),
            ];
            self.source.tone_curve.set_splits(splits);
        }
        if self.is_legacy_split_toning() {
            // Split Toning blended its two tints across the whole range;
            // Colour Grading shows such settings at Blending 100.
            self.controls
                .push((ControlId::GRADE_BLENDING.as_str(), 100.0));
        }
        let mut preset = Preset::from_parts(name, &self.controls, &self.parts, &self.source);
        if self.parts.contains(&Section::ToneCurve) {
            preset.set_tone_curve_parts(Some(&self.curve_channels));
        }
        Conversion {
            preset,
            fields: self.fields,
            disabled_sections: Vec::new(),
        }
    }
}

/// Lightroom's built-in legacy profiles: "ACR 2.4", "ACR 4.4" and so on.
fn is_legacy_acr(name: &str) -> bool {
    name.strip_prefix("ACR ").is_some_and(|version| {
        !version.is_empty() && version.chars().all(|c| c.is_ascii_digit() || c == '.')
    })
}

/// `HueAdjustmentRed` → `color_mixer.red_hue`, `GrayMixerAqua` →
/// `black_white.aqua`, and so on.
fn band_control(field: &str) -> Option<String> {
    for (prefix, kind) in [
        ("HueAdjustment", "hue"),
        ("SaturationAdjustment", "saturation"),
        ("LuminanceAdjustment", "luminance"),
    ] {
        if let Some(band) = field.strip_prefix(prefix)
            && BANDS.contains(&band)
        {
            return Some(format!("color_mixer.{}_{kind}", band.to_lowercase()));
        }
    }
    field
        .strip_prefix("GrayMixer")
        .filter(|band| BANDS.contains(band))
        .map(|band| format!("black_white.{}", band.to_lowercase()))
}

fn label(spec: &ControlSpec) -> String {
    format!("{} ▸ {}", spec.group, spec.label)
}

#[cfg(test)]
mod tests;
