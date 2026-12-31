//! Typed develop settings and their versioned serialized document.

use std::collections::BTreeSet;
use std::fmt;

use crate::SectionSwitch;

use image_domain::{
    BlackWhite, BlackWhiteFilter, Calibration, ColourGrading, ColourMixer, DefringeControls,
    EditParameters, ExposureEv, FilmEdit, Geometry, GradeRange, Grain, LensVignetting, LookLut,
    LutInput, NoiseReductionControls, PostCropVignette, PresenceControls, ProcessVersion,
    ProfileChoice, SharpeningControls, Spot, Spots, TemperatureTint, ToneAdjustments,
    VignetteStyle, WhiteBalance, WhiteBalancePreset,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::SettingsError;
use crate::film::{FilmLook, FilmStatus};
use crate::guides::PerspectiveGuides;
use crate::masks::{Mask, local_masks, rendered_masks, sanitized_masks};
use crate::registry::CONTROLS;
use crate::tone_curve::ToneCurveAdjustments;

/// The serialization schema written by this build.
///
/// Increment it only when the stored *shape* changes in a way that tolerant
/// deserialization (defaults for missing fields, ignored unknown fields)
/// cannot absorb, and add a forward migration from the previous schema in
/// [`DevelopSettings::decode`]. A schema change never changes rendering; that
/// is what [`ProcessVersion`] is for.
///
/// - 1: the first document schema (Light).
/// - 2: adds `adjustments.geometry` (crop, straighten, quarter turns, flip;
///   #61). The bump makes older builds refuse a cropped photo instead of
///   silently dropping its crop. Schema 1 documents migrate unchanged, with
///   the as-shot (default) framing.
/// - 3: adds `adjustments.white_balance` (#59). Older builds must not load
///   these documents, since dropping a custom white balance would render
///   them wrongly. Schema 2 documents migrate unchanged, As Shot; an As Shot
///   white balance is not written, so unedited documents keep their shape.
/// - 4: adds the tone controls `adjustments.light.{contrast, highlights,
///   shadows, whites, blacks}` and `adjustments.color.{vibrance,
///   saturation}` (#56). Older builds must not load these documents, since
///   dropping the controls would render them wrongly. Schema 3 documents
///   migrate unchanged with neutral controls; neutral controls are not
///   written, so unedited documents keep their shape.
/// - 5: adds perspective and lens distortion correction
///   `adjustments.geometry.{perspective_vertical, perspective_horizontal,
///   distortion}` (#121). Older builds must not load these documents, since
///   dropping a keystone correction would frame them wrongly. Schema 4
///   documents migrate unchanged, uncorrected; zero corrections are not
///   written, so unedited documents keep their shape.
/// - 6: adds the sharpening controls `adjustments.detail.{sharpen_amount,
///   sharpen_radius, sharpen_detail, sharpen_masking}` (#127). Older builds
///   must not load these documents, since dropping the controls would
///   sharpen them wrongly. Schema 5 documents migrate unchanged, with the
///   default sharpening (process 6's fixed sharpening, exactly); default
///   values are not written, so unedited documents keep their shape.
/// - 7: adds black & white `adjustments.black_white.{enabled, red, orange,
///   yellow, green, aqua, blue, purple, magenta}` (#130). Older builds must
///   not load these documents, since dropping the conversion would render
///   them in colour. Schema 6 documents migrate unchanged, in colour;
///   black & white off with a neutral mix is not written, so unedited
///   documents keep their shape.
/// - 8: adds Texture and Clarity `adjustments.detail.{texture, clarity}`
///   (#128). Older builds must not load these documents, since dropping
///   the controls would render them wrongly. Schema 7 documents migrate
///   unchanged, with both at 0 (off, exactly); zero values are not
///   written, so unedited documents keep their shape.
/// - 9: adds guided perspective's guides, `guides.{guides, base}` beside
///   `adjustments` (#136; see [`PerspectiveGuides`]). Guides do not render,
///   so the bump only makes older builds refuse documents they would
///   rewrite without them. Schema 8 documents migrate unchanged, without
///   guides; no guides are not written, so unguided documents keep their
///   shape.
/// - 10: adds spot removal, `adjustments.spots` (#131): healed and cloned
///   spots in the stored (sensor) frame, see [`image_domain::Spot`]. Older
///   builds must not load these documents, since dropping the spots would
///   show the dust again. Schema 9 documents migrate unchanged, without
///   spots; an empty list is not written, so unspotted documents keep their
///   shape (and their render keys).
/// - 11: adds a 3D LUT look, `adjustments.lut.{id, name, strength, input}`
///   (#81; see [`LutAdjustments`]). Older builds must not load these
///   documents, since dropping the LUT would render them without their
///   look. Schema 10 documents migrate unchanged, without a LUT; no LUT at
///   full strength and display input is not written, so documents without
///   one keep their shape (and their render keys).
/// - 12: adds the lens profile corrections switch,
///   `adjustments.geometry.profile_corrections` (#92), on when absent and
///   written only while `false`. Older builds must not load these
///   documents: a pasted Lens section can carry `false` onto a photo of an
///   older process, and an older build would drop it on re-save, turning
///   the correction back on once the photo is updated to process 7. Schema
///   11 documents migrate unchanged, corrected; on is not written, so
///   documents keep their shape (and their render keys).
/// - 13: adds Texture ▸ Threshold and Clarity ▸ Size,
///   `adjustments.detail.{texture_threshold, clarity_size}` (#172), `50`
///   when absent and written only otherwise. They render from process 9 on;
///   older builds must not load these documents, since a pasted Presence
///   section can carry them onto a photo of an older process and an older
///   build would drop them on re-save, changing the photo once it is
///   updated. Schema 12 documents migrate unchanged, at the defaults; the
///   defaults are not written, so documents keep their shape (and their
///   render keys).
/// - 14: adds vignetting (#189): Lens ▸ Vignetting,
///   `adjustments.lens.vignetting{,_midpoint,_hardness,_roundness,_x,_y}`
///   (process 10's manual lens correction, see [`LensAdjustments`]), and the
///   post-crop vignette, `adjustments.effects.vignette{,_midpoint,
///   _roundness,_feather,_highlights}` (every process, see
///   [`EffectsAdjustments`]). Older builds must not load these documents,
///   since dropping them would change the picture (or, pasted onto an older
///   process, change it once the photo is updated). Schema 13 documents
///   migrate unchanged, off; the defaults are not written, so documents keep
///   their shape (and their render keys).
/// - 15: adds the post-crop vignette's style,
///   `adjustments.effects.vignette_style` (#197): `"exposure"` (a
///   scene-linear exposure offset, the default and not written) or
///   `"paint"` (#189's display-referred vignette). Schema 14 documents with
///   a non-zero `effects.vignette` migrate to `"paint"`, so they keep their
///   look (#199); the rest migrate unchanged. Older builds must not load
///   these documents, since they would paint an exposure vignette.
/// - 16: widens the vignettes' amounts, `adjustments.lens.vignetting` and
///   `adjustments.effects.vignette`, from `-100..=100` to `-200..=200`
///   (#204; 2 EV per 100 as before, so values within ±100 render as they
///   did). Older builds must not load these documents, since they would
///   clamp an amount beyond 100 to 100. Schema 15 documents migrate with
///   their amounts clamped to ±100, the range schema 15 read them in, so a
///   hand-written larger value keeps the look it had; documents keep their
///   shape (and their render keys).
/// - 17: adds masked local adjustments, `adjustments.masks` (#198): linear
///   and radial masks in the as-shot frame with their own Exposure,
///   Contrast, Highlights, Shadows and Saturation (see [`Mask`]). Older
///   builds must not load these documents, since dropping the masks would
///   change the picture. Schema 16 documents migrate unchanged (a stray
///   `masks` is dropped); an empty list is not written, so documents keep
///   their shape (and their render keys).
/// - 18: adds Lens ▸ Defringe (#173),
///   `adjustments.lens.defringe_{purple,green}_{amount,hue_min,hue_max}`:
///   the spatial stage's pre-pass that removes axial purple and green
///   fringes (processes 6 and later, see [`LensAdjustments`]). Older builds
///   must not load these documents, since dropping it would change the
///   picture. Schema 17 documents migrate unchanged, off (a stray
///   `lens.defringe_*` is dropped); the defaults are not written, so
///   documents keep their shape (and their render keys).
///
/// - 19: adds the Tone Curve (#248), `adjustments.tone_curve`: the
///   parametric curve's `highlights`, `lights`, `darks` and `shadows`
///   (`-100..=100`) and its `shadow_split`, `midtone_split` and
///   `highlight_split` (percent), and the point curves `point`, `red`,
///   `green` and `blue` (`[input, output]` pairs in `0..=255`), in
///   Lightroom's units (see [`ToneCurveAdjustments`]). It applies under
///   every process, after the LUT. Older builds must not load these
///   documents, since dropping the curve would change the picture. Schema
///   18 documents migrate unchanged, without a curve (a stray `tone_curve`
///   is dropped); the defaults are not written, so documents keep their
///   shape (and their render keys).
/// - 20: adds the Colour Mixer and Calibration (#249),
///   `adjustments.color_mixer.{red,orange,yellow,green,aqua,blue,purple,
///   magenta}_{hue,saturation,luminance}` and
///   `adjustments.calibration.{red,green,blue}_{hue,saturation}` and
///   `shadows_tint` (every process, see [`ColorMixerAdjustments`] and
///   [`CalibrationAdjustments`]). Older builds must not load these
///   documents, since dropping them would change the picture. Schema 19
///   documents migrate unchanged, neutral (a stray `color_mixer` or
///   `calibration` is dropped); neutral values are not written, so
///   documents keep their shape (and their render keys).
/// - 21: adds the camera profile (#254), `adjustments.profile.{name,
///   hash}`: a DCP chosen by name, and by the SHA-256 of its file when it
///   was chosen from one (see [`ProfileAdjustments`]). Older builds must
///   not load these documents, since dropping the profile would change the
///   picture. Schema 20 documents migrate unchanged, without a profile (a
///   stray `profile` is dropped); no profile is not written, so documents
///   keep their shape (and their render keys).
/// - 22: adds film grain (#265), `adjustments.effects.{grain_amount,
///   grain_size,grain_roughness}` (every process, see
///   [`EffectsAdjustments`]). Older builds must not load these documents,
///   since dropping the grain would change the picture. Schema 21
///   documents migrate unchanged, without grain (a stray `grain_*` in
///   `effects` is dropped); the defaults are not written, so documents
///   keep their shape (and their render keys).
/// - 23: adds Colour Grading (#267),
///   `adjustments.color_grading.{shadow,midtone,highlight,global}_{hue,
///   saturation,luminance}`, `blending` and `balance`, in Lightroom's
///   units (see [`ColorGradingAdjustments`]). It applies under every
///   process, after the Tone Curve. Older builds must not load these
///   documents, since dropping the grade would change the picture. Older
///   documents migrate unchanged, neutral (a stray `color_grading` is
///   dropped); the defaults are not written, so documents keep their shape
///   (and their render keys).
/// - 24: adds the explicit unnamed profile choice (#293),
///   `adjustments.profile.embedded`: `true` for the profile a DNG embeds
///   (*Embedded*), `false` for none, Lysarkiv's own colour (*None*), absent for
///   no choice, which renders as *Embedded* (see [`ProfileAdjustments`]).
///   Older builds must not load these documents, since dropping *None*
///   would bring the embedded profile back. Older documents migrate
///   unchanged, without a choice (a stray `embedded` is dropped); no
///   choice is not written, so documents keep their shape (and their
///   render keys).
/// - 25: adds Detail ▸ Noise Reduction (#321),
///   `adjustments.detail.{noise_luminance,noise_luminance_detail,
///   noise_luminance_contrast,noise_color,noise_color_detail,
///   noise_color_smoothness}` (see [`DetailAdjustments`]). They render from
///   process 17; earlier processes keep their automatic colour noise
///   reduction. Older builds must not load these documents, since dropping
///   the fields would change the picture, also when pasted onto a photo on
///   an older process and later updated. Older documents migrate
///   unchanged, at the defaults (a stray `noise_*` in `detail` is
///   dropped); the defaults are not written, so documents keep their shape
///   (and their render keys).
/// - 26: widens the lens vignetting correction's amount,
///   `adjustments.lens.vignetting`, from `-200..=200` to `-400..=400`
///   (#384; 2 EV per 100 as before, so values within ±200 render as they
///   did). The post-crop vignette keeps `-200..=200`. Older builds must not
///   load these documents, since they would clamp an amount beyond 200 to
///   200. Schema 25 documents migrate with the amount clamped to ±200, the
///   range schema 25 read it in, so a hand-written larger value keeps the
///   look it had; documents keep their shape (and their render keys).
///
/// Steps 3–5 of #198 add to the masks without a bump: the mask edits Temp,
/// Tint, Texture and Clarity (absent while 0), and brush masks (`"kind":
/// "brush"` with their `strokes`), which a build before step 5 rejects as
/// an unknown kind.
/// Schema 28 adds Develop section switches. All sections are on in older
/// documents. Schema 27 is reserved for #368.
/// Schema 29 adds a film look, `adjustments.film` (#478; see
/// [`FilmLook`]): the film model, the stock, paper, table and presets by
/// SHA-256 and name, and the Film settings. Older builds must not load
/// these documents, since dropping the film look would lose it on re-save.
/// Older documents migrate unchanged, without a film look (a stray `film`
/// is dropped); no film look is not written, so documents keep their shape
/// (and their render keys).
pub const SETTINGS_SCHEMA_VERSION: u32 = 29;

/// The complete nondestructive develop state of one photo.
///
/// `process_version` is per-photo state, not an adjustment: copy, paste,
/// presets, and sync transfer [`Adjustments`] only, so a target photo always
/// keeps its own process. Only an explicit full reset
/// ([`EditDocument::reset_all`](crate::EditDocument::reset_all)) or Update to
/// Current Process
/// ([`EditDocument::update_to_latest_process`](crate::EditDocument::update_to_latest_process),
/// the `develop.update_process` command) moves a photo to
/// [`ProcessVersion::LATEST`].
///
/// `guides` are guided perspective's guides (#136): kept with the edit and
/// its history, but not an adjustment either. They never render (they are
/// not in [`Self::render_key`] or [`Self::to_edit_parameters`]) and never
/// transfer.
#[derive(Clone, Debug, PartialEq)]
pub struct DevelopSettings {
    pub process_version: ProcessVersion,
    pub adjustments: Adjustments,
    pub guides: PerspectiveGuides,
}

impl Default for DevelopSettings {
    /// Neutral adjustments under the latest process: the state of a new
    /// photo and the result of a full reset.
    fn default() -> Self {
        Self {
            process_version: ProcessVersion::LATEST,
            adjustments: Adjustments::default(),
            guides: PerspectiveGuides::default(),
        }
    }
}

/// Transferable adjustment values, grouped by develop section.
///
/// Every group uses `#[serde(default)]`, so documents written before a field
/// existed load with that field's neutral value, and unknown fields written
/// by experiments are ignored.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Adjustments {
    /// The camera profile (#254). Omitted while there is none.
    #[serde(skip_serializing_if = "ProfileAdjustments::is_default")]
    pub profile: ProfileAdjustments,
    /// Omitted while As Shot, so As Shot documents (and their render keys)
    /// are unchanged from schema 1.
    #[serde(skip_serializing_if = "WhiteBalanceAdjustments::is_as_shot")]
    pub white_balance: WhiteBalanceAdjustments,
    pub light: LightAdjustments,
    /// Vibrance and saturation (#56). Omitted while neutral.
    #[serde(skip_serializing_if = "ColorAdjustments::is_neutral")]
    pub color: ColorAdjustments,
    /// The Colour Mixer (#249). Omitted while neutral.
    #[serde(skip_serializing_if = "ColorMixerAdjustments::is_default")]
    pub color_mixer: ColorMixerAdjustments,
    /// The Tone Curve (#248). Omitted while it is the default.
    #[serde(skip_serializing_if = "ToneCurveAdjustments::is_default")]
    pub tone_curve: ToneCurveAdjustments,
    /// Colour Grading (#267). Omitted while it is the default.
    #[serde(skip_serializing_if = "ColorGradingAdjustments::is_default")]
    pub color_grading: ColorGradingAdjustments,
    /// Black & white (#130). Omitted while off with a neutral mix.
    #[serde(skip_serializing_if = "BlackWhiteAdjustments::is_default")]
    pub black_white: BlackWhiteAdjustments,
    /// A film look (#478). Omitted while there is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub film: Option<FilmLook>,
    /// A 3D LUT look (#81). Omitted while there is none at the defaults.
    #[serde(skip_serializing_if = "LutAdjustments::is_default")]
    pub lut: LutAdjustments,
    /// Sharpening (#127). Omitted while default.
    #[serde(skip_serializing_if = "DetailAdjustments::is_default")]
    pub detail: DetailAdjustments,
    /// Lens ▸ Vignetting (#189), process 10. Omitted while off at the
    /// default shape.
    #[serde(skip_serializing_if = "LensAdjustments::is_default")]
    pub lens: LensAdjustments,
    /// Effects (#189): the post-crop vignette. Omitted while off at the
    /// default shape.
    #[serde(skip_serializing_if = "EffectsAdjustments::is_default")]
    pub effects: EffectsAdjustments,
    /// Calibration (#249). Omitted while neutral.
    #[serde(skip_serializing_if = "CalibrationAdjustments::is_default")]
    pub calibration: CalibrationAdjustments,
    /// Framing: crop, straighten, quarter turns and flip. See
    /// [`Geometry`] for the coordinate system. Omitted from the document
    /// while it is the as-shot default, so unframed documents and their
    /// render keys look exactly as before the field existed.
    #[serde(skip_serializing_if = "Geometry::is_default")]
    pub geometry: Geometry,
    /// Spot removal (#131), in blending order, at most
    /// [`image_domain::MAX_SPOTS`]. Omitted while empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub spots: Vec<Spot>,
    /// Masked local adjustments (#198), in application order, at most
    /// [`image_domain::MAX_MASKS`]. Omitted while empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub masks: Vec<Mask>,
    /// Headings temporarily bypassed when rendering this edit.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub disabled_sections: BTreeSet<SectionSwitch>,
}

/// How the White Balance section chooses the photo's white balance.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhiteBalanceMode {
    /// The camera's recorded multipliers (resolved per photo).
    #[default]
    AsShot,
    /// An estimate from the photo itself (resolved per photo).
    Auto,
    Daylight,
    Cloudy,
    Shade,
    Tungsten,
    Fluorescent,
    Flash,
    /// The stored temperature and tint, from a slider or the eyedropper.
    Custom,
}

impl WhiteBalanceMode {
    /// Every mode, in menu order.
    pub const ALL: [Self; 9] = [
        Self::AsShot,
        Self::Auto,
        Self::Daylight,
        Self::Cloudy,
        Self::Shade,
        Self::Tungsten,
        Self::Fluorescent,
        Self::Flash,
        Self::Custom,
    ];

    /// The camera-independent preset this mode stands for, if any.
    pub const fn preset(self) -> Option<WhiteBalancePreset> {
        match self {
            Self::Daylight => Some(WhiteBalancePreset::Daylight),
            Self::Cloudy => Some(WhiteBalancePreset::Cloudy),
            Self::Shade => Some(WhiteBalancePreset::Shade),
            Self::Tungsten => Some(WhiteBalancePreset::Tungsten),
            Self::Fluorescent => Some(WhiteBalancePreset::Fluorescent),
            Self::Flash => Some(WhiteBalancePreset::Flash),
            Self::AsShot | Self::Auto | Self::Custom => None,
        }
    }

    /// Whether the values are resolved per photo rather than stored.
    pub const fn is_per_photo(self) -> bool {
        matches!(self, Self::AsShot | Self::Auto)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::AsShot => "As Shot",
            Self::Auto => "Auto",
            Self::Custom => "Custom",
            Self::Daylight => "Daylight",
            Self::Cloudy => "Cloudy",
            Self::Shade => "Shade",
            Self::Tungsten => "Tungsten",
            Self::Fluorescent => "Fluorescent",
            Self::Flash => "Flash",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.label() == label)
    }
}

/// The White Balance section (#59): a mode plus, for presets and Custom,
/// a temperature (kelvin) and tint relative to the camera's own colour
/// response. As Shot and Auto are resolved per photo, so copying them to
/// another photo means "that photo's own"; presets and Custom transfer as
/// values.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WhiteBalanceAdjustments {
    pub mode: WhiteBalanceMode,
    /// Kelvin; ignored (and stored neutral) while the mode is per photo.
    pub temperature_k: f32,
    /// Green (+) to magenta (−); ignored while the mode is per photo.
    pub tint: f32,
}

impl WhiteBalanceAdjustments {
    /// The values stored while the mode is per photo, and the registry
    /// defaults of the temperature and tint sliders.
    pub const NEUTRAL_TEMPERATURE_K: f32 = 5500.0;
    pub const NEUTRAL_TINT: f32 = 0.0;

    pub fn is_as_shot(&self) -> bool {
        self.mode == WhiteBalanceMode::AsShot
    }

    /// The section set to `mode`, with a preset's values (rounded to the
    /// slider precision) or neutral values for As Shot and Auto. `Custom`
    /// keeps the current values.
    pub fn with_mode(self, mode: WhiteBalanceMode) -> Self {
        match mode.preset() {
            Some(preset) => Self::custom_values(mode, preset.temperature_tint()),
            None if mode.is_per_photo() => Self {
                mode,
                ..Self::default()
            },
            None => Self { mode, ..self },
        }
    }

    /// A custom white balance, rounded to the slider precision.
    pub fn custom(values: TemperatureTint) -> Self {
        Self::custom_values(WhiteBalanceMode::Custom, values)
    }

    fn custom_values(mode: WhiteBalanceMode, values: TemperatureTint) -> Self {
        let values = values.clamped();
        Self {
            mode,
            temperature_k: values.temperature_k.round(),
            tint: values.tint.round(),
        }
    }

    /// The render-facing white balance.
    pub fn white_balance(&self) -> WhiteBalance {
        match self.mode {
            WhiteBalanceMode::AsShot => WhiteBalance::AsShot,
            WhiteBalanceMode::Auto => WhiteBalance::Auto,
            _ => WhiteBalance::Custom(TemperatureTint::new(self.temperature_k, self.tint)),
        }
    }

    /// Per-photo modes store neutral values and presets their own, so equal
    /// white balances serialize (and render-key) equally.
    fn canonical(self) -> Self {
        match self.mode {
            WhiteBalanceMode::Custom => self,
            mode => Self::default().with_mode(mode),
        }
    }
}

impl Default for WhiteBalanceAdjustments {
    fn default() -> Self {
        Self {
            mode: WhiteBalanceMode::AsShot,
            temperature_k: Self::NEUTRAL_TEMPERATURE_K,
            tint: Self::NEUTRAL_TINT,
        }
    }
}

/// The Light section. The tone controls (#56) are each `-100..=100`,
/// neutral at 0, and omitted from the document while neutral, so documents
/// without them keep their shape and render keys.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LightAdjustments {
    /// Scene-linear exposure in stops.
    pub exposure_ev: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub contrast: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub highlights: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub shadows: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub whites: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub blacks: f32,
}

impl Default for LightAdjustments {
    fn default() -> Self {
        Self {
            exposure_ev: 0.0,
            contrast: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            whites: 0.0,
            blacks: 0.0,
        }
    }
}

/// The Colour section (#56): vibrance and saturation, each `-100..=100`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColorAdjustments {
    #[serde(skip_serializing_if = "is_neutral")]
    pub vibrance: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub saturation: f32,
}

impl ColorAdjustments {
    pub fn is_neutral(&self) -> bool {
        *self == Self::default()
    }
}

fn is_neutral(value: &f32) -> bool {
    *value == 0.0
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// The Black & White section (#130): whether the photo is converted to
/// black and white, and how much each hue contributes to the grey, each
/// `-100..=100` (0 neutral, ±100 four stops brighter or darker). The mix is
/// kept while the conversion is off, so turning it back on restores it. A
/// filter preset ([`BlackWhiteFilter`]) is not stored: it only sets the
/// mix, and the photo's filter is whichever preset matches its mix.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BlackWhiteAdjustments {
    #[serde(skip_serializing_if = "is_false")]
    pub enabled: bool,
    #[serde(skip_serializing_if = "is_neutral")]
    pub red: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub orange: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub yellow: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub green: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub aqua: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub blue: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub purple: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub magenta: f32,
}

impl BlackWhiteAdjustments {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The mix in [`image_domain::MIX_HUES`] order.
    pub fn mix(&self) -> [f32; 8] {
        [
            self.red,
            self.orange,
            self.yellow,
            self.green,
            self.aqua,
            self.blue,
            self.purple,
            self.magenta,
        ]
    }

    /// Replaces the mix, in [`image_domain::MIX_HUES`] order.
    pub fn set_mix(&mut self, mix: [f32; 8]) {
        [
            self.red,
            self.orange,
            self.yellow,
            self.green,
            self.aqua,
            self.blue,
            self.purple,
            self.magenta,
        ] = mix;
    }

    /// The conversion on, with `filter`'s mix.
    pub fn with_filter(filter: BlackWhiteFilter) -> Self {
        let mut adjustments = Self {
            enabled: true,
            ..Self::default()
        };
        adjustments.set_mix(filter.mix());
        adjustments
    }

    /// The filter preset whose mix this is, if any.
    pub fn filter(&self) -> Option<BlackWhiteFilter> {
        BlackWhiteFilter::matching(&self.mix())
    }

    /// The render-facing conversion.
    pub fn black_white(&self) -> BlackWhite {
        BlackWhite {
            enabled: self.enabled,
            mix: self.mix(),
        }
    }
}

/// The Colour Mixer (#249): each of the eight hue bands' Hue, Saturation
/// and Luminance, in `-100..=100` (0 neutral), stored 1:1 with Lightroom's
/// `HueAdjustment*`, `SaturationAdjustment*` and `LuminanceAdjustment*`.
/// Skipped while black & white is on (its mix takes the mixer's place).
/// Neutral values are not written.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColorMixerAdjustments {
    #[serde(skip_serializing_if = "is_neutral")]
    pub red_hue: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub red_saturation: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub red_luminance: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub orange_hue: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub orange_saturation: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub orange_luminance: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub yellow_hue: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub yellow_saturation: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub yellow_luminance: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub green_hue: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub green_saturation: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub green_luminance: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub aqua_hue: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub aqua_saturation: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub aqua_luminance: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub blue_hue: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub blue_saturation: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub blue_luminance: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub purple_hue: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub purple_saturation: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub purple_luminance: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub magenta_hue: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub magenta_saturation: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub magenta_luminance: f32,
}

impl ColorMixerAdjustments {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The bands' Hue, in [`image_domain::MIX_HUES`] order.
    pub fn hue(&self) -> [f32; 8] {
        [
            self.red_hue,
            self.orange_hue,
            self.yellow_hue,
            self.green_hue,
            self.aqua_hue,
            self.blue_hue,
            self.purple_hue,
            self.magenta_hue,
        ]
    }

    /// The bands' Saturation, in [`image_domain::MIX_HUES`] order.
    pub fn saturation(&self) -> [f32; 8] {
        [
            self.red_saturation,
            self.orange_saturation,
            self.yellow_saturation,
            self.green_saturation,
            self.aqua_saturation,
            self.blue_saturation,
            self.purple_saturation,
            self.magenta_saturation,
        ]
    }

    /// The bands' Luminance, in [`image_domain::MIX_HUES`] order.
    pub fn luminance(&self) -> [f32; 8] {
        [
            self.red_luminance,
            self.orange_luminance,
            self.yellow_luminance,
            self.green_luminance,
            self.aqua_luminance,
            self.blue_luminance,
            self.purple_luminance,
            self.magenta_luminance,
        ]
    }

    /// The render-facing mixer.
    pub fn mixer(&self) -> ColourMixer {
        ColourMixer {
            hue: self.hue(),
            saturation: self.saturation(),
            luminance: self.luminance(),
        }
    }
}

/// Colour Grading (#267): the Shadows, Midtones, Highlights and Global
/// ranges' Hue (`0..=360` degrees), Saturation (`0..=100`) and Luminance
/// (`-100..=100`), with Blending (`0..=100`, default 50) and Balance
/// (`-100..=100`), stored 1:1 with Lightroom's `SplitToning*` and
/// `ColorGrade*` values. The defaults are not written.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColorGradingAdjustments {
    #[serde(skip_serializing_if = "is_zero")]
    pub shadow_hue: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub shadow_saturation: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub shadow_luminance: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub midtone_hue: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub midtone_saturation: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub midtone_luminance: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub highlight_hue: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub highlight_saturation: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub highlight_luminance: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub global_hue: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub global_saturation: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub global_luminance: f32,
    #[serde(skip_serializing_if = "is_default_grading_blending")]
    pub blending: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub balance: f32,
}

impl Default for ColorGradingAdjustments {
    fn default() -> Self {
        Self {
            shadow_hue: 0.0,
            shadow_saturation: 0.0,
            shadow_luminance: 0.0,
            midtone_hue: 0.0,
            midtone_saturation: 0.0,
            midtone_luminance: 0.0,
            highlight_hue: 0.0,
            highlight_saturation: 0.0,
            highlight_luminance: 0.0,
            global_hue: 0.0,
            global_saturation: 0.0,
            global_luminance: 0.0,
            blending: ColourGrading::NEUTRAL.blending,
            balance: 0.0,
        }
    }
}

fn is_default_grading_blending(value: &f32) -> bool {
    *value == ColourGrading::NEUTRAL.blending
}

impl ColorGradingAdjustments {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The render-facing grade.
    pub fn grading(&self) -> ColourGrading {
        let range = |hue, saturation, luminance| GradeRange {
            hue,
            saturation,
            luminance,
        };
        ColourGrading {
            shadows: range(
                self.shadow_hue,
                self.shadow_saturation,
                self.shadow_luminance,
            ),
            midtones: range(
                self.midtone_hue,
                self.midtone_saturation,
                self.midtone_luminance,
            ),
            highlights: range(
                self.highlight_hue,
                self.highlight_saturation,
                self.highlight_luminance,
            ),
            global: range(
                self.global_hue,
                self.global_saturation,
                self.global_luminance,
            ),
            blending: self.blending,
            balance: self.balance,
        }
    }
}

/// Calibration (#249): the red, green and blue primaries' Hue and
/// Saturation and the Shadows' Tint, in `-100..=100` (0 neutral), stored
/// 1:1 with Lightroom's `RedHue` … `BlueSaturation` and `ShadowTint`.
/// Neutral values are not written.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CalibrationAdjustments {
    #[serde(skip_serializing_if = "is_neutral")]
    pub shadows_tint: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub red_hue: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub red_saturation: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub green_hue: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub green_saturation: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub blue_hue: f32,
    #[serde(skip_serializing_if = "is_neutral")]
    pub blue_saturation: f32,
}

impl CalibrationAdjustments {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The render-facing calibration.
    pub fn calibration(&self) -> Calibration {
        Calibration {
            red_hue: self.red_hue,
            red_saturation: self.red_saturation,
            green_hue: self.green_hue,
            green_saturation: self.green_saturation,
            blue_hue: self.blue_hue,
            blue_saturation: self.blue_saturation,
            shadows_tint: self.shadows_tint,
        }
    }
}

/// The camera profile (#254): a DCP's colour (its matrices, HueSatMap,
/// LookTable and tone curve) instead of the process's own. It is named,
/// so a preset, a paste or a Lightroom import that says "Adobe Standard"
/// finds each camera's own file; `hash` (the SHA-256 of the DCP, as
/// lower-case hex) says which file was chosen, and wins while that file
/// is for the photo's camera. A photo whose camera has no such profile
/// renders without one (see [`DevelopSettings::render_key_for`]) and keeps
/// the choice, so the colour comes back with the file.
///
/// Without a name, process 14 and later render a LinearRaw DNG with the
/// profile it embeds (#284). `embedded` says whether that is chosen (#293):
/// `Some(true)` for *Embedded*, `Some(false)` for *None* (Lysarkiv's own
/// colour: without the embedded profile, but still with the file's
/// `ProfileGainTableMap`, so not process 13's render), and `None` for no
/// choice,
/// which renders as *Embedded*, so edits written before the choice existed
/// render as they did. A photo without an embedded profile renders without
/// one either way.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileAdjustments {
    /// The profile's name (`ProfileName`); empty for none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// The chosen file's SHA-256; empty when chosen by name only.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hash: String,
    /// Without a name: whether the profile a DNG embeds is chosen (#293);
    /// `None` for no choice. Always `None` with a name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub embedded: Option<bool>,
}

impl ProfileAdjustments {
    /// The longest name kept.
    pub const MAX_NAME_CHARS: usize = 256;

    pub fn is_default(&self) -> bool {
        self.name.is_empty() && self.embedded.is_none()
    }

    /// The profile named `name`, whichever file the camera has.
    pub fn named(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            ..Self::default()
        }
        .canonical()
    }

    /// The profile `name` from the file whose SHA-256 is `hash`.
    pub fn from_file(name: &str, hash: &str) -> Self {
        Self {
            name: name.to_owned(),
            hash: hash.to_owned(),
            embedded: None,
        }
        .canonical()
    }

    /// *Embedded* chosen (#293): the profile the DNG embeds, where its
    /// process renders with one.
    pub fn embedded() -> Self {
        Self {
            embedded: Some(true),
            ..Self::default()
        }
    }

    /// *None* chosen (#293): Lysarkiv's own colour, even for a DNG that embeds
    /// a profile.
    pub fn none() -> Self {
        Self {
            embedded: Some(false),
            ..Self::default()
        }
    }

    /// Whether *None* is chosen (#293).
    pub fn is_none(&self) -> bool {
        self.name.is_empty() && self.embedded == Some(false)
    }

    /// Whether the profile a DNG embeds may render (#284): nothing named
    /// and *None* not chosen.
    pub fn allows_embedded(&self) -> bool {
        self.name.is_empty() && self.embedded != Some(false)
    }

    /// The render-facing choice; `None` without a profile.
    pub fn choice(&self) -> Option<ProfileChoice> {
        (!self.name.is_empty()).then(|| ProfileChoice::new(&self.name, &self.hash))
    }

    /// The name trimmed and bounded, the hash lower-case; a hash that is
    /// not a SHA-256 is dropped (the name still finds the profile), and no
    /// name has no hash; a name has no unnamed choice.
    pub(crate) fn canonical(mut self) -> Self {
        let name = self.name.trim();
        self.name = name.chars().take(Self::MAX_NAME_CHARS).collect();
        self.hash.make_ascii_lowercase();
        let valid = self.hash.len() == 64 && self.hash.bytes().all(|b| b.is_ascii_hexdigit());
        if !valid || self.name.is_empty() {
            self.hash.clear();
        }
        if !self.name.is_empty() {
            self.embedded = None;
        }
        self
    }
}

/// The LUT section (#81): a 3D LUT imported into the catalog's LUT library
/// ([`crate::luts`]), how the photo's pixels are encoded for it and how
/// strongly it applies. The LUT is referenced by content (`id`, the SHA-256
/// of its `.cube` file), so a moved or deleted original never changes a
/// photo; `name` is kept so the photo can say which LUT it wants even when
/// the library has lost the file. Such a photo renders without the LUT
/// (see [`DevelopSettings::lut_missing`]) and keeps the reference, so the
/// look comes back with the file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LutAdjustments {
    /// Lower-case hex SHA-256 of the `.cube` file; `None` for no LUT.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The name shown for the LUT (its file name when imported).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// `0..=100` %; 0 renders exactly as without the LUT.
    #[serde(skip_serializing_if = "is_full_strength")]
    pub strength: f32,
    #[serde(skip_serializing_if = "is_display_input")]
    pub input: LutInput,
}

impl Default for LutAdjustments {
    fn default() -> Self {
        Self {
            id: None,
            name: String::new(),
            strength: Self::FULL_STRENGTH,
            input: LutInput::Display,
        }
    }
}

fn is_full_strength(value: &f32) -> bool {
    *value == LutAdjustments::FULL_STRENGTH
}

fn is_display_input(input: &LutInput) -> bool {
    *input == LutInput::Display
}

impl LutAdjustments {
    /// The default (and maximum) strength, in percent.
    pub const FULL_STRENGTH: f32 = 100.0;
    /// The longest name kept.
    pub const MAX_NAME_CHARS: usize = 256;

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The LUT `id` named `name`, at full strength with `input`.
    pub fn with_lut(id: impl Into<String>, name: impl Into<String>, input: LutInput) -> Self {
        Self {
            id: Some(id.into()),
            name: name.into(),
            input,
            ..Self::default()
        }
        .canonical()
    }

    /// The render-facing look: the LUT's table if the library has it
    /// ([`crate::luts::resolve`]), the input and the strength as a
    /// fraction. `None` without a LUT or while its file is missing.
    pub fn look(&self) -> Option<LookLut> {
        let table = crate::luts::resolve(self.id.as_deref()?)?;
        Some(LookLut {
            table,
            input: self.input,
            strength: self.strength / Self::FULL_STRENGTH,
        })
    }

    /// Whether a LUT is chosen but its file is not in any registered
    /// library, so the photo renders without it.
    pub fn is_missing(&self) -> bool {
        self.id
            .as_deref()
            .is_some_and(|id| crate::luts::resolve(id).is_none())
    }

    /// No LUT has no name, strength or input; a name is bounded.
    fn canonical(mut self) -> Self {
        match &self.id {
            None => self = Self::default(),
            Some(_) => {
                if self.name.chars().count() > Self::MAX_NAME_CHARS {
                    self.name = self.name.chars().take(Self::MAX_NAME_CHARS).collect();
                }
            }
        }
        self
    }
}

/// The Detail section (#127): sharpening by the spatial stage of processes
/// that have one (6 and later), and its Presence controls, Texture and
/// Clarity (#128) with, from process 9, Texture's Threshold and Clarity's
/// Size (#172). The defaults are that stage's fixed sharpening with
/// Texture and Clarity off, so they render exactly as before the controls
/// existed, and are omitted from the document. Noise Reduction (#321,
/// schema 25) renders from process 17; its defaults are processes 6 to
/// 16's automatic colour noise reduction with no luminance noise
/// reduction. See [`SharpeningControls`], [`PresenceControls`] and
/// [`NoiseReductionControls`] for what each control does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DetailAdjustments {
    /// `0..=150`.
    #[serde(skip_serializing_if = "is_default_amount")]
    pub sharpen_amount: f32,
    /// Image pixels, `0.5..=3.0`.
    #[serde(skip_serializing_if = "is_default_radius")]
    pub sharpen_radius: f32,
    /// `0..=100`.
    #[serde(skip_serializing_if = "is_default_detail")]
    pub sharpen_detail: f32,
    /// `0..=100`.
    #[serde(skip_serializing_if = "is_default_masking")]
    pub sharpen_masking: f32,
    /// `-100..=100`.
    #[serde(skip_serializing_if = "is_zero")]
    pub texture: f32,
    /// `-100..=100`.
    #[serde(skip_serializing_if = "is_zero")]
    pub clarity: f32,
    /// `0..=100`, process 9 and later.
    #[serde(skip_serializing_if = "is_default_texture_threshold")]
    pub texture_threshold: f32,
    /// `0..=100`, process 9 and later.
    #[serde(skip_serializing_if = "is_default_clarity_size")]
    pub clarity_size: f32,
    /// `0..=100`, process 17 and later; 0 is off.
    #[serde(skip_serializing_if = "is_zero")]
    pub noise_luminance: f32,
    /// `0..=100`, process 17 and later.
    #[serde(skip_serializing_if = "is_default_noise_luminance_detail")]
    pub noise_luminance_detail: f32,
    /// `0..=100`, process 17 and later.
    #[serde(skip_serializing_if = "is_zero")]
    pub noise_luminance_contrast: f32,
    /// `0..=100`, process 17 and later; 25 is the automatic level, 0 off.
    #[serde(skip_serializing_if = "is_default_noise_color")]
    pub noise_color: f32,
    /// `0..=100`, process 17 and later.
    #[serde(skip_serializing_if = "is_default_noise_color_detail")]
    pub noise_color_detail: f32,
    /// `0..=100`, process 17 and later.
    #[serde(skip_serializing_if = "is_default_noise_color_smoothness")]
    pub noise_color_smoothness: f32,
}

impl DetailAdjustments {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The render-facing sharpening controls.
    pub fn sharpening(&self) -> SharpeningControls {
        SharpeningControls {
            amount: self.sharpen_amount,
            radius: self.sharpen_radius,
            detail: self.sharpen_detail,
            masking: self.sharpen_masking,
        }
    }

    /// The render-facing Texture and Clarity controls.
    pub fn presence(&self) -> PresenceControls {
        PresenceControls {
            texture: self.texture,
            clarity: self.clarity,
            texture_threshold: self.texture_threshold,
            clarity_size: self.clarity_size,
        }
    }

    /// The render-facing Noise Reduction controls (#321).
    pub fn noise_reduction(&self) -> NoiseReductionControls {
        NoiseReductionControls {
            luminance: self.noise_luminance,
            luminance_detail: self.noise_luminance_detail,
            luminance_contrast: self.noise_luminance_contrast,
            colour: self.noise_color,
            colour_detail: self.noise_color_detail,
            colour_smoothness: self.noise_color_smoothness,
        }
    }
}

impl Default for DetailAdjustments {
    fn default() -> Self {
        let SharpeningControls {
            amount,
            radius,
            detail,
            masking,
        } = SharpeningControls::DEFAULT;
        Self {
            sharpen_amount: amount,
            sharpen_radius: radius,
            sharpen_detail: detail,
            sharpen_masking: masking,
            texture: PresenceControls::DEFAULT.texture,
            clarity: PresenceControls::DEFAULT.clarity,
            texture_threshold: PresenceControls::DEFAULT.texture_threshold,
            clarity_size: PresenceControls::DEFAULT.clarity_size,
            noise_luminance: NoiseReductionControls::DEFAULT.luminance,
            noise_luminance_detail: NoiseReductionControls::DEFAULT.luminance_detail,
            noise_luminance_contrast: NoiseReductionControls::DEFAULT.luminance_contrast,
            noise_color: NoiseReductionControls::DEFAULT.colour,
            noise_color_detail: NoiseReductionControls::DEFAULT.colour_detail,
            noise_color_smoothness: NoiseReductionControls::DEFAULT.colour_smoothness,
        }
    }
}

/// Lens ▸ Vignetting (#189): process 10's manual lens vignetting
/// correction, on top of any profile the RAW embeds. Off (an amount of 0)
/// by default, at a circular, gradual shape centred on the sensor. See
/// [`LensVignetting`] for what each control does. Lens ▸ Defringe (#173,
/// schema 18) removes axial purple and green fringes, off (amounts of 0)
/// by default; see [`DefringeControls`]. (The rest of the Lens section,
/// the profile switch and Distortion, is stored in
/// [`Adjustments::geometry`] since it frames the photo.)
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LensAdjustments {
    /// `-100..=100`; positive brightens the corners.
    #[serde(skip_serializing_if = "is_zero")]
    pub vignetting: f32,
    /// `0..=100`.
    #[serde(skip_serializing_if = "is_default_lens_midpoint")]
    pub vignetting_midpoint: f32,
    /// `0..=100`.
    #[serde(skip_serializing_if = "is_zero")]
    pub vignetting_hardness: f32,
    /// `0..=100`; 100 is a circle.
    #[serde(skip_serializing_if = "is_default_lens_roundness")]
    pub vignetting_roundness: f32,
    /// `-100..=100` % of the half-width, across the photo as shot.
    #[serde(skip_serializing_if = "is_zero")]
    pub vignetting_x: f32,
    /// `-100..=100` % of the half-height, down the photo as shot.
    #[serde(skip_serializing_if = "is_zero")]
    pub vignetting_y: f32,
    /// `0..=20`; 0 leaves purple fringes.
    #[serde(skip_serializing_if = "is_zero")]
    pub defringe_purple_amount: f32,
    /// Degrees `0..=360` of the hexcone hue.
    #[serde(skip_serializing_if = "is_default_purple_hue_min")]
    pub defringe_purple_hue_min: f32,
    #[serde(skip_serializing_if = "is_default_purple_hue_max")]
    pub defringe_purple_hue_max: f32,
    /// `0..=20`; 0 leaves green fringes.
    #[serde(skip_serializing_if = "is_zero")]
    pub defringe_green_amount: f32,
    #[serde(skip_serializing_if = "is_default_green_hue_min")]
    pub defringe_green_hue_min: f32,
    #[serde(skip_serializing_if = "is_default_green_hue_max")]
    pub defringe_green_hue_max: f32,
}

impl Default for LensAdjustments {
    fn default() -> Self {
        let LensVignetting {
            amount,
            midpoint,
            hardness,
            roundness,
            offset_x,
            offset_y,
        } = LensVignetting::OFF;
        let defringe = DefringeControls::OFF;
        Self {
            vignetting: amount,
            vignetting_midpoint: midpoint,
            vignetting_hardness: hardness,
            vignetting_roundness: roundness,
            vignetting_x: offset_x,
            vignetting_y: offset_y,
            defringe_purple_amount: defringe.purple_amount,
            defringe_purple_hue_min: defringe.purple_hue_min,
            defringe_purple_hue_max: defringe.purple_hue_max,
            defringe_green_amount: defringe.green_amount,
            defringe_green_hue_min: defringe.green_hue_min,
            defringe_green_hue_max: defringe.green_hue_max,
        }
    }
}

impl LensAdjustments {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The render-facing correction.
    pub fn vignetting(&self) -> LensVignetting {
        LensVignetting {
            amount: self.vignetting,
            midpoint: self.vignetting_midpoint,
            hardness: self.vignetting_hardness,
            roundness: self.vignetting_roundness,
            offset_x: self.vignetting_x,
            offset_y: self.vignetting_y,
        }
    }

    /// The render-facing Defringe (#173).
    pub fn defringe(&self) -> DefringeControls {
        DefringeControls {
            purple_amount: self.defringe_purple_amount,
            purple_hue_min: self.defringe_purple_hue_min,
            purple_hue_max: self.defringe_purple_hue_max,
            green_amount: self.defringe_green_amount,
            green_hue_min: self.defringe_green_hue_min,
            green_hue_max: self.defringe_green_hue_max,
        }
    }
}

fn is_default_purple_hue_min(value: &f32) -> bool {
    *value == DefringeControls::OFF.purple_hue_min
}

fn is_default_purple_hue_max(value: &f32) -> bool {
    *value == DefringeControls::OFF.purple_hue_max
}

fn is_default_green_hue_min(value: &f32) -> bool {
    *value == DefringeControls::OFF.green_hue_min
}

fn is_default_green_hue_max(value: &f32) -> bool {
    *value == DefringeControls::OFF.green_hue_max
}

fn is_default_lens_midpoint(value: &f32) -> bool {
    *value == LensVignetting::OFF.midpoint
}

fn is_default_lens_roundness(value: &f32) -> bool {
    *value == LensVignetting::OFF.roundness
}

/// The Effects section (#189): the creative post-crop vignette, relative
/// to the cropped frame, and film grain (#265), under every process. Both
/// are off (an amount of 0) by default. See [`PostCropVignette`] and
/// [`Grain`] for what each control does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EffectsAdjustments {
    /// `-100..=100`; negative darkens the edges.
    #[serde(skip_serializing_if = "is_zero")]
    pub vignette: f32,
    /// `0..=100`.
    #[serde(skip_serializing_if = "is_default_vignette_midpoint")]
    pub vignette_midpoint: f32,
    /// `-100..=100`; 0 is the ellipse through the corners.
    #[serde(skip_serializing_if = "is_zero")]
    pub vignette_roundness: f32,
    /// `0..=100`.
    #[serde(skip_serializing_if = "is_default_vignette_feather")]
    pub vignette_feather: f32,
    /// `0..=100`.
    #[serde(skip_serializing_if = "is_zero")]
    pub vignette_highlights: f32,
    /// How the vignette changes the edges (#197): an exposure offset (the
    /// default, not written) or #189's display-referred paint.
    #[serde(skip_serializing_if = "is_default_vignette_style")]
    pub vignette_style: VignetteStyle,
    /// Film grain (#265): `0..=100`, none at 0.
    #[serde(skip_serializing_if = "is_zero")]
    pub grain_amount: f32,
    /// `0..=100`: the grain's size, 25 by default.
    #[serde(skip_serializing_if = "is_default_grain_size")]
    pub grain_size: f32,
    /// `0..=100`: how irregular (clumped) the grain is, 50 by default.
    #[serde(skip_serializing_if = "is_default_grain_roughness")]
    pub grain_roughness: f32,
}

impl Default for EffectsAdjustments {
    fn default() -> Self {
        let PostCropVignette {
            amount,
            midpoint,
            roundness,
            feather,
            highlights,
            style,
        } = PostCropVignette::OFF;
        let Grain {
            amount: grain_amount,
            size: grain_size,
            roughness: grain_roughness,
        } = Grain::OFF;
        Self {
            vignette: amount,
            vignette_midpoint: midpoint,
            vignette_roundness: roundness,
            vignette_feather: feather,
            vignette_highlights: highlights,
            vignette_style: style,
            grain_amount,
            grain_size,
            grain_roughness,
        }
    }
}

impl EffectsAdjustments {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The render-facing post-crop vignette.
    pub fn vignette(&self) -> PostCropVignette {
        PostCropVignette {
            amount: self.vignette,
            midpoint: self.vignette_midpoint,
            roundness: self.vignette_roundness,
            feather: self.vignette_feather,
            highlights: self.vignette_highlights,
            style: self.vignette_style,
        }
    }

    /// The render-facing film grain (#265).
    pub fn grain(&self) -> Grain {
        Grain {
            amount: self.grain_amount,
            size: self.grain_size,
            roughness: self.grain_roughness,
        }
    }
}

fn is_default_grain_size(value: &f32) -> bool {
    *value == Grain::OFF.size
}

fn is_default_grain_roughness(value: &f32) -> bool {
    *value == Grain::OFF.roughness
}

fn is_default_vignette_midpoint(value: &f32) -> bool {
    *value == PostCropVignette::OFF.midpoint
}

fn is_default_vignette_feather(value: &f32) -> bool {
    *value == PostCropVignette::OFF.feather
}

fn is_default_vignette_style(value: &VignetteStyle) -> bool {
    *value == VignetteStyle::default()
}

fn is_default_amount(value: &f32) -> bool {
    *value == SharpeningControls::DEFAULT.amount
}

fn is_default_radius(value: &f32) -> bool {
    *value == SharpeningControls::DEFAULT.radius
}

fn is_default_detail(value: &f32) -> bool {
    *value == SharpeningControls::DEFAULT.detail
}

fn is_default_masking(value: &f32) -> bool {
    *value == SharpeningControls::DEFAULT.masking
}

fn is_default_texture_threshold(value: &f32) -> bool {
    *value == PresenceControls::DEFAULT.texture_threshold
}

fn is_default_clarity_size(value: &f32) -> bool {
    *value == PresenceControls::DEFAULT.clarity_size
}

fn is_default_noise_luminance_detail(value: &f32) -> bool {
    *value == NoiseReductionControls::DEFAULT.luminance_detail
}

fn is_default_noise_color(value: &f32) -> bool {
    *value == NoiseReductionControls::DEFAULT.colour
}

fn is_default_noise_color_detail(value: &f32) -> bool {
    *value == NoiseReductionControls::DEFAULT.colour_detail
}

fn is_default_noise_color_smoothness(value: &f32) -> bool {
    *value == NoiseReductionControls::DEFAULT.colour_smoothness
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

impl Adjustments {
    /// The render-facing tone controls.
    pub fn tone(&self) -> ToneAdjustments {
        ToneAdjustments {
            contrast: self.light.contrast,
            highlights: self.light.highlights,
            shadows: self.light.shadows,
            whites: self.light.whites,
            blacks: self.light.blacks,
            vibrance: self.color.vibrance,
            saturation: self.color.saturation,
            black_white: self.black_white.black_white(),
            colour_mixer: self.color_mixer.mixer(),
            calibration: self.calibration.calibration(),
        }
    }
}

#[derive(Serialize)]
struct DocumentOut<'a> {
    schema_version: u32,
    process_version: u32,
    adjustments: &'a Adjustments,
    #[serde(skip_serializing_if = "PerspectiveGuides::is_empty")]
    guides: &'a PerspectiveGuides,
}

#[derive(Deserialize)]
struct DocumentIn {
    schema_version: u32,
    #[serde(default)]
    process_version: Option<u32>,
    #[serde(default)]
    adjustments: Adjustments,
    #[serde(default)]
    guides: PerspectiveGuides,
}

/// [`RenderKeyInput::profile_file`] for a profile the camera does not have.
const PROFILE_MISSING: &str = "missing";
/// [`RenderKeyInput::profile_file`] for a profile not read yet.
const PROFILE_PENDING: &str = "pending";

#[derive(Serialize)]
struct RenderKeyInput<'a> {
    process_version: u32,
    adjustments: &'a Adjustments,
    /// The LUT's file is missing (#81), so the photo renders without it:
    /// a different picture, so a different key. Omitted otherwise.
    #[serde(skip_serializing_if = "is_false")]
    lut_missing: bool,
    /// The camera profile (#254) as resolved for the photo's camera: the
    /// file's hash, or `missing` (it renders without one) or `pending`
    /// (not read yet). Omitted without a profile or a camera.
    #[serde(skip_serializing_if = "Option::is_none")]
    profile_file: Option<String>,
    /// Why the film look (#478) renders without the film stage
    /// (`not_available`, `other_model`, `missing`): the same picture as
    /// without one, which a build that renders it must not reuse.
    /// Omitted without a film look and while it renders.
    #[serde(skip_serializing_if = "Option::is_none")]
    film_skipped: Option<&'static str>,
    /// Invalidate cached renders from when a nonzero slider had no effect.
    #[serde(skip_serializing_if = "is_false")]
    film_camera_diffusion: bool,
}

impl DevelopSettings {
    /// The process assumed for a document or legacy record that predates
    /// explicit process versions. It is the process that rendered those edits
    /// when they were written, never [`ProcessVersion::LATEST`], so a future
    /// process cannot silently change them.
    pub const UNVERSIONED_PROCESS: ProcessVersion = ProcessVersion::V1;

    /// Serializes the current schema with explicit schema and process
    /// versions. The output is deterministic for equal settings.
    pub fn encode(&self) -> String {
        serde_json::to_string(&DocumentOut {
            schema_version: SETTINGS_SCHEMA_VERSION,
            process_version: self.process_version.number(),
            adjustments: &self.adjustments,
            guides: &self.guides,
        })
        .expect("develop settings contain only finite numbers and strings")
    }

    /// Loads any supported schema, migrating forward to the current one.
    ///
    /// Missing fields take their neutral defaults, unknown fields are
    /// ignored, a missing process version means
    /// [`Self::UNVERSIONED_PROCESS`], and out-of-range control values are
    /// clamped to the registry range. Newer schemas and unknown processes are
    /// rejected rather than approximated.
    pub fn decode(text: &str) -> Result<Self, SettingsError> {
        let value: serde_json::Value = serde_json::from_str(text)
            .map_err(|error| SettingsError::Malformed(error.to_string()))?;
        let found = value
            .get("schema_version")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| SettingsError::Malformed("missing schema_version".into()))?;
        let found = u32::try_from(found).map_err(|_| SettingsError::UnsupportedSchema(u32::MAX))?;
        if found > SETTINGS_SCHEMA_VERSION {
            return Err(SettingsError::NewerSchema {
                found,
                supported: SETTINGS_SCHEMA_VERSION,
            });
        }
        // 27 is reserved for #368. Its documents may hold fields this build
        // would drop on save, so they are refused rather than read.
        if found < 1 || found == 27 {
            return Err(SettingsError::UnsupportedSchema(found));
        }
        // Forward migrations run here, one schema step at a time on the JSON
        // value, before typed deserialization. Schema 1 is the first
        // document schema; the earlier bare exposure column is migrated by
        // `from_legacy_exposure_ev`.
        let mut value = value;
        if found == 1 {
            value = migrate_1_to_2(value);
        }
        if found <= 2 {
            value = migrate_2_to_3(value);
        }
        if found <= 3 {
            value = migrate_3_to_4(value);
        }
        if found <= 4 {
            value = migrate_4_to_5(value);
        }
        if found <= 5 {
            value = migrate_5_to_6(value);
        }
        if found <= 6 {
            value = migrate_6_to_7(value);
        }
        if found <= 7 {
            value = migrate_7_to_8(value);
        }
        if found <= 8 {
            value = migrate_8_to_9(value);
        }
        if found <= 9 {
            value = migrate_9_to_10(value);
        }
        if found <= 10 {
            value = migrate_10_to_11(value);
        }
        if found <= 11 {
            value = migrate_11_to_12(value);
        }
        if found <= 12 {
            value = migrate_12_to_13(value);
        }
        if found <= 13 {
            value = migrate_13_to_14(value);
        }
        if found <= 14 {
            value = migrate_14_to_15(value);
        }
        if found <= 15 {
            value = migrate_15_to_16(value);
        }
        if found <= 16 {
            value = migrate_16_to_17(value);
        }
        if found <= 17 {
            value = migrate_17_to_18(value);
        }
        if found <= 18 {
            value = migrate_18_to_19(value);
        }
        if found <= 19 {
            value = migrate_19_to_20(value);
        }
        if found <= 20 {
            value = migrate_20_to_21(value);
        }
        if found <= 21 {
            value = migrate_21_to_22(value);
        }
        if found <= 22 {
            value = migrate_22_to_23(value);
        }
        if found <= 23 {
            value = migrate_23_to_24(value);
        }
        if found <= 24 {
            value = migrate_24_to_25(value);
        }
        if found <= 25 {
            value = migrate_25_to_26(value);
        }
        if found <= 26 {
            value["schema_version"] = 28.into();
        }
        if found <= 28 {
            value = migrate_28_to_29(value);
        }
        let document: DocumentIn = serde_json::from_value(value)
            .map_err(|error| SettingsError::Malformed(error.to_string()))?;
        debug_assert_eq!(document.schema_version, SETTINGS_SCHEMA_VERSION);
        let process_version = match document.process_version {
            Some(number) => {
                ProcessVersion::from_number(number).ok_or(SettingsError::UnknownProcess(number))?
            }
            None => Self::UNVERSIONED_PROCESS,
        };
        Self {
            process_version,
            adjustments: document.adjustments,
            guides: document.guides,
        }
        .sanitized()
    }

    /// Migrates the pre-document catalog representation (schema "0": a
    /// single `exposure_ev REAL` column, as written by the catalog/preview
    /// experiment's `edit_state` table) into typed settings. The value is kept
    /// exactly, apart from clamping into the registry range, and is
    /// interpreted by [`Self::UNVERSIONED_PROCESS`].
    pub fn from_legacy_exposure_ev(exposure_ev: f64) -> Result<Self, SettingsError> {
        Self {
            process_version: Self::UNVERSIONED_PROCESS,
            adjustments: Adjustments {
                light: LightAdjustments {
                    exposure_ev: exposure_ev as f32,
                    ..LightAdjustments::default()
                },
                ..Adjustments::default()
            },
            guides: PerspectiveGuides::default(),
        }
        .sanitized()
    }

    /// The validated render-facing projection of these settings.
    pub fn to_edit_parameters(&self) -> Result<EditParameters, SettingsError> {
        let adjustments = self.adjustments.for_render();
        Ok(EditParameters::with_process(
            self.process_version,
            ExposureEv::new(adjustments.light.exposure_ev)?,
        )
        .with_geometry(adjustments.geometry)
        .with_white_balance(adjustments.white_balance.white_balance())
        .with_tone(adjustments.tone())
        .with_sharpening(adjustments.detail.sharpening())
        .with_presence(adjustments.detail.presence())
        .with_noise(adjustments.detail.noise_reduction())
        .with_spots(Spots::new(&adjustments.spots)?)
        .with_lut(adjustments.lut.look())
        .with_curves(adjustments.tone_curve.curves())
        .with_grading(adjustments.color_grading.grading())
        .with_lens_vignetting(adjustments.lens.vignetting())
        .with_defringe(adjustments.lens.defringe())
        .with_post_crop_vignette(adjustments.effects.vignette())
        .with_grain(adjustments.effects.grain())
        .with_masks(local_masks(&adjustments.masks))
        .with_profile(adjustments.profile.choice())
        .with_embedded_profile(adjustments.profile.allows_embedded())
        .with_film(
            adjustments
                .film
                .as_ref()
                .filter(|look| look.status().renders())
                .map(|look| FilmEdit {
                    key: crate::film_key(look),
                }),
        ))
    }

    /// The photo's camera profile (#254) as resolved for `camera_model`,
    /// for the render key: the resolved file's hash, `missing` or (only
    /// without `wait`) `pending`. Without `wait` it never blocks
    /// (`camera_profiles::try_resolve`); with it, it reads the folders and
    /// the file as needed (`camera_profiles::resolve`, worker threads).
    fn profile_file(&self, camera_model: Option<&str>, wait: bool) -> Option<String> {
        if !self.adjustments.section_enabled(SectionSwitch::Profile) {
            return None;
        }
        let choice = self.adjustments.profile.choice()?;
        let camera = camera_model?;
        if wait {
            return Some(match camera_profiles::resolve(choice, camera) {
                Some(resolved) => resolved.hash,
                None => PROFILE_MISSING.to_owned(),
            });
        }
        Some(match camera_profiles::try_resolve(choice, camera) {
            camera_profiles::Lookup::Resolved(resolved) => resolved.hash,
            camera_profiles::Lookup::Missing => PROFILE_MISSING.to_owned(),
            camera_profiles::Lookup::Pending => PROFILE_PENDING.to_owned(),
        })
    }

    /// Whether this build renders the photo's film look (#478), and what
    /// to say if not; `None` without one.
    pub fn film_status(&self) -> Option<FilmStatus> {
        self.adjustments.film.as_ref().map(FilmLook::status)
    }

    /// Whether the photo's LUT (#81) is missing from every registered LUT
    /// library, so it renders without it until the file is back.
    pub fn lut_missing(&self) -> bool {
        self.adjustments.lut.is_missing()
    }

    /// A deterministic digest of everything that affects rendering: the
    /// process version and every adjustment value. Derived artifacts
    /// (previews, developed caches, exports) must include it in their keys so
    /// a process change can never reuse output rendered by another process.
    /// The schema version is deliberately excluded: a pure storage migration
    /// does not change pixels. So are the guides (#136), which only say
    /// where the perspective values came from. A LUT whose file is
    /// missing (#81) renders differently from the same LUT present, so the
    /// key says which. Masks (#198) count only while they render (visible,
    /// with an amount and an edit), without their names. A camera profile
    /// (#254) counts as chosen (its name and hash); see
    /// [`Self::render_key_for`] for the key of a photo whose camera is
    /// known.
    pub fn render_key(&self) -> RenderKey {
        self.render_key_for(None)
    }

    /// [`Self::render_key`] for a photo of `camera_model`: the camera
    /// profile (#254) also counts as resolved for that camera, the file
    /// it renders with (by hash), or missing, or not read yet, so a
    /// profile installed or changed since is a new key. Never waits; "not
    /// read yet" is no lasting identity, so a key kept on disk must come
    /// from [`Self::settled_render_key_for`] or
    /// [`Self::resolved_render_key_for`].
    pub fn render_key_for(&self, camera_model: Option<&str>) -> RenderKey {
        self.key_with(self.profile_file(camera_model, false))
    }

    /// [`Self::render_key_for`] once the photo's camera profile is
    /// resolved (or missing) for `camera_model`; `None` while it is still
    /// being read in the background. Never waits.
    pub fn settled_render_key_for(&self, camera_model: Option<&str>) -> Option<RenderKey> {
        let file = self.profile_file(camera_model, false);
        (file.as_deref() != Some(PROFILE_PENDING)).then(|| self.key_with(file))
    }

    /// [`Self::render_key_for`] with the camera profile resolved, reading
    /// the folders and the file if need be: for worker threads, which
    /// render with that resolution anyway.
    pub fn resolved_render_key_for(&self, camera_model: Option<&str>) -> RenderKey {
        self.key_with(self.profile_file(camera_model, true))
    }

    fn key_with(&self, profile_file: Option<String>) -> RenderKey {
        let mut adjustments = self.adjustments.for_render();
        if !adjustments.masks.is_empty() {
            let masks = rendered_masks(&adjustments.masks);
            adjustments.to_mut().masks = masks;
        }
        let film_skipped = adjustments
            .film
            .as_ref()
            .and_then(|film| film.status().key());
        let canonical = serde_json::to_vec(&RenderKeyInput {
            process_version: self.process_version.number(),
            adjustments: &adjustments,
            lut_missing: adjustments.lut.is_missing(),
            profile_file,
            film_skipped,
            film_camera_diffusion: film_skipped.is_none()
                && adjustments
                    .film
                    .as_ref()
                    .is_some_and(|film| film.diffusion > 0.0),
        })
        .expect("develop settings contain only finite numbers and strings");
        RenderKey(Sha256::digest(canonical).into())
    }

    fn sanitized(mut self) -> Result<Self, SettingsError> {
        for control in CONTROLS {
            let value = control.get(&self.adjustments);
            if !value.is_finite() {
                return Err(SettingsError::NonFiniteValue {
                    control: control.id.as_str(),
                });
            }
            control.store_clamped(&mut self.adjustments, value);
        }
        self.adjustments.geometry = sanitized_geometry(self.adjustments.geometry)?;
        self.adjustments.white_balance = self.adjustments.white_balance.canonical();
        self.guides = self.guides.sanitized();
        self.adjustments.spots = sanitized_spots(&self.adjustments.spots)?;
        self.adjustments.masks = sanitized_masks(&self.adjustments.masks);
        self.adjustments.lut = sanitized_lut(self.adjustments.lut)?;
        self.adjustments.film = self.adjustments.film.map(FilmLook::sanitized).transpose()?;
        self.adjustments.profile = self.adjustments.profile.canonical();
        self.adjustments.tone_curve = self.adjustments.tone_curve.sanitized()?;
        Ok(self)
    }
}

/// Schema 1 → 2 adds `adjustments.geometry`. Schema 1 ignored unknown
/// fields, so a stray `geometry` written by an experiment is dropped rather
/// than given meaning; everything else is unchanged.
fn migrate_1_to_2(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(adjustments) = value
        .get_mut("adjustments")
        .and_then(serde_json::Value::as_object_mut)
    {
        adjustments.remove("geometry");
    }
    value["schema_version"] = 2.into();
    value
}

/// Schema 2 → 3 adds `adjustments.white_balance`, As Shot when absent. As
/// with geometry, a stray `white_balance` that schema 2 ignored is dropped.
fn migrate_2_to_3(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(adjustments) = value
        .get_mut("adjustments")
        .and_then(serde_json::Value::as_object_mut)
    {
        adjustments.remove("white_balance");
    }
    value["schema_version"] = 3.into();
    value
}

/// Schema 3 → 4 adds the tone controls, neutral when absent. Stray values
/// that schema 3 ignored are dropped.
fn migrate_3_to_4(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(adjustments) = value
        .get_mut("adjustments")
        .and_then(serde_json::Value::as_object_mut)
    {
        adjustments.remove("color");
        if let Some(light) = adjustments
            .get_mut("light")
            .and_then(serde_json::Value::as_object_mut)
        {
            for field in ["contrast", "highlights", "shadows", "whites", "blacks"] {
                light.remove(field);
            }
        }
    }
    value["schema_version"] = 4.into();
    value
}

/// Schema 4 → 5 adds perspective and distortion correction, none when
/// absent. Stray values that schema 4 ignored are dropped.
fn migrate_4_to_5(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(geometry) = value
        .get_mut("adjustments")
        .and_then(|adjustments| adjustments.get_mut("geometry"))
        .and_then(serde_json::Value::as_object_mut)
    {
        for field in [
            "perspective_vertical",
            "perspective_horizontal",
            "distortion",
        ] {
            geometry.remove(field);
        }
    }
    value["schema_version"] = 5.into();
    value
}

/// Schema 5 → 6 adds the sharpening controls, default when absent. A stray
/// `detail` that schema 5 ignored is dropped.
fn migrate_5_to_6(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(adjustments) = value
        .get_mut("adjustments")
        .and_then(serde_json::Value::as_object_mut)
    {
        adjustments.remove("detail");
    }
    value["schema_version"] = 6.into();
    value
}

/// Schema 6 → 7 adds black & white, off when absent. A stray `black_white`
/// that schema 6 ignored is dropped.
fn migrate_6_to_7(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(adjustments) = value
        .get_mut("adjustments")
        .and_then(serde_json::Value::as_object_mut)
    {
        adjustments.remove("black_white");
    }
    value["schema_version"] = 7.into();
    value
}

/// Schema 7 → 8 adds Texture and Clarity, off when absent. A stray
/// `detail.texture` or `detail.clarity` that schema 7 ignored is dropped.
fn migrate_7_to_8(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(detail) = value
        .get_mut("adjustments")
        .and_then(|adjustments| adjustments.get_mut("detail"))
        .and_then(serde_json::Value::as_object_mut)
    {
        detail.remove("texture");
        detail.remove("clarity");
    }
    value["schema_version"] = 8.into();
    value
}

/// Schema 8 → 9 adds the guides, none when absent. A stray `guides` that
/// schema 8 ignored is dropped.
fn migrate_8_to_9(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(document) = value.as_object_mut() {
        document.remove("guides");
    }
    value["schema_version"] = 9.into();
    value
}

/// Schema 9 → 10 adds the spots, none when absent. A stray `spots` that
/// schema 9 ignored is dropped.
fn migrate_9_to_10(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(adjustments) = value
        .get_mut("adjustments")
        .and_then(serde_json::Value::as_object_mut)
    {
        adjustments.remove("spots");
    }
    value["schema_version"] = 10.into();
    value
}

/// Schema 10 → 11 adds the LUT, none when absent. A stray `lut` that
/// schema 10 ignored is dropped.
fn migrate_10_to_11(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(adjustments) = value
        .get_mut("adjustments")
        .and_then(serde_json::Value::as_object_mut)
    {
        adjustments.remove("lut");
    }
    value["schema_version"] = 11.into();
    value
}

/// Schema 11 → 12 adds the lens profile corrections switch (#92), on when
/// absent. A stray `geometry.profile_corrections` that schema 11 ignored is
/// dropped.
fn migrate_11_to_12(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(geometry) = value
        .get_mut("adjustments")
        .and_then(|adjustments| adjustments.get_mut("geometry"))
        .and_then(serde_json::Value::as_object_mut)
    {
        geometry.remove("profile_corrections");
    }
    value["schema_version"] = 12.into();
    value
}

/// Schema 12 → 13 adds Texture ▸ Threshold and Clarity ▸ Size (#172), at
/// their defaults when absent. A stray `detail.texture_threshold` or
/// `detail.clarity_size` that schema 12 ignored is dropped.
fn migrate_12_to_13(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(detail) = value
        .get_mut("adjustments")
        .and_then(|adjustments| adjustments.get_mut("detail"))
        .and_then(serde_json::Value::as_object_mut)
    {
        detail.remove("texture_threshold");
        detail.remove("clarity_size");
    }
    value["schema_version"] = 13.into();
    value
}

/// Schema 13 → 14 adds vignetting (#189), off when absent. A stray `lens`
/// or `effects` that schema 13 ignored is dropped.
fn migrate_13_to_14(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(adjustments) = value
        .get_mut("adjustments")
        .and_then(serde_json::Value::as_object_mut)
    {
        adjustments.remove("lens");
        adjustments.remove("effects");
    }
    value["schema_version"] = 14.into();
    value
}

/// Schema 14 → 15 adds the post-crop vignette's style (#197). Schema 14's
/// vignette was painted on display values, so a non-zero one migrates to
/// the Paint style and keeps its look (#199); the rest take the default,
/// the exposure offset. A stray `effects.vignette_style` that schema 14
/// ignored is dropped first.
fn migrate_14_to_15(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(effects) = value
        .get_mut("adjustments")
        .and_then(|adjustments| adjustments.get_mut("effects"))
        .and_then(serde_json::Value::as_object_mut)
    {
        effects.remove("vignette_style");
        let painted = effects
            .get("vignette")
            .and_then(serde_json::Value::as_f64)
            .is_some_and(|amount| amount != 0.0);
        if painted {
            effects.insert("vignette_style".to_owned(), "paint".into());
        }
    }
    value["schema_version"] = 15.into();
    value
}

/// Schema 15 → 16 widens the vignettes' amounts to ±200 (#204). Schema 15
/// clamped them to ±100 on load, so a larger stored amount is clamped here
/// and renders as it did.
fn migrate_15_to_16(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(adjustments) = value
        .get_mut("adjustments")
        .and_then(serde_json::Value::as_object_mut)
    {
        for (group, field) in [("lens", "vignetting"), ("effects", "vignette")] {
            let Some(amount) = adjustments
                .get_mut(group)
                .and_then(|group| group.get_mut(field))
            else {
                continue;
            };
            if let Some(number) = amount.as_f64()
                && number.abs() > 100.0
            {
                *amount = (100.0_f64.copysign(number)).into();
            }
        }
    }
    value["schema_version"] = 16.into();
    value
}

/// Schema 16 → 17 adds the masks (#198), none when absent. A stray
/// `masks` that schema 16 ignored is dropped rather than given meaning.
fn migrate_16_to_17(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(adjustments) = value
        .get_mut("adjustments")
        .and_then(serde_json::Value::as_object_mut)
    {
        adjustments.remove("masks");
    }
    value["schema_version"] = 17.into();
    value
}

/// Schema 17 → 18 adds Lens ▸ Defringe (#173), off when absent. A stray
/// `lens.defringe_*` that schema 17 ignored is dropped rather than given
/// meaning.
fn migrate_17_to_18(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(lens) = value
        .get_mut("adjustments")
        .and_then(|adjustments| adjustments.get_mut("lens"))
        .and_then(serde_json::Value::as_object_mut)
    {
        lens.retain(|field, _| !field.starts_with("defringe_"));
    }
    value["schema_version"] = 18.into();
    value
}

/// Schema 18 → 19 adds the Tone Curve (#248), none when absent. A stray
/// `tone_curve` that schema 18 ignored is dropped rather than given
/// meaning.
fn migrate_18_to_19(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(adjustments) = value
        .get_mut("adjustments")
        .and_then(serde_json::Value::as_object_mut)
    {
        adjustments.remove("tone_curve");
    }
    value["schema_version"] = 19.into();
    value
}

/// Schema 19 → 20 adds the Colour Mixer and Calibration (#249), neutral
/// when absent. A stray `color_mixer` or `calibration` that schema 19
/// ignored is dropped rather than given meaning.
fn migrate_19_to_20(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(adjustments) = value
        .get_mut("adjustments")
        .and_then(serde_json::Value::as_object_mut)
    {
        adjustments.remove("color_mixer");
        adjustments.remove("calibration");
    }
    value["schema_version"] = 20.into();
    value
}

/// Schema 20 → 21 adds the camera profile (#254), none when absent. A
/// stray `profile` that schema 20 ignored is dropped rather than given
/// meaning.
fn migrate_20_to_21(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(adjustments) = value
        .get_mut("adjustments")
        .and_then(serde_json::Value::as_object_mut)
    {
        adjustments.remove("profile");
    }
    value["schema_version"] = 21.into();
    value
}

/// Schema 21 → 22 adds film grain (#265), none when absent. A stray
/// `grain_*` in `effects` that schema 21 ignored is dropped rather than
/// given meaning.
fn migrate_21_to_22(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(effects) = value
        .get_mut("adjustments")
        .and_then(|adjustments| adjustments.get_mut("effects"))
        .and_then(serde_json::Value::as_object_mut)
    {
        effects.retain(|key, _| !key.starts_with("grain_"));
    }
    value["schema_version"] = 22.into();
    value
}

/// Schema 22 → 23 adds Colour Grading (#267), neutral when absent; a stray
/// `color_grading` that older schemas ignored is dropped.
fn migrate_22_to_23(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(adjustments) = value
        .get_mut("adjustments")
        .and_then(serde_json::Value::as_object_mut)
    {
        adjustments.remove("color_grading");
    }
    value["schema_version"] = 23.into();
    value
}

/// Schema 23 → 24 adds the explicit unnamed profile choice (#293), no
/// choice when absent; a stray `profile.embedded` that older schemas
/// ignored is dropped.
fn migrate_23_to_24(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(profile) = value
        .get_mut("adjustments")
        .and_then(|adjustments| adjustments.get_mut("profile"))
        .and_then(serde_json::Value::as_object_mut)
    {
        profile.remove("embedded");
    }
    value["schema_version"] = 24.into();
    value
}

/// Schema 24 → 25 adds Detail ▸ Noise Reduction (#321), at the defaults
/// when absent; a stray `noise_*` in `detail` that older schemas ignored is
/// dropped rather than given meaning.
fn migrate_24_to_25(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(detail) = value
        .get_mut("adjustments")
        .and_then(|adjustments| adjustments.get_mut("detail"))
        .and_then(serde_json::Value::as_object_mut)
    {
        detail.retain(|key, _| !key.starts_with("noise_"));
    }
    value["schema_version"] = 25.into();
    value
}

/// Schema 25 → 26 widens the lens vignetting correction to ±400 (#384).
/// Schema 25 clamped it to ±200 on load, so a larger stored amount is
/// clamped here and renders as it did.
fn migrate_25_to_26(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(amount) = value
        .get_mut("adjustments")
        .and_then(|adjustments| adjustments.get_mut("lens"))
        .and_then(|lens| lens.get_mut("vignetting"))
        && let Some(number) = amount.as_f64()
        && number.abs() > 200.0
    {
        *amount = (200.0_f64.copysign(number)).into();
    }
    value["schema_version"] = 26.into();
    value
}

/// Schema 28 → 29 adds a film look, `adjustments.film` (#478). Schema 28
/// ignored unknown fields, so a stray `film` is dropped rather than given
/// meaning.
fn migrate_28_to_29(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(adjustments) = value
        .get_mut("adjustments")
        .and_then(serde_json::Value::as_object_mut)
    {
        adjustments.remove("film");
    }
    value["schema_version"] = 29.into();
    value
}

/// Canonicalises a loaded LUT reference: the id lower-case, the name
/// bounded and cleared without a LUT. An id that is not a SHA-256 cannot
/// name any LUT and fails the document rather than being dropped.
fn sanitized_lut(mut lut: LutAdjustments) -> Result<LutAdjustments, SettingsError> {
    if let Some(id) = &mut lut.id {
        id.make_ascii_lowercase();
        if !crate::luts::is_valid_id(id) {
            return Err(SettingsError::Malformed(
                "adjustments.lut.id must be a 64-digit hex SHA-256".to_owned(),
            ));
        }
    }
    Ok(lut.canonical())
}

/// Clamps loaded spots into range and keeps the first
/// [`image_domain::MAX_SPOTS`]. Non-finite values are rejected.
pub(crate) fn sanitized_spots(spots: &[Spot]) -> Result<Vec<Spot>, SettingsError> {
    spots
        .iter()
        .take(image_domain::MAX_SPOTS)
        .map(|spot| {
            let finite = [
                spot.x,
                spot.y,
                spot.source_x,
                spot.source_y,
                spot.radius,
                spot.feather,
                spot.opacity,
            ]
            .iter()
            .all(|value| value.is_finite());
            if finite {
                Ok(spot.clamped())
            } else {
                Err(SettingsError::NonFiniteValue { control: "spots" })
            }
        })
        .collect()
}

/// Clamps loaded framing into range: the crop into the frame, the angle to
/// ±45°, the turns modulo four and perspective and distortion to ±100.
/// Non-finite values are rejected.
pub(crate) fn sanitized_geometry(mut geometry: Geometry) -> Result<Geometry, SettingsError> {
    for (value, control) in [
        (
            &mut geometry.perspective_vertical,
            "geometry.perspective_vertical",
        ),
        (
            &mut geometry.perspective_horizontal,
            "geometry.perspective_horizontal",
        ),
        (&mut geometry.distortion, "geometry.distortion"),
    ] {
        if !value.is_finite() {
            return Err(SettingsError::NonFiniteValue { control });
        }
        *value = value.clamp(-Geometry::MAX_WARP, Geometry::MAX_WARP) + 0.0;
    }
    if !geometry.straighten_degrees.is_finite() {
        return Err(SettingsError::NonFiniteValue {
            control: "geometry.straighten",
        });
    }
    geometry.straighten_degrees = geometry
        .straighten_degrees
        .clamp(-Geometry::MAX_STRAIGHTEN, Geometry::MAX_STRAIGHTEN)
        + 0.0;
    geometry.quarter_turns %= 4;
    if let Some(crop) = geometry.crop {
        geometry.crop = Some(crop.clamped().ok_or(SettingsError::NonFiniteValue {
            control: "geometry.crop",
        })?);
    }
    Ok(geometry)
}

/// See [`DevelopSettings::render_key`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct RenderKey([u8; 32]);

impl RenderKey {
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for RenderKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(formatter, "{byte:02x}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use image_domain::CropRect;

    use super::*;

    fn exposure(value: f32) -> DevelopSettings {
        DevelopSettings {
            process_version: ProcessVersion::V1,
            adjustments: Adjustments {
                light: LightAdjustments {
                    exposure_ev: value,
                    ..LightAdjustments::default()
                },
                ..Adjustments::default()
            },
            ..DevelopSettings::default()
        }
    }

    #[test]
    fn current_schema_document_is_pinned_and_round_trips() {
        let settings = exposure(1.25);
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":29,"process_version":1,"adjustments":{"light":{"exposure_ev":1.25}}}"#
        );
        assert_eq!(DevelopSettings::decode(&encoded).expect("decode"), settings);

        let mut custom = settings.clone();
        custom.adjustments.white_balance =
            WhiteBalanceAdjustments::custom(TemperatureTint::new(3200.4, -12.6));
        let encoded = custom.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":29,"process_version":1,"adjustments":{"white_balance":{"mode":"custom","temperature_k":3200.0,"tint":-13.0},"light":{"exposure_ev":1.25}}}"#
        );
        assert_eq!(DevelopSettings::decode(&encoded).expect("decode"), custom);
    }

    #[test]
    fn schema_one_and_two_documents_migrate_to_as_shot() {
        for schema in [1, 2] {
            let document = format!(
                r#"{{"schema_version":{schema},"process_version":4,"adjustments":{{"light":{{"exposure_ev":0.5}}}}}}"#
            );
            let migrated = DevelopSettings::decode(&document).expect("migrate");
            assert_eq!(
                migrated.adjustments.white_balance,
                WhiteBalanceAdjustments::default()
            );
            assert_eq!(migrated.adjustments.light.exposure_ev, 0.5);
            assert_eq!(migrated.process_version, ProcessVersion::V4);
            assert_eq!(
                migrated.to_edit_parameters().unwrap().white_balance,
                WhiteBalance::AsShot
            );
            // As Shot re-encodes in the schema 1 shape, so its render key is
            // unchanged by the migration.
            assert_eq!(
                migrated.encode(),
                document.replace(
                    &format!("\"schema_version\":{schema}"),
                    &format!("\"schema_version\":{SETTINGS_SCHEMA_VERSION}")
                )
            );
        }
    }

    #[test]
    fn tone_controls_are_pinned_omitted_while_neutral_and_round_trip() {
        let mut settings = DevelopSettings {
            process_version: ProcessVersion::V4,
            ..DevelopSettings::default()
        };
        let neutral = settings.encode();
        assert!(!neutral.contains("contrast") && !neutral.contains("color"));
        settings.adjustments.light.contrast = 25.0;
        settings.adjustments.light.blacks = -10.0;
        settings.adjustments.color.vibrance = 40.0;
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":29,"process_version":4,"adjustments":{"light":{"exposure_ev":0.0,"contrast":25.0,"blacks":-10.0},"color":{"vibrance":40.0}}}"#
        );
        let decoded = DevelopSettings::decode(&encoded).expect("decode");
        assert_eq!(decoded, settings);
        let tone = decoded.to_edit_parameters().expect("edits").tone;
        assert_eq!(
            tone,
            ToneAdjustments {
                contrast: 25.0,
                blacks: -10.0,
                vibrance: 40.0,
                ..ToneAdjustments::IDENTITY
            }
        );
        assert!(
            DevelopSettings::default()
                .to_edit_parameters()
                .expect("edits")
                .tone
                .is_identity()
        );
    }

    #[test]
    fn schema_three_drops_stray_tone_controls_and_keeps_the_rest() {
        let migrated = DevelopSettings::decode(
            r#"{"schema_version":3,"adjustments":{"white_balance":{"mode":"tungsten"},"light":{"exposure_ev":0.5,"contrast":80,"shadows":20},"color":{"saturation":50}}}"#,
        )
        .expect("decode");
        assert_eq!(migrated.adjustments.light.exposure_ev, 0.5);
        assert!(migrated.adjustments.tone().is_identity());
        assert_eq!(
            migrated.adjustments.white_balance.mode,
            WhiteBalanceMode::Tungsten
        );
        let current = DevelopSettings::decode(
            r#"{"schema_version":4,"adjustments":{"light":{"contrast":180,"shadows":-20},"color":{"saturation":50}}}"#,
        )
        .expect("decode");
        assert_eq!(current.adjustments.light.contrast, 100.0, "clamped");
        assert_eq!(current.adjustments.light.shadows, -20.0);
        assert_eq!(current.adjustments.color.saturation, 50.0);
    }

    #[test]
    fn schema_two_drops_a_stray_white_balance_and_keeps_its_geometry() {
        let migrated = DevelopSettings::decode(
            r#"{"schema_version":2,"adjustments":{"white_balance":{"mode":"tungsten"},"geometry":{"quarter_turns":1}}}"#,
        )
        .expect("migrate");
        assert_eq!(
            migrated.adjustments.white_balance,
            WhiteBalanceAdjustments::default()
        );
        assert_eq!(migrated.adjustments.geometry.quarter_turns, 1);
    }

    #[test]
    fn white_balance_modes_round_trip_canonically() {
        for mode in WhiteBalanceMode::ALL {
            let mut settings = exposure(0.0);
            settings.adjustments.white_balance = WhiteBalanceAdjustments {
                mode,
                temperature_k: 4000.0,
                tint: 20.0,
            };
            let decoded = DevelopSettings::decode(&settings.encode()).expect("decode");
            let white_balance = decoded.adjustments.white_balance;
            assert_eq!(white_balance.mode, mode);
            let rendered = decoded.to_edit_parameters().unwrap().white_balance;
            match mode {
                WhiteBalanceMode::AsShot => assert_eq!(rendered, WhiteBalance::AsShot),
                WhiteBalanceMode::Auto => assert_eq!(rendered, WhiteBalance::Auto),
                WhiteBalanceMode::Custom => assert_eq!(
                    rendered,
                    WhiteBalance::Custom(TemperatureTint::new(4000.0, 20.0))
                ),
                preset => {
                    let expected = preset.preset().unwrap().temperature_tint();
                    let WhiteBalance::Custom(values) = rendered else {
                        panic!("{preset:?} renders {rendered:?}");
                    };
                    assert!((values.temperature_k - expected.temperature_k).abs() <= 0.5);
                    assert!((values.tint - expected.tint).abs() <= 0.5);
                }
            }
            assert_eq!(WhiteBalanceMode::from_label(mode.label()), Some(mode));
        }
        assert!(matches!(
            DevelopSettings::decode(
                r#"{"schema_version":3,"adjustments":{"white_balance":{"mode":"sunset"}}}"#
            ),
            Err(SettingsError::Malformed(_))
        ));
        let clamped = DevelopSettings::decode(
            r#"{"schema_version":3,"adjustments":{"white_balance":{"mode":"custom","temperature_k":90000,"tint":-400}}}"#,
        )
        .expect("clamped");
        assert_eq!(clamped.adjustments.white_balance.temperature_k, 15000.0);
        assert_eq!(clamped.adjustments.white_balance.tint, -150.0);
    }

    #[test]
    fn geometry_document_is_pinned_and_round_trips() {
        let mut settings = exposure(0.0);
        settings.adjustments.geometry = Geometry {
            crop: Some(CropRect::new(0.125, 0.25, 0.5, 0.625)),
            straighten_degrees: -2.5,
            quarter_turns: 1,
            flip_horizontal: true,
            ..Geometry::default()
        };
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":29,"process_version":1,"adjustments":{"light":{"exposure_ev":0.0},"geometry":{"crop":{"x":0.125,"y":0.25,"width":0.5,"height":0.625},"straighten_degrees":-2.5,"quarter_turns":1,"flip_horizontal":true}}}"#
        );
        let decoded = DevelopSettings::decode(&encoded).expect("decode");
        assert_eq!(decoded, settings);
        assert_eq!(
            decoded.to_edit_parameters().expect("parameters").geometry,
            settings.adjustments.geometry
        );
        assert_ne!(decoded.render_key(), exposure(0.0).render_key());

        // An explicit whole-frame crop is not the default crop.
        let mut full = exposure(0.0);
        full.adjustments.geometry.crop = Some(CropRect::FULL);
        let decoded = DevelopSettings::decode(&full.encode()).expect("decode");
        assert_eq!(decoded.adjustments.geometry.crop, Some(CropRect::FULL));
        let partial = DevelopSettings::decode(
            r#"{"schema_version":2,"adjustments":{"geometry":{"straighten_degrees":1.5}}}"#,
        )
        .expect("partial");
        assert_eq!(partial.adjustments.geometry.crop, None);
        assert_eq!(partial.adjustments.geometry.straighten_degrees, 1.5);
    }

    /// Schema 5 (#121): perspective and distortion are pinned, omitted at
    /// zero (an uncorrected document keeps its schema 4 shape and render
    /// key), clamped on load, and dropped when a schema 4 document carries
    /// them as stray fields.
    #[test]
    fn perspective_and_distortion_are_pinned_and_migrate_from_schema_four() {
        let mut settings = exposure(0.0);
        let plain = settings.render_key();
        settings.adjustments.geometry.perspective_vertical = -35.0;
        settings.adjustments.geometry.perspective_horizontal = 12.5;
        settings.adjustments.geometry.distortion = 20.0;
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":29,"process_version":1,"adjustments":{"light":{"exposure_ev":0.0},"geometry":{"crop":null,"straighten_degrees":0.0,"quarter_turns":0,"flip_horizontal":false,"perspective_vertical":-35.0,"perspective_horizontal":12.5,"distortion":20.0}}}"#
        );
        let decoded = DevelopSettings::decode(&encoded).expect("decode");
        assert_eq!(decoded, settings);
        assert_eq!(
            decoded.to_edit_parameters().expect("edits").geometry,
            settings.adjustments.geometry
        );
        assert_ne!(decoded.render_key(), plain);

        // A schema 4 document had no corrections: stray ones are dropped,
        // and the rest of its geometry is kept.
        let schema_4 = r#"{"schema_version":4,"process_version":1,"adjustments":{"light":{"exposure_ev":0.0},"geometry":{"straighten_degrees":1.5,"perspective_vertical":-35,"distortion":20}}}"#;
        let migrated = DevelopSettings::decode(schema_4).expect("migrate");
        let geometry = migrated.adjustments.geometry;
        assert_eq!(geometry.straighten_degrees, 1.5);
        assert!(!geometry.is_warped());
        assert_eq!(
            migrated.encode(),
            r#"{"schema_version":29,"process_version":1,"adjustments":{"light":{"exposure_ev":0.0},"geometry":{"crop":null,"straighten_degrees":1.5,"quarter_turns":0,"flip_horizontal":false}}}"#
        );
        // An uncorrected schema 4 document keeps its render key.
        let level = DevelopSettings::decode(
            r#"{"schema_version":4,"process_version":1,"adjustments":{"light":{"exposure_ev":0.0}}}"#,
        )
        .expect("migrate");
        assert_eq!(level.render_key(), plain);

        let clamped = DevelopSettings::decode(
            r#"{"schema_version":6,"adjustments":{"geometry":{"perspective_vertical":-400,"perspective_horizontal":101,"distortion":-0.0}}}"#,
        )
        .expect("decode");
        let geometry = clamped.adjustments.geometry;
        assert_eq!(geometry.warp_sliders(), [-100.0, 100.0, 0.0]);
        assert!(geometry.distortion.is_sign_positive());
        assert!(matches!(
            sanitized_geometry(Geometry {
                distortion: f32::NAN,
                ..Geometry::default()
            }),
            Err(SettingsError::NonFiniteValue {
                control: "geometry.distortion"
            })
        ));
    }

    /// Profile corrections (#92) are on unless the document says
    /// otherwise: `true` is not written, so every existing document keeps
    /// its shape and render key, and `false` is pinned.
    #[test]
    fn profile_corrections_are_omitted_while_on_and_pinned_off() {
        let mut settings = DevelopSettings::default();
        let plain = settings.encode();
        let plain_key = settings.render_key();
        assert!(!plain.contains("profile_corrections"), "{plain}");
        settings.process_version = ProcessVersion::V7;
        settings.adjustments.geometry.profile_corrections = false;
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":29,"process_version":7,"adjustments":{"light":{"exposure_ev":0.0},"geometry":{"crop":null,"straighten_degrees":0.0,"quarter_turns":0,"flip_horizontal":false,"profile_corrections":false}}}"#
        );
        let decoded = DevelopSettings::decode(&encoded).expect("decode");
        assert_eq!(decoded, settings);
        assert!(
            !decoded
                .to_edit_parameters()
                .expect("edits")
                .geometry
                .profile_corrections
        );
        assert_ne!(decoded.render_key(), plain_key);
        let on = DevelopSettings::decode(
            r#"{"schema_version":29,"process_version":19,"adjustments":{"geometry":{"profile_corrections":true}}}"#,
        )
        .expect("decode");
        assert!(on.adjustments.geometry.is_default());
        assert_eq!(on.encode(), plain);

        // A pasted Lens section can carry `false` onto a photo of an older
        // process: it is kept for when the photo is updated to process 7.
        let mut older = settings.clone();
        older.process_version = ProcessVersion::V6;
        let decoded = DevelopSettings::decode(&older.encode()).expect("decode");
        assert_eq!(decoded, older);
        assert!(!decoded.adjustments.geometry.profile_corrections);

        // Schema 11 had no switch: a stray value is dropped, the photo is
        // corrected, and the document keeps its shape and render key.
        let schema_11 = encoded.replace(r#""schema_version":29"#, r#""schema_version":11"#);
        let migrated = DevelopSettings::decode(&schema_11).expect("migrate");
        assert!(migrated.adjustments.geometry.profile_corrections);
        let mut corrected = settings.clone();
        corrected.adjustments.geometry.profile_corrections = true;
        assert_eq!(migrated, corrected);
        assert_eq!(migrated.render_key(), corrected.render_key());
        assert!(!migrated.encode().contains("profile_corrections"));
    }

    #[test]
    fn presence_is_pinned_omitted_while_off_and_migrates_from_schema_7() {
        let mut settings = DevelopSettings::default();
        let plain = settings.encode();
        let plain_key = settings.render_key();
        settings.adjustments.detail.texture = -35.0;
        settings.adjustments.detail.clarity = 40.0;
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"detail":{"texture":-35.0,"clarity":40.0}}}"#
        );
        let decoded = DevelopSettings::decode(&encoded).expect("decode");
        assert_eq!(decoded, settings);
        let edits = decoded.to_edit_parameters().expect("edits");
        assert_eq!(
            edits.presence,
            PresenceControls {
                texture: -35.0,
                clarity: 40.0,
                ..PresenceControls::DEFAULT
            }
        );
        assert!(edits.sharpening.is_default());
        assert_ne!(decoded.render_key(), plain_key);
        // Back at 0 (either sign), the document and render key are
        // unchanged.
        settings.adjustments.detail.texture = -0.0;
        settings.adjustments.detail.clarity = 0.0;
        assert_eq!(settings.encode(), plain);
        assert_eq!(
            DevelopSettings::decode(&plain)
                .expect("decode")
                .render_key(),
            plain_key
        );

        // Schema 7 had no Presence controls: stray values are dropped, and
        // the document keeps its shape and render key.
        let schema_7 = r#"{"schema_version":7,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"detail":{"texture":80,"clarity":-20}}}"#;
        let migrated = DevelopSettings::decode(schema_7).expect("migrate");
        assert!(migrated.adjustments.detail.is_default());
        assert_eq!(migrated.encode(), plain);
        assert_eq!(migrated.render_key(), plain_key);
        let sharpened = r#"{"schema_version":7,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"detail":{"sharpen_amount":90.0,"clarity":50}}}"#;
        let migrated = DevelopSettings::decode(sharpened).expect("migrate");
        assert_eq!(migrated.adjustments.detail.sharpen_amount, 90.0);
        assert_eq!(migrated.adjustments.detail.clarity, 0.0);

        let clamped = DevelopSettings::decode(
            r#"{"schema_version":9,"adjustments":{"detail":{"texture":400,"clarity":-101.5}}}"#,
        )
        .expect("decode");
        assert_eq!(
            clamped.adjustments.detail.presence(),
            PresenceControls {
                texture: 100.0,
                clarity: -100.0,
                ..PresenceControls::DEFAULT
            }
        );
        for malformed in [
            r#"{"schema_version":9,"adjustments":{"detail":{"texture":"x"}}}"#,
            r#"{"schema_version":9,"adjustments":{"detail":{"clarity":true}}}"#,
        ] {
            assert!(matches!(
                DevelopSettings::decode(malformed),
                Err(SettingsError::Malformed(_))
            ));
        }
    }

    /// Texture ▸ Threshold and Clarity ▸ Size (#172): pinned, omitted at
    /// their defaults (so documents and render keys keep their shape), and
    /// dropped from schema 12 documents, which had neither.
    #[test]
    fn presence_detail_is_pinned_omitted_at_defaults_and_migrates_from_schema_12() {
        let mut settings = DevelopSettings {
            process_version: ProcessVersion::V9,
            ..DevelopSettings::default()
        };
        let plain = settings.encode();
        let plain_key = settings.render_key();
        assert_eq!(
            plain,
            r#"{"schema_version":29,"process_version":9,"adjustments":{"light":{"exposure_ev":0.0}}}"#
        );
        settings.adjustments.detail.texture = 40.0;
        settings.adjustments.detail.texture_threshold = 20.0;
        settings.adjustments.detail.clarity_size = 75.0;
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":29,"process_version":9,"adjustments":{"light":{"exposure_ev":0.0},"detail":{"texture":40.0,"texture_threshold":20.0,"clarity_size":75.0}}}"#
        );
        let decoded = DevelopSettings::decode(&encoded).expect("decode");
        assert_eq!(decoded, settings);
        let presence = decoded.to_edit_parameters().expect("edits").presence;
        assert_eq!(
            (presence.texture_threshold, presence.clarity_size),
            (20.0, 75.0)
        );
        let textured = settings.render_key();
        settings.adjustments.detail.texture_threshold = 50.0;
        assert_ne!(settings.render_key(), textured);
        settings.adjustments.detail.clarity_size = 50.0;
        settings.adjustments.detail.texture = 0.0;
        assert_eq!(settings.encode(), plain);
        assert_eq!(settings.render_key(), plain_key);

        // Schema 12 had neither: stray values are dropped.
        let schema_12 = encoded.replace(r#""schema_version":29"#, r#""schema_version":12"#);
        let migrated = DevelopSettings::decode(&schema_12).expect("migrate");
        assert_eq!(migrated.adjustments.detail.texture, 40.0);
        assert_eq!(
            (
                migrated.adjustments.detail.texture_threshold,
                migrated.adjustments.detail.clarity_size
            ),
            (50.0, 50.0)
        );

        let clamped = DevelopSettings::decode(
            r#"{"schema_version":29,"adjustments":{"detail":{"texture_threshold":-5,"clarity_size":400}}}"#,
        )
        .expect("decode");
        assert_eq!(
            (
                clamped.adjustments.detail.texture_threshold,
                clamped.adjustments.detail.clarity_size
            ),
            (0.0, 100.0)
        );
    }

    /// Vignetting (#189, schema 14): Lens ▸ Vignetting and the post-crop
    /// vignette are pinned, omitted at their defaults (so documents and
    /// render keys keep their shape), dropped from schema 13 documents,
    /// which had neither, and clamped into range.
    #[test]
    fn vignetting_is_pinned_omitted_at_defaults_and_migrates_from_schema_13() {
        let mut settings = DevelopSettings::default();
        let plain = settings.encode();
        let plain_key = settings.render_key();
        assert_eq!(
            plain,
            r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0}}}"#
        );
        settings.adjustments.lens.vignetting = 40.0;
        settings.adjustments.lens.vignetting_roundness = 30.0;
        settings.adjustments.lens.vignetting_x = -12.0;
        settings.adjustments.effects.vignette = -25.0;
        settings.adjustments.effects.vignette_feather = 80.0;
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"lens":{"vignetting":40.0,"vignetting_roundness":30.0,"vignetting_x":-12.0},"effects":{"vignette":-25.0,"vignette_feather":80.0}}}"#
        );
        assert_eq!(DevelopSettings::decode(&encoded).expect("decode"), settings);
        assert_ne!(settings.render_key(), plain_key);
        let edits = settings.to_edit_parameters().expect("edits");
        assert_eq!(edits.lens_vignetting.amount, 40.0);
        assert_eq!(edits.lens_vignetting.roundness, 30.0);
        assert_eq!(edits.post_crop_vignette.amount, -25.0);
        assert_eq!(edits.post_crop_vignette.feather, 80.0);

        // At an amount of 0 the shape is kept but nothing is written for
        // the amount; a reset shape is omitted altogether.
        settings.adjustments.lens = LensAdjustments::default();
        settings.adjustments.effects = EffectsAdjustments::default();
        assert_eq!(settings.encode(), plain);
        assert_eq!(settings.render_key(), plain_key);

        // Schema 13 had no vignetting: stray values are dropped, and the
        // document keeps its shape and render key.
        let schema_13 = r#"{"schema_version":13,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"lens":{"vignetting":60},"effects":{"vignette":-30}}}"#;
        let migrated = DevelopSettings::decode(schema_13).expect("migrate");
        assert_eq!(migrated.encode(), plain);
        assert_eq!(migrated.render_key(), plain_key);

        let clamped = DevelopSettings::decode(
            r#"{"schema_version":29,"adjustments":{"lens":{"vignetting":450,"vignetting_midpoint":-5,"vignetting_y":-300},"effects":{"vignette":-250,"vignette_highlights":101}}}"#,
        )
        .expect("clamps");
        assert_eq!(clamped.adjustments.lens.vignetting, 400.0);
        assert_eq!(clamped.adjustments.lens.vignetting_midpoint, 0.0);
        assert_eq!(clamped.adjustments.lens.vignetting_y, -100.0);
        assert_eq!(clamped.adjustments.effects.vignette, -200.0);
        assert_eq!(clamped.adjustments.effects.vignette_highlights, 100.0);
    }

    /// Lens ▸ Defringe (#173, schema 18): pinned, omitted at its defaults
    /// (so documents and render keys keep their shape), dropped from
    /// schema 17 documents, which had none, clamped into range, and
    /// carried with Lens.
    #[test]
    fn defringe_is_pinned_omitted_at_defaults_and_migrates_from_schema_17() {
        let mut settings = DevelopSettings::default();
        let plain = settings.encode();
        let plain_key = settings.render_key();
        settings.adjustments.lens.defringe_purple_amount = 6.0;
        settings.adjustments.lens.defringe_purple_hue_max = 330.0;
        settings.adjustments.lens.defringe_green_amount = 3.0;
        settings.adjustments.lens.defringe_green_hue_min = 75.0;
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"lens":{"defringe_purple_amount":6.0,"defringe_purple_hue_max":330.0,"defringe_green_amount":3.0,"defringe_green_hue_min":75.0}}}"#
        );
        assert_eq!(DevelopSettings::decode(&encoded).expect("decode"), settings);
        assert_ne!(settings.render_key(), plain_key);
        let defringe = settings.to_edit_parameters().expect("edits").defringe;
        assert_eq!(
            defringe,
            DefringeControls {
                purple_amount: 6.0,
                purple_hue_max: 330.0,
                green_amount: 3.0,
                green_hue_min: 75.0,
                ..DefringeControls::OFF
            }
        );
        let mut copied = Adjustments::default();
        crate::Section::Lens.copy(&settings.adjustments, &mut copied);
        assert_eq!(
            copied.lens.defringe(),
            defringe,
            "Defringe travels with Lens"
        );
        crate::Section::Lens.reset(&mut settings.adjustments);
        assert!(settings.adjustments.lens.defringe().is_default());
        assert_eq!(settings.encode(), plain);
        assert_eq!(settings.render_key(), plain_key);

        // Schema 17 had no Defringe: stray values are dropped, the rest of
        // Lens is kept.
        let schema_17 = r#"{"schema_version":17,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"lens":{"vignetting":20.0,"defringe_purple_amount":9}}}"#;
        let migrated = DevelopSettings::decode(schema_17).expect("migrate");
        assert!(migrated.adjustments.lens.defringe().is_default());
        assert_eq!(
            migrated.encode(),
            r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"lens":{"vignetting":20.0}}}"#
        );

        let clamped = DevelopSettings::decode(
            r#"{"schema_version":29,"adjustments":{"lens":{"defringe_purple_amount":40,"defringe_purple_hue_min":-5,"defringe_green_hue_max":400,"defringe_green_amount":-1}}}"#,
        )
        .expect("clamps");
        let lens = clamped.adjustments.lens;
        assert_eq!(lens.defringe_purple_amount, 20.0);
        assert_eq!(lens.defringe_purple_hue_min, 0.0);
        assert_eq!(lens.defringe_green_hue_max, 360.0);
        assert_eq!(lens.defringe_green_amount, 0.0);
    }

    /// Colour Grading (#267, schema 23) is pinned, omitted at its defaults
    /// (Blending 50), dropped from older documents, clamped into range
    /// and carried with its section.
    #[test]
    fn colour_grading_is_pinned_omitted_at_defaults_and_migrates() {
        let mut settings = DevelopSettings::default();
        let plain = settings.encode();
        let plain_key = settings.render_key();
        settings.adjustments.color_grading.shadow_hue = 220.0;
        settings.adjustments.color_grading.shadow_saturation = 25.0;
        settings.adjustments.color_grading.midtone_luminance = -10.0;
        settings.adjustments.color_grading.global_hue = 40.0;
        settings.adjustments.color_grading.blending = 80.0;
        settings.adjustments.color_grading.balance = -30.0;
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"color_grading":{"shadow_hue":220.0,"shadow_saturation":25.0,"midtone_luminance":-10.0,"global_hue":40.0,"blending":80.0,"balance":-30.0}}}"#
        );
        assert_eq!(DevelopSettings::decode(&encoded).expect("decode"), settings);
        assert_ne!(settings.render_key(), plain_key);
        let grading = settings.to_edit_parameters().expect("edits").grading;
        assert_eq!(grading.shadows.hue, 220.0);
        assert_eq!(grading.shadows.saturation, 25.0);
        assert_eq!(grading.midtones.luminance, -10.0);
        assert_eq!(grading.global.hue, 40.0);
        assert_eq!((grading.blending, grading.balance), (80.0, -30.0));
        let mut copied = Adjustments::default();
        crate::Section::ColorGrading.copy(&settings.adjustments, &mut copied);
        assert_eq!(copied.color_grading, settings.adjustments.color_grading);
        assert!(!crate::Section::ColorGrading.is_default(&settings.adjustments));
        crate::Section::ColorGrading.reset(&mut settings.adjustments);
        assert!(crate::Section::ColorGrading.is_default(&settings.adjustments));
        assert_eq!(settings.encode(), plain);
        assert_eq!(settings.render_key(), plain_key);
        // The default Blending is not written; any other is.
        settings.adjustments.color_grading.blending = 0.0;
        assert!(
            settings
                .encode()
                .contains(r#""color_grading":{"blending":0.0}"#)
        );

        // Schemas 21 and 22 had none: a stray grade is dropped.
        for schema in [20, 21, 22] {
            let old = format!(
                r#"{{"schema_version":{schema},"process_version":19,"adjustments":{{"light":{{"exposure_ev":0.5}},"color_grading":{{"shadow_saturation":40}}}}}}"#
            );
            let migrated = DevelopSettings::decode(&old).expect("migrate");
            assert!(migrated.adjustments.color_grading.is_default());
            assert_eq!(
                migrated.encode(),
                r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.5}}}"#
            );
        }

        let clamped = DevelopSettings::decode(
            r#"{"schema_version":29,"adjustments":{"color_grading":{"shadow_hue":400,"midtone_saturation":-5,"highlight_luminance":-101,"blending":120,"balance":300}}}"#,
        )
        .expect("clamps");
        let grade = &clamped.adjustments.color_grading;
        assert_eq!(grade.shadow_hue, 360.0);
        assert_eq!(grade.midtone_saturation, 0.0);
        assert_eq!(grade.highlight_luminance, -100.0);
        assert_eq!((grade.blending, grade.balance), (100.0, 100.0));
    }

    /// The Colour Mixer and Calibration (#249, schema 20): pinned, omitted
    /// while neutral (so documents and render keys keep their shape),
    /// dropped from schema 19 and older documents, which had none, clamped
    /// into range, and carried with their sections.
    #[test]
    fn colour_mixer_and_calibration_are_pinned_omitted_while_neutral_and_migrate() {
        let mut settings = DevelopSettings::default();
        let plain = settings.encode();
        let plain_key = settings.render_key();
        settings.adjustments.color_mixer.red_hue = 10.0;
        settings.adjustments.color_mixer.blue_luminance = -15.0;
        settings.adjustments.color_mixer.magenta_saturation = -30.0;
        settings.adjustments.calibration.red_hue = 10.0;
        settings.adjustments.calibration.green_saturation = 5.0;
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"color_mixer":{"red_hue":10.0,"blue_luminance":-15.0,"magenta_saturation":-30.0},"calibration":{"red_hue":10.0,"green_saturation":5.0}}}"#
        );
        assert_eq!(DevelopSettings::decode(&encoded).expect("decode"), settings);
        assert_ne!(settings.render_key(), plain_key);
        let tone = settings.to_edit_parameters().expect("edits").tone;
        assert_eq!(tone.colour_mixer.hue[0], 10.0);
        assert_eq!(tone.colour_mixer.luminance[5], -15.0);
        assert_eq!(tone.colour_mixer.saturation[7], -30.0);
        assert_eq!(tone.calibration.red_hue, 10.0);
        assert_eq!(tone.calibration.green_saturation, 5.0);
        let mut copied = Adjustments::default();
        crate::Section::ColorMixer.copy(&settings.adjustments, &mut copied);
        crate::Section::Calibration.copy(&settings.adjustments, &mut copied);
        assert_eq!(copied.color_mixer, settings.adjustments.color_mixer);
        assert_eq!(copied.calibration, settings.adjustments.calibration);
        crate::Section::ColorMixer.reset(&mut settings.adjustments);
        crate::Section::Calibration.reset(&mut settings.adjustments);
        assert_eq!(settings.encode(), plain);
        assert_eq!(settings.render_key(), plain_key);

        // Schemas 18 and 19 had neither: stray values are dropped.
        for schema in [18, 19] {
            let old = format!(
                r#"{{"schema_version":{schema},"process_version":19,"adjustments":{{"light":{{"exposure_ev":0.5}},"color_mixer":{{"red_hue":40}},"calibration":{{"shadows_tint":9}}}}}}"#
            );
            let migrated = DevelopSettings::decode(&old).expect("migrate");
            assert!(migrated.adjustments.color_mixer.is_default());
            assert!(migrated.adjustments.calibration.is_default());
            assert_eq!(
                migrated.encode(),
                r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.5}}}"#
            );
        }

        let clamped = DevelopSettings::decode(
            r#"{"schema_version":29,"adjustments":{"color_mixer":{"aqua_hue":400,"green_luminance":-101},"calibration":{"blue_saturation":250}}}"#,
        )
        .expect("clamps");
        assert_eq!(clamped.adjustments.color_mixer.aqua_hue, 100.0);
        assert_eq!(clamped.adjustments.color_mixer.green_luminance, -100.0);
        assert_eq!(clamped.adjustments.calibration.blue_saturation, 100.0);

        // The chain 18 → 19 → 20 (#248 then #249): a schema 19 document's
        // Tone Curve is kept, and only the stray mixer and calibration go;
        // schema 18 had neither, so a stray curve goes too.
        let curve_19 = r#"{"schema_version":19,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"tone_curve":{"shadows":-20.0},"color_mixer":{"red_hue":40},"calibration":{"red_hue":9}}}"#;
        let migrated = DevelopSettings::decode(curve_19).expect("migrate 19");
        assert_eq!(migrated.adjustments.tone_curve.shadows, -20.0);
        assert!(migrated.adjustments.color_mixer.is_default());
        assert!(migrated.adjustments.calibration.is_default());
        assert_eq!(
            migrated.encode(),
            r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"tone_curve":{"shadows":-20.0}}}"#
        );
        let curve_18 = curve_19.replace(r#""schema_version":19"#, r#""schema_version":18"#);
        let migrated = DevelopSettings::decode(&curve_18).expect("migrate 18");
        assert!(migrated.adjustments.tone_curve.is_default());
        assert!(migrated.adjustments.color_mixer.is_default());
        assert_eq!(
            migrated.encode(),
            r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0}}}"#
        );
    }

    /// Schema 19 adds the Tone Curve (#248): written only when edited, in
    /// Lightroom's units; it reaches the render parameters and moves the
    /// render key; schema 18 documents load without one.
    #[test]
    fn the_tone_curve_round_trips_and_schema_18_has_none() {
        use crate::CurveChannel;

        let plain = DevelopSettings {
            process_version: ProcessVersion::V15,
            ..DevelopSettings::default()
        };
        let plain_encoded = plain.encode();
        assert!(!plain_encoded.contains("tone_curve"), "{plain_encoded}");
        assert!(
            plain
                .to_edit_parameters()
                .expect("valid")
                .curves
                .is_identity()
        );

        let mut settings = plain.clone();
        settings.adjustments.tone_curve = crate::tone_curve::tests::preset();
        let encoded = settings.encode();
        assert!(
            encoded.contains(r#""tone_curve":{"lights":12.0,"darks":-10.0,"shadows":-16.0,"shadow_split":20.0,"midtone_split":42.0,"highlight_split":72.0,"point":[[0.0,0.0],[34.0,40.0],[125.0,125.0],[255.0,255.0]],"red":"#),
            "{encoded}"
        );
        let decoded = DevelopSettings::decode(&encoded).expect("decode");
        assert_eq!(decoded, settings);
        assert_ne!(decoded.render_key(), plain.render_key());
        let curves = decoded.to_edit_parameters().expect("valid").curves;
        assert_eq!(curves.parametric.splits, [20.0, 42.0, 72.0]);
        assert_eq!(
            curves.point_curve(CurveChannel::Blue).unwrap().points()[2],
            [109, 119]
        );
        assert!(!curves.is_identity());

        // Loading canonicalises: amounts clamped, splits ordered and apart,
        // points rounded, sorted and deduplicated.
        let loose = DevelopSettings::decode(
            r#"{"schema_version":19,"adjustments":{"tone_curve":{"lights":300,"shadow_split":60,"midtone_split":40,"point":[[255,250.4],[0,0],[0,9],[40.6,50]]}}}"#,
        )
        .expect("loads");
        let curve = &loose.adjustments.tone_curve;
        assert_eq!(curve.lights, 100.0);
        assert_eq!(curve.splits(), [35.0, 40.0, 75.0]);
        assert_eq!(curve.point, vec![[0.0, 0.0], [41.0, 50.0], [255.0, 250.0]]);
        assert!(matches!(
            DevelopSettings::decode(
                r#"{"schema_version":19,"adjustments":{"tone_curve":{"point":[[0,0],[1e40,2]]}}}"#
            ),
            Err(SettingsError::NonFiniteValue { .. })
        ));

        // Resetting the section returns the document to its plain shape.
        crate::Section::ToneCurve.reset(&mut settings.adjustments);
        assert_eq!(settings.encode(), plain_encoded);
        assert_eq!(settings.render_key(), plain.render_key());

        // Schema 18 had no curve: a stray one is dropped.
        let schema_18 = r#"{"schema_version":18,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"tone_curve":{"shadows":-20}}}"#;
        let migrated = DevelopSettings::decode(schema_18).expect("migrate");
        assert!(migrated.adjustments.tone_curve.is_default());
        assert_eq!(
            migrated.encode(),
            r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0}}}"#
        );
    }

    /// Schema 16 widens the vignettes' amounts to ±200 (#204): a schema 15
    /// document loads as schema 15 read it (clamped to ±100), an amount
    /// within ±100 is unchanged, and the render key does not move.
    #[test]
    fn vignette_amounts_reach_200_and_schema_15_keeps_its_range() {
        let mut settings = DevelopSettings {
            process_version: ProcessVersion::V10,
            ..DevelopSettings::default()
        };
        settings.adjustments.lens.vignetting = 150.0;
        settings.adjustments.effects.vignette = -200.0;
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":29,"process_version":10,"adjustments":{"light":{"exposure_ev":0.0},"lens":{"vignetting":150.0},"effects":{"vignette":-200.0}}}"#
        );
        let decoded = DevelopSettings::decode(&encoded).expect("decode");
        assert_eq!(decoded, settings);
        let edits = decoded.to_edit_parameters().expect("edits");
        assert_eq!(edits.lens_vignetting.amount, 150.0);
        assert_eq!(edits.post_crop_vignette.amount, -200.0);

        let schema_15 = r#"{"schema_version":15,"process_version":10,"adjustments":{"light":{"exposure_ev":0.0},"lens":{"vignetting":150.0},"effects":{"vignette":-250.0,"vignette_style":"paint"}}}"#;
        let migrated = DevelopSettings::decode(schema_15).expect("migrate");
        assert_eq!(migrated.adjustments.lens.vignetting, 100.0);
        assert_eq!(migrated.adjustments.effects.vignette, -100.0);
        assert_eq!(
            migrated.adjustments.effects.vignette_style,
            VignetteStyle::Paint
        );

        let within = r#"{"schema_version":15,"process_version":10,"adjustments":{"light":{"exposure_ev":0.0},"lens":{"vignetting":-60.0},"effects":{"vignette":35.0}}}"#;
        let migrated = DevelopSettings::decode(within).expect("migrate");
        assert_eq!(migrated.encode(), within.replace(":15,", ":29,"));
        let current = DevelopSettings::decode(&within.replace(":15,", ":29,")).expect("decode");
        assert_eq!(migrated.render_key(), current.render_key());
    }

    /// Schema 26 widens the lens vignetting correction to ±400 (#384): a
    /// schema 25 document loads as schema 25 read it (clamped to ±200), an
    /// amount within ±200 is unchanged with the same render key, and the
    /// post-crop vignette keeps ±200.
    #[test]
    fn lens_vignetting_reaches_400_and_schema_25_keeps_its_range() {
        let mut settings = DevelopSettings {
            process_version: ProcessVersion::V10,
            ..DevelopSettings::default()
        };
        settings.adjustments.lens.vignetting = 400.0;
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":29,"process_version":10,"adjustments":{"light":{"exposure_ev":0.0},"lens":{"vignetting":400.0}}}"#
        );
        let decoded = DevelopSettings::decode(&encoded).expect("decode");
        assert_eq!(decoded, settings);
        let edits = decoded.to_edit_parameters().expect("edits");
        assert_eq!(edits.lens_vignetting.amount, 400.0);

        let schema_25 = r#"{"schema_version":25,"process_version":10,"adjustments":{"light":{"exposure_ev":0.0},"lens":{"vignetting":-350.0},"effects":{"vignette":-250.0}}}"#;
        let migrated = DevelopSettings::decode(schema_25).expect("migrate");
        assert_eq!(migrated.adjustments.lens.vignetting, -200.0);
        assert_eq!(migrated.adjustments.effects.vignette, -200.0);

        let within = r#"{"schema_version":25,"process_version":10,"adjustments":{"light":{"exposure_ev":0.0},"lens":{"vignetting":180.0,"vignetting_midpoint":75.0},"effects":{"vignette":-40.0}}}"#;
        let migrated = DevelopSettings::decode(within).expect("migrate");
        assert_eq!(migrated.encode(), within.replace(":25,", ":29,"));
        let current = DevelopSettings::decode(&within.replace(":25,", ":29,")).expect("decode");
        assert_eq!(migrated.render_key(), current.render_key());
    }

    /// The vignette style (#197, schema 15): the exposure offset is the
    /// default and not written; schema 14's painted vignettes migrate to
    /// Paint and keep their look (#199), and an amount of 0 migrates
    /// unchanged.
    #[test]
    fn the_vignette_style_defaults_to_exposure_and_schema_14_vignettes_keep_their_paint() {
        let mut settings = DevelopSettings::default();
        settings.adjustments.effects.vignette = -25.0;
        let exposure = settings.encode();
        assert!(!exposure.contains("vignette_style"), "{exposure}");
        assert_eq!(
            settings
                .to_edit_parameters()
                .expect("edits")
                .post_crop_vignette
                .style,
            VignetteStyle::Exposure
        );
        let exposure_key = settings.render_key();
        settings.adjustments.effects.vignette_style = VignetteStyle::Paint;
        let painted = settings.encode();
        assert_eq!(
            painted,
            r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"effects":{"vignette":-25.0,"vignette_style":"paint"}}}"#
        );
        assert_ne!(settings.render_key(), exposure_key);
        assert_eq!(DevelopSettings::decode(&painted).expect("decode"), settings);

        let schema_14 = r#"{"schema_version":14,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"effects":{"vignette":-25.0}}}"#;
        assert_eq!(
            DevelopSettings::decode(schema_14).expect("migrate"),
            settings
        );

        // An amount of 0 keeps the default style, so the shape-only
        // document is unchanged; a stray style is dropped either way.
        let shaped = r#"{"schema_version":14,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"effects":{"vignette_feather":80.0,"vignette_style":"paint"}}}"#;
        let migrated = DevelopSettings::decode(shaped).expect("migrate");
        assert_eq!(
            migrated.adjustments.effects.vignette_style,
            VignetteStyle::Exposure
        );
        assert_eq!(
            migrated.encode(),
            r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"effects":{"vignette_feather":80.0}}}"#
        );
        assert!(
            DevelopSettings::decode(
                r#"{"schema_version":29,"adjustments":{"effects":{"vignette_style":"overlay"}}}"#
            )
            .is_err()
        );
    }

    /// Guides (#136) are pinned beside the adjustments, omitted while
    /// there are none, never part of the render key or the render, and
    /// absent from migrated schema 8 documents.
    #[test]
    fn guides_are_pinned_omitted_while_empty_outside_the_render_and_migrate_from_schema_8() {
        use crate::{GuideAxis, GuideBase, PerspectiveGuide};

        let mut settings = DevelopSettings::default();
        settings.adjustments.geometry.perspective_vertical = -20.0;
        let plain = settings.encode();
        let plain_key = settings.render_key();
        let plain_edits = settings.to_edit_parameters().expect("edits");
        assert!(!plain.contains("guides"), "{plain}");
        settings.guides = PerspectiveGuides::new(
            [
                PerspectiveGuide {
                    axis: GuideAxis::Vertical,
                    start: (0.25, 0.9),
                    end: (0.3125, 0.1),
                },
                PerspectiveGuide {
                    axis: GuideAxis::Vertical,
                    start: (0.75, 0.9),
                    end: (0.6875, 0.1),
                },
            ],
            GuideBase {
                straighten_degrees: 1.5,
                ..GuideBase::default()
            },
        );
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"geometry":{"crop":null,"straighten_degrees":0.0,"quarter_turns":0,"flip_horizontal":false,"perspective_vertical":-20.0}},"guides":{"guides":[{"axis":"vertical","start":[0.25,0.9],"end":[0.3125,0.1]},{"axis":"vertical","start":[0.75,0.9],"end":[0.6875,0.1]}],"base":{"straighten_degrees":1.5}}}"#
        );
        let decoded = DevelopSettings::decode(&encoded).expect("decode");
        assert_eq!(decoded, settings);
        assert_eq!(decoded.render_key(), plain_key, "guides do not render");
        assert_eq!(decoded.to_edit_parameters().expect("edits"), plain_edits);
        settings.guides = PerspectiveGuides::default();
        assert_eq!(settings.encode(), plain);

        // Schema 8 had no guides: a stray `guides` is dropped.
        let schema_8 = encoded.replace(r#""schema_version":29"#, r#""schema_version":8"#);
        let migrated = DevelopSettings::decode(&schema_8).expect("migrate");
        assert!(migrated.guides.is_empty());
        assert_eq!(migrated.encode(), plain);

        // Loaded guides are clamped into the frame and capped per axis.
        let loaded = DevelopSettings::decode(
            r#"{"schema_version":9,"adjustments":{},"guides":{"guides":[{"axis":"horizontal","start":[-1,0.5],"end":[2,0.5]},{"axis":"horizontal","start":[0,0.2],"end":[1,0.25]},{"axis":"horizontal","start":[0,0.7],"end":[1,0.75]}],"base":{"vertical":400}}}"#,
        )
        .expect("decode");
        assert_eq!(loaded.guides.guides().len(), 2);
        assert_eq!(loaded.guides.guides()[0].start, (0.0, 0.5));
        assert_eq!(loaded.guides.guides()[0].end, (1.0, 0.5));
        assert_eq!(loaded.guides.base().vertical, 100.0);
        for malformed in [
            r#"{"schema_version":9,"guides":{"guides":[{"axis":"diagonal","start":[0,0],"end":[1,1]}]}}"#,
            r#"{"schema_version":9,"guides":{"guides":[{"axis":"vertical","start":[0],"end":[1,1]}]}}"#,
        ] {
            assert!(matches!(
                DevelopSettings::decode(malformed),
                Err(SettingsError::Malformed(_))
            ));
        }
    }

    #[test]
    fn spots_are_pinned_omitted_while_empty_rendered_and_migrate_from_schema_9() {
        use image_domain::{Spot, SpotMode};

        let mut settings = DevelopSettings::default();
        let plain = settings.encode();
        let plain_key = settings.render_key();
        assert!(!plain.contains("spots"), "{plain}");
        // An empty list is byte-identical to schema 9's document, apart
        // from the version, and keeps the render key every unspotted
        // photo had (#131).
        let schema_9 = plain.replace(r#""schema_version":29"#, r#""schema_version":9"#);
        assert_eq!(
            DevelopSettings::decode(&schema_9)
                .expect("decode")
                .render_key(),
            plain_key
        );
        settings.adjustments.spots = vec![
            Spot {
                mode: SpotMode::Heal,
                x: 0.25,
                y: 0.5,
                source_x: 0.3125,
                source_y: 0.5,
                radius: 0.0078125,
                feather: 0.5,
                opacity: 1.0,
            },
            Spot {
                mode: SpotMode::Clone,
                x: 0.75,
                y: 0.25,
                source_x: 0.75,
                source_y: 0.375,
                radius: 0.015625,
                feather: 0.0,
                opacity: 0.5,
            },
        ];
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"spots":[{"mode":"heal","x":0.25,"y":0.5,"source_x":0.3125,"source_y":0.5,"radius":0.0078125,"feather":0.5,"opacity":1.0},{"mode":"clone","x":0.75,"y":0.25,"source_x":0.75,"source_y":0.375,"radius":0.015625,"feather":0.0,"opacity":0.5}]}}"#
        );
        let decoded = DevelopSettings::decode(&encoded).expect("decode");
        assert_eq!(decoded, settings);
        assert_ne!(decoded.render_key(), plain_key, "spots render");
        let edits = decoded.to_edit_parameters().expect("edits");
        assert_eq!(
            edits.spots.as_slice(),
            settings.adjustments.spots.as_slice()
        );

        // Schema 9 had no spots: a stray `spots` is dropped.
        let schema_9 = encoded.replace(r#""schema_version":29"#, r#""schema_version":9"#);
        let migrated = DevelopSettings::decode(&schema_9).expect("migrate");
        assert!(migrated.adjustments.spots.is_empty());
        assert_eq!(migrated.encode(), plain);

        // Loaded spots are clamped and capped; garbage is rejected.
        let loaded = DevelopSettings::decode(
            r#"{"schema_version":29,"adjustments":{"spots":[{"mode":"heal","x":1.5,"y":-1,"source_x":0.5,"source_y":0.5,"radius":4,"feather":2,"opacity":-1}]}}"#,
        )
        .expect("decode");
        let spot = loaded.adjustments.spots[0];
        assert_eq!((spot.x, spot.y, spot.radius), (1.0, 0.0, 0.1));
        assert_eq!((spot.feather, spot.opacity), (1.0, 0.0));
        let many = format!(
            r#"{{"schema_version":29,"adjustments":{{"spots":[{}]}}}}"#,
            vec![r#"{"mode":"clone","x":0.5,"y":0.5,"source_x":0.1,"source_y":0.1,"radius":0.01,"feather":0,"opacity":1}"#; 150].join(",")
        );
        let capped = DevelopSettings::decode(&many).expect("decode");
        assert_eq!(capped.adjustments.spots.len(), image_domain::MAX_SPOTS);
        for malformed in [
            r#"{"schema_version":29,"adjustments":{"spots":[{"mode":"smudge","x":0,"y":0,"source_x":0,"source_y":0,"radius":0.01,"feather":0,"opacity":1}]}}"#,
            r#"{"schema_version":29,"adjustments":{"spots":[{"mode":"heal"}]}}"#,
            r#"{"schema_version":29,"adjustments":{"spots":{}}}"#,
        ] {
            assert!(
                matches!(
                    DevelopSettings::decode(malformed),
                    Err(SettingsError::Malformed(_))
                ),
                "{malformed}"
            );
        }
    }

    /// Masked local adjustments (#198, schema 17): omitted while empty, so
    /// every unmasked photo keeps its document and render key; pinned;
    /// only rendering masks reach the key; schema 16's stray `masks` is
    /// dropped.
    #[test]
    fn masks_are_pinned_omitted_while_empty_rendered_and_migrate_from_schema_16() {
        use crate::{Mask, MaskEdits, MaskPoint, MaskShape};

        let mut settings = DevelopSettings {
            process_version: ProcessVersion::V11,
            ..DevelopSettings::default()
        };
        let plain = settings.encode();
        let plain_key = settings.render_key();
        assert!(!plain.contains("masks"), "{plain}");
        let schema_16 = plain.replace(r#""schema_version":29"#, r#""schema_version":16"#);
        let migrated = DevelopSettings::decode(&schema_16).expect("decode");
        assert_eq!(migrated.render_key(), plain_key);
        assert_eq!(migrated.encode(), plain);
        assert!(
            settings
                .to_edit_parameters()
                .expect("edits")
                .masks
                .is_empty()
        );

        settings.adjustments.masks = vec![
            Mask {
                edits: MaskEdits {
                    exposure: -0.75,
                    highlights: -40.0,
                    ..MaskEdits::default()
                },
                ..Mask::new(
                    "Sky",
                    MaskShape::Linear {
                        start: MaskPoint::new(0.5, 0.125),
                        end: MaskPoint::new(0.5, 0.5),
                    },
                )
            },
            Mask {
                amount: 50.0,
                invert: true,
                edits: MaskEdits {
                    shadows: 30.0,
                    ..MaskEdits::default()
                },
                ..Mask::new(
                    "",
                    MaskShape::Radial {
                        centre: MaskPoint::new(0.25, 0.75),
                        radius: MaskPoint::new(0.125, 0.25),
                        angle: -30.0,
                        feather: 25.0,
                        roundness: 50.0,
                    },
                )
            },
        ];
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":29,"process_version":11,"adjustments":{"light":{"exposure_ev":0.0},"masks":[{"name":"Sky","kind":"linear","start":{"x":0.5,"y":0.125},"end":{"x":0.5,"y":0.5},"edits":{"exposure":-0.75,"highlights":-40.0}},{"kind":"radial","centre":{"x":0.25,"y":0.75},"radius":{"x":0.125,"y":0.25},"angle":-30.0,"feather":25.0,"roundness":50.0,"amount":50.0,"invert":true,"edits":{"shadows":30.0}}]}}"#
        );
        let decoded = DevelopSettings::decode(&encoded).expect("decode");
        assert_eq!(decoded, settings);
        let key = decoded.render_key();
        assert_ne!(key, plain_key, "masks render");
        let edits = decoded.to_edit_parameters().expect("edits");
        assert_eq!(edits.masks.len(), 2);
        let face = edits.masks.as_slice()[1];
        assert!(face.invert);
        assert_eq!(face.edits.shadows, 15.0, "scaled by Amount");
        assert_eq!(
            face.shape,
            image_domain::LocalShape::Radial {
                centre: (0.25, 0.75),
                radius: (0.125, 0.25),
                angle: -30.0,
                feather: 0.25,
                roundness: 0.5,
            }
        );

        // Names, hidden masks and masks without an edit or amount do not
        // reach the render key; a hidden mask does not render.
        let mut renamed = decoded.clone();
        renamed.adjustments.masks[0].name = "Heaven".to_owned();
        renamed
            .adjustments
            .masks
            .push(Mask::new("Empty", MaskShape::RADIAL));
        renamed.adjustments.masks.push(Mask {
            visible: false,
            ..settings.adjustments.masks[0].clone()
        });
        renamed.adjustments.masks.push(Mask {
            amount: 0.0,
            ..settings.adjustments.masks[0].clone()
        });
        assert_eq!(renamed.render_key(), key);
        assert_eq!(renamed.to_edit_parameters().expect("edits").masks.len(), 2);
        let mut hidden = decoded.clone();
        hidden.adjustments.masks[1].visible = false;
        assert_ne!(hidden.render_key(), key);
        hidden.adjustments.masks[0].visible = false;
        assert_eq!(hidden.render_key(), plain_key);
        assert!(hidden.to_edit_parameters().expect("edits").masks.is_empty());

        // Schema 16 had no masks: a stray `masks` is dropped.
        let schema_16 = encoded.replace(r#""schema_version":29"#, r#""schema_version":16"#);
        let migrated = DevelopSettings::decode(&schema_16).expect("migrate");
        assert!(migrated.adjustments.masks.is_empty());
        assert_eq!(migrated.encode(), plain);

        // Loaded masks are clamped and capped at 16; an unknown kind is
        // rejected.
        let loaded = DevelopSettings::decode(
            r#"{"schema_version":29,"adjustments":{"masks":[{"kind":"linear","start":{"x":-5,"y":0},"end":{"x":0.5,"y":9}, "amount":140,"edits":{"exposure":-7,"saturation":250}}]}}"#,
        )
        .expect("decode");
        let mask = &loaded.adjustments.masks[0];
        assert_eq!(
            mask.shape,
            MaskShape::Linear {
                start: MaskPoint::new(-1.0, 0.0),
                end: MaskPoint::new(0.5, 2.0)
            }
        );
        assert_eq!(mask.amount, 100.0);
        assert_eq!((mask.edits.exposure, mask.edits.saturation), (-4.0, 100.0));
        let many = format!(
            r#"{{"schema_version":29,"adjustments":{{"masks":[{}]}}}}"#,
            vec![r#"{"kind":"radial","centre":{"x":0.5,"y":0.5},"radius":{"x":0.1,"y":0.1},"edits":{"exposure":0.1}}"#; 40].join(",")
        );
        let capped = DevelopSettings::decode(&many).expect("decode");
        assert_eq!(capped.adjustments.masks.len(), image_domain::MAX_MASKS);
        for malformed in [
            r#"{"schema_version":29,"adjustments":{"masks":[{"kind":"lasso"}]}}"#,
            r#"{"schema_version":29,"adjustments":{"masks":[{"kind":"radial"}]}}"#,
            r#"{"schema_version":29,"adjustments":{"masks":{}}}"#,
        ] {
            assert!(
                matches!(
                    DevelopSettings::decode(malformed),
                    Err(SettingsError::Malformed(_))
                ),
                "{malformed}"
            );
        }
    }

    #[test]
    fn sharpening_is_pinned_omitted_while_default_and_migrates_from_schema_5() {
        let mut settings = DevelopSettings::default();
        let plain = settings.encode();
        assert!(!plain.contains("detail"), "{plain}");
        let plain_key = settings.render_key();
        settings.adjustments.detail.sharpen_amount = 90.0;
        settings.adjustments.detail.sharpen_masking = 35.0;
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"detail":{"sharpen_amount":90.0,"sharpen_masking":35.0}}}"#
        );
        let decoded = DevelopSettings::decode(&encoded).expect("decode");
        assert_eq!(decoded, settings);
        assert_eq!(
            decoded.to_edit_parameters().expect("edits").sharpening,
            image_domain::SharpeningControls {
                amount: 90.0,
                masking: 35.0,
                ..image_domain::SharpeningControls::DEFAULT
            }
        );
        assert_ne!(decoded.render_key(), plain_key);
        // Back at the defaults, the document and render key are unchanged.
        settings.adjustments.detail = DetailAdjustments::default();
        assert_eq!(settings.encode(), plain);
        assert_eq!(settings.render_key(), plain_key);

        // Schema 5 had no sharpening controls: a stray `detail` is dropped,
        // and the document keeps its shape and render key.
        let schema_5 = r#"{"schema_version":5,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"detail":{"sharpen_amount":150}}}"#;
        let migrated = DevelopSettings::decode(schema_5).expect("migrate");
        assert!(migrated.adjustments.detail.is_default());
        assert_eq!(migrated.encode(), plain);
        assert_eq!(migrated.render_key(), plain_key);
        assert_eq!(
            migrated.to_edit_parameters().expect("edits").sharpening,
            image_domain::SharpeningControls::DEFAULT
        );

        let clamped = DevelopSettings::decode(
            r#"{"schema_version":6,"adjustments":{"detail":{"sharpen_amount":400,"sharpen_radius":0.1,"sharpen_detail":-5,"sharpen_masking":101}}}"#,
        )
        .expect("decode");
        assert_eq!(
            clamped.adjustments.detail.sharpening(),
            image_domain::SharpeningControls {
                amount: 150.0,
                radius: 0.5,
                detail: 0.0,
                masking: 100.0
            }
        );
        assert!(matches!(
            DevelopSettings::decode(
                r#"{"schema_version":6,"adjustments":{"detail":{"sharpen_radius":"x"}}}"#
            ),
            Err(SettingsError::Malformed(_))
        ));
    }

    #[test]
    fn black_white_is_pinned_omitted_while_off_and_migrates_from_schema_6() {
        let mut settings = DevelopSettings::default();
        let plain = settings.encode();
        assert!(!plain.contains("black_white"), "{plain}");
        let plain_key = settings.render_key();
        settings.adjustments.black_white =
            BlackWhiteAdjustments::with_filter(BlackWhiteFilter::Orange);
        settings.adjustments.black_white.purple = 25.0;
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"black_white":{"enabled":true,"red":28.0,"orange":16.0,"yellow":3.0,"green":-10.0,"aqua":-13.0,"blue":-99.0,"purple":25.0,"magenta":17.0}}}"#
        );
        let decoded = DevelopSettings::decode(&encoded).expect("decode");
        assert_eq!(decoded, settings);
        assert_eq!(decoded.adjustments.black_white.filter(), None);
        let mut mix = BlackWhiteFilter::Orange.mix();
        mix[6] = 25.0;
        assert_eq!(
            decoded
                .to_edit_parameters()
                .expect("edits")
                .tone
                .black_white,
            BlackWhite { enabled: true, mix }
        );
        assert_ne!(decoded.render_key(), plain_key);

        // Off, the mix is kept and still keyed (turning the conversion back
        // on restores it); only off with a neutral mix is the default.
        settings.adjustments.black_white.enabled = false;
        assert!(settings.encode().contains(r#""black_white":{"red":28.0"#));
        assert!(
            settings
                .to_edit_parameters()
                .expect("edits")
                .tone
                .is_identity()
        );
        settings.adjustments.black_white = BlackWhiteAdjustments::default();
        assert_eq!(settings.encode(), plain);
        assert_eq!(settings.render_key(), plain_key);
        // Neutral but on is not the default: the photo is grey.
        settings.adjustments.black_white.enabled = true;
        assert_eq!(
            settings.adjustments.black_white.filter(),
            Some(BlackWhiteFilter::Neutral)
        );
        assert!(
            settings
                .encode()
                .contains(r#""black_white":{"enabled":true}"#)
        );

        // Schema 6 had no black & white: a stray `black_white` is dropped,
        // and the document keeps its shape and render key.
        let schema_6 = r#"{"schema_version":6,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"black_white":{"enabled":true,"red":50}}}"#;
        let migrated = DevelopSettings::decode(schema_6).expect("migrate");
        assert!(migrated.adjustments.black_white.is_default());
        assert_eq!(migrated.encode(), plain);
        assert_eq!(migrated.render_key(), plain_key);

        let clamped = DevelopSettings::decode(
            r#"{"schema_version":9,"adjustments":{"black_white":{"enabled":true,"red":400,"blue":-101.5}}}"#,
        )
        .expect("decode");
        assert_eq!(clamped.adjustments.black_white.red, 100.0);
        assert_eq!(clamped.adjustments.black_white.blue, -100.0);
        for malformed in [
            r#"{"schema_version":9,"adjustments":{"black_white":{"enabled":1}}}"#,
            r#"{"schema_version":9,"adjustments":{"black_white":{"green":"x"}}}"#,
        ] {
            assert!(matches!(
                DevelopSettings::decode(malformed),
                Err(SettingsError::Malformed(_))
            ));
        }
    }

    #[test]
    fn schema_one_migrates_to_the_as_shot_framing() {
        let migrated = DevelopSettings::decode(
            r#"{"schema_version":1,"process_version":1,"adjustments":{"light":{"exposure_ev":0.5},"geometry":{"quarter_turns":2}}}"#,
        )
        .expect("migrate");
        assert_eq!(migrated, exposure(0.5));
        assert!(migrated.adjustments.geometry.is_default());
        assert!(migrated.encode().starts_with(r#"{"schema_version":29,"#));
    }

    #[test]
    fn loaded_geometry_is_clamped_and_non_finite_geometry_fails() {
        let clamped = DevelopSettings::decode(
            r#"{"schema_version":2,"adjustments":{"geometry":{"crop":{"x":0.8,"y":-1,"width":0.5,"height":3},"straighten_degrees":90,"quarter_turns":6}}}"#,
        )
        .expect("decode");
        let geometry = clamped.adjustments.geometry;
        assert_eq!(geometry.crop, Some(CropRect::new(0.5, 0.0, 0.5, 1.0)));
        assert_eq!(geometry.straighten_degrees, 45.0);
        assert_eq!(geometry.quarter_turns, 2);
        assert!(geometry.is_valid());
        assert!(matches!(
            DevelopSettings::decode(
                r#"{"schema_version":2,"adjustments":{"geometry":{"quarter_turns":-1}}}"#
            ),
            Err(SettingsError::Malformed(_))
        ));
        assert!(matches!(
            sanitized_geometry(Geometry {
                straighten_degrees: f32::NAN,
                ..Geometry::default()
            }),
            Err(SettingsError::NonFiniteValue {
                control: "geometry.straighten"
            })
        ));
        assert!(matches!(
            sanitized_geometry(Geometry {
                crop: Some(CropRect::new(0.0, f32::INFINITY, 1.0, 1.0)),
                ..Geometry::default()
            }),
            Err(SettingsError::NonFiniteValue {
                control: "geometry.crop"
            })
        ));
    }

    #[test]
    fn schema_one_tolerates_missing_and_unknown_fields() {
        let minimal = DevelopSettings::decode(r#"{"schema_version":1}"#).expect("minimal");
        assert_eq!(minimal.adjustments, Adjustments::default());
        assert_eq!(
            minimal.process_version,
            DevelopSettings::UNVERSIONED_PROCESS
        );

        let partial = DevelopSettings::decode(
            r#"{"schema_version":1,"process_version":1,"adjustments":{"light":{},"color":{"x":1}},"note":"x"}"#,
        )
        .expect("partial");
        assert_eq!(partial.adjustments, Adjustments::default());
    }

    #[test]
    fn missing_process_never_means_latest_by_accident() {
        let legacy = DevelopSettings::decode(
            r#"{"schema_version":1,"adjustments":{"light":{"exposure_ev":-0.5}}}"#,
        )
        .expect("decode");
        assert_eq!(legacy.process_version, ProcessVersion::V1);
        assert_eq!(legacy.adjustments.light.exposure_ev, -0.5);
    }

    #[test]
    fn newer_schema_unknown_process_and_garbage_are_rejected() {
        assert!(matches!(
            DevelopSettings::decode(r#"{"schema_version":30}"#),
            Err(SettingsError::NewerSchema {
                found: 30,
                supported: 29
            })
        ));
        assert!(matches!(
            DevelopSettings::decode(r#"{"schema_version":0}"#),
            Err(SettingsError::UnsupportedSchema(0))
        ));
        assert!(matches!(
            DevelopSettings::decode(r#"{"schema_version":27,"process_version":19}"#),
            Err(SettingsError::UnsupportedSchema(27))
        ));
        assert!(matches!(
            DevelopSettings::decode(r#"{"schema_version":1,"process_version":20}"#),
            Err(SettingsError::UnknownProcess(20))
        ));
        assert!(matches!(
            DevelopSettings::decode(r#"{"process_version":1}"#),
            Err(SettingsError::Malformed(_))
        ));
        assert!(matches!(
            DevelopSettings::decode("not json"),
            Err(SettingsError::Malformed(_))
        ));
        assert!(matches!(
            DevelopSettings::decode(
                r#"{"schema_version":1,"adjustments":{"light":{"exposure_ev":"x"}}}"#
            ),
            Err(SettingsError::Malformed(_))
        ));
    }

    #[test]
    fn stored_process_seventeen_is_not_implicitly_upgraded() {
        let document = r#"{"schema_version":29,"process_version":17,"adjustments":{"light":{"exposure_ev":1.25}}}"#;
        let settings = DevelopSettings::decode(document).expect("existing process 17");
        assert_eq!(settings.process_version, ProcessVersion::V17);
        assert_eq!(settings.encode(), document);
        assert_eq!(
            DevelopSettings::default().process_version,
            ProcessVersion::V19
        );
    }

    #[test]
    fn out_of_range_values_clamp_and_non_finite_values_fail() {
        let clamped = DevelopSettings::decode(
            r#"{"schema_version":1,"adjustments":{"light":{"exposure_ev":9.5}}}"#,
        )
        .expect("decode");
        assert_eq!(clamped.adjustments.light.exposure_ev, 5.0);
        assert!(matches!(
            DevelopSettings::decode(
                r#"{"schema_version":1,"adjustments":{"light":{"exposure_ev":1e40}}}"#
            ),
            Err(SettingsError::NonFiniteValue { .. }) | Err(SettingsError::Malformed(_))
        ));
    }

    #[test]
    fn legacy_exposure_column_migrates_exactly_under_the_unversioned_process() {
        let migrated = DevelopSettings::from_legacy_exposure_ev(1.75).expect("legacy");
        assert_eq!(migrated, exposure(1.75));
        assert_eq!(
            DevelopSettings::from_legacy_exposure_ev(-1.234_567)
                .expect("legacy")
                .adjustments
                .light
                .exposure_ev,
            -1.234_567_f32,
            "legacy values are not re-rounded to the display precision"
        );
        assert!(DevelopSettings::from_legacy_exposure_ev(f64::NAN).is_err());
        let reencoded = DevelopSettings::decode(&migrated.encode()).expect("reencode");
        assert_eq!(reencoded, migrated);
    }

    #[test]
    fn render_key_tracks_values_and_process_but_not_storage_schema() {
        let base = exposure(0.5);
        assert_eq!(base.render_key(), exposure(0.5).render_key());
        assert_ne!(base.render_key(), exposure(0.75).render_key());
        let decoded = DevelopSettings::decode(&base.encode()).expect("decode");
        assert_eq!(decoded.render_key(), base.render_key());
        assert_eq!(base.render_key().to_string().len(), 64);
        // Only one process exists today; distinct processes must produce
        // distinct keys because the process number is hashed with the values.
        let rendered = serde_json::to_string(&RenderKeyInput {
            process_version: ProcessVersion::V1.number(),
            adjustments: &base.adjustments,
            lut_missing: false,
            profile_file: None,
            film_skipped: None,
            film_camera_diffusion: false,
        })
        .expect("json");
        assert!(rendered.starts_with(r#"{"process_version":1,"#));
        assert!(!rendered.contains("lut"));
    }

    const LUT_ID: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    /// Schema 21 adds the camera profile (#254): written only when chosen,
    /// canonical, it reaches the render parameters and moves the render
    /// key; schema 20 documents load without one (a stray one is dropped).
    #[test]
    fn the_profile_is_pinned_omitted_while_absent_and_migrates_from_schema_20() {
        let plain = DevelopSettings {
            process_version: ProcessVersion::V19,
            ..DevelopSettings::default()
        };
        assert!(!plain.encode().contains("profile\""), "{}", plain.encode());
        assert_eq!(plain.to_edit_parameters().expect("valid").profile, None);
        assert_eq!(
            plain.profile_file(Some("Lysarkiv Test Camera"), false),
            None
        );

        let mut settings = plain.clone();
        settings.adjustments.profile =
            ProfileAdjustments::from_file("  Lysarkiv Synthetic ", &"AB".repeat(32));
        assert_eq!(settings.adjustments.profile.name, "Lysarkiv Synthetic");
        assert_eq!(settings.adjustments.profile.hash, "ab".repeat(32));
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            format!(
                r#"{{"schema_version":29,"process_version":19,"adjustments":{{"profile":{{"name":"Lysarkiv Synthetic","hash":"{}"}},"light":{{"exposure_ev":0.0}}}}}}"#,
                "ab".repeat(32)
            )
        );
        assert_eq!(DevelopSettings::decode(&encoded).expect("decode"), settings);
        assert_eq!(
            settings.to_edit_parameters().expect("valid").profile,
            Some(ProfileChoice::new("Lysarkiv Synthetic", &"ab".repeat(32)))
        );
        assert_ne!(settings.render_key(), plain.render_key());

        // For a photo whose camera is known, the key says which file it
        // renders with, or that it is missing: installing the profile is
        // a new picture.
        let dir = std::env::temp_dir().join(format!("lysarkiv254-settings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("profiles folder");
        camera_profiles::set_dirs(vec![dir.clone()]);
        let camera = Some("Lysarkiv Test Camera");
        let settled = |settings: &DevelopSettings| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            loop {
                let file = settings.profile_file(camera, false).expect("chosen");
                if file != PROFILE_PENDING {
                    assert_eq!(
                        settings.settled_render_key_for(camera),
                        Some(settings.render_key_for(camera))
                    );
                    assert_eq!(
                        settings.resolved_render_key_for(camera),
                        settings.render_key_for(camera)
                    );
                    return (file, settings.render_key_for(camera));
                }
                assert_eq!(settings.settled_render_key_for(camera), None);
                assert!(std::time::Instant::now() < deadline, "still pending");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        let (file, missing_key) = settled(&settings);
        assert_eq!(file, "missing");
        assert_ne!(missing_key, settings.render_key());
        let parts =
            camera_profiles::synthetic_parts("Lysarkiv Synthetic", "Lysarkiv Test Camera", 1.0);
        let bytes = camera_profiles::write(&parts);
        std::fs::write(dir.join("synthetic.dcp"), &bytes).expect("profile");
        camera_profiles::set_dirs(vec![dir.clone()]);
        let (file, present_key) = settled(&settings);
        assert_eq!(file, camera_profiles::hash_of(&bytes));
        assert_ne!(present_key, missing_key);
        assert_eq!(plain.render_key_for(camera), plain.render_key());
        std::fs::remove_dir_all(&dir).ok();

        // By name only, and a hash that is not a SHA-256 is dropped.
        let named = ProfileAdjustments::named("Adobe Standard");
        assert_eq!(named, ProfileAdjustments::from_file("Adobe Standard", "x1"));
        assert_eq!(named.hash, "");
        assert_eq!(
            ProfileAdjustments::from_file(" ", &"ab".repeat(32)),
            ProfileAdjustments::default()
        );
        let loaded = DevelopSettings::decode(
            r#"{"schema_version":29,"adjustments":{"profile":{"name":"Adobe Standard","hash":"nope"}}}"#,
        )
        .expect("decode");
        assert_eq!(loaded.adjustments.profile, named);

        // Schema 20 had no profile: a stray one is dropped.
        let schema_20 = r#"{"schema_version":20,"process_version":19,"adjustments":{"profile":{"name":"Adobe Standard"},"light":{"exposure_ev":0.0}}}"#;
        let migrated = DevelopSettings::decode(schema_20).expect("migrate 20");
        assert!(migrated.adjustments.profile.is_default());
        assert_eq!(
            migrated.encode(),
            r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0}}}"#
        );
    }

    /// Schema 24 adds the explicit unnamed profile choice (#293): *Embedded*
    /// and *None* are pinned, round trip and are distinct render keys; no
    /// choice is not written, so a schema 23 document loads, renders (the
    /// embedded profile allowed) and keys exactly as before; a stray
    /// `embedded` in an older document is dropped, and a name has none.
    #[test]
    fn the_unnamed_profile_choice_is_pinned_and_old_documents_render_as_before() {
        let schema_23 = r#"{"schema_version":23,"process_version":14,"adjustments":{"light":{"exposure_ev":0.5}}}"#;
        let old = DevelopSettings::decode(schema_23).expect("migrate 23");
        assert!(old.adjustments.profile.is_default());
        assert_eq!(old.encode(), schema_23.replace(":23,", ":29,"));
        let params = old.to_edit_parameters().expect("valid");
        assert_eq!(params.profile, None);
        assert!(params.embedded_profile);
        assert_eq!(
            params,
            EditParameters::with_process(ProcessVersion::V14, ExposureEv::new(0.5).unwrap())
        );
        let key_input = serde_json::to_string(&RenderKeyInput {
            process_version: old.process_version.number(),
            adjustments: &old.adjustments,
            lut_missing: false,
            profile_file: None,
            film_skipped: None,
            film_camera_diffusion: false,
        })
        .expect("json");
        assert_eq!(
            key_input,
            r#"{"process_version":14,"adjustments":{"light":{"exposure_ev":0.5}}}"#
        );

        let with = |profile: ProfileAdjustments| DevelopSettings {
            adjustments: Adjustments {
                profile,
                ..old.adjustments.clone()
            },
            ..old.clone()
        };
        let embedded = with(ProfileAdjustments::embedded());
        let none = with(ProfileAdjustments::none());
        assert_eq!(
            embedded.encode(),
            r#"{"schema_version":29,"process_version":14,"adjustments":{"profile":{"embedded":true},"light":{"exposure_ev":0.5}}}"#
        );
        assert_eq!(
            none.encode(),
            r#"{"schema_version":29,"process_version":14,"adjustments":{"profile":{"embedded":false},"light":{"exposure_ev":0.5}}}"#
        );
        for settings in [&embedded, &none] {
            assert_eq!(
                &DevelopSettings::decode(&settings.encode()).expect("decode"),
                settings
            );
            assert!(!settings.adjustments.profile.is_default());
            assert_eq!(
                settings.profile_file(Some("Apple iPhone 15 Pro"), false),
                None
            );
        }
        let embedded_params = embedded.to_edit_parameters().expect("valid");
        assert_eq!(
            (embedded_params.profile, embedded_params.embedded_profile),
            (None, true)
        );
        let none_params = none.to_edit_parameters().expect("valid");
        assert_eq!(
            (none_params.profile, none_params.embedded_profile),
            (None, false)
        );
        assert!(none.adjustments.profile.is_none());
        let keys = [old.render_key(), embedded.render_key(), none.render_key()];
        assert_ne!(keys[0], keys[1]);
        assert_ne!(keys[0], keys[2]);
        assert_ne!(keys[1], keys[2]);

        // A name has no unnamed choice.
        let named = DevelopSettings::decode(
            r#"{"schema_version":29,"adjustments":{"profile":{"name":"Adobe Standard","embedded":false}}}"#,
        )
        .expect("decode");
        assert_eq!(
            named.adjustments.profile,
            ProfileAdjustments::named("Adobe Standard")
        );

        // Schema 23 had no unnamed choice: a stray one is dropped.
        let stray = DevelopSettings::decode(
            r#"{"schema_version":23,"process_version":14,"adjustments":{"profile":{"embedded":false},"light":{"exposure_ev":0.5}}}"#,
        )
        .expect("migrate 23");
        assert_eq!(stray, old);
    }

    /// Schema 25 adds Detail ▸ Noise Reduction (#321): omitted at the
    /// defaults (so documents and render keys keep their shape), pinned when
    /// edited, read by the render from process 17 only, kept on an older
    /// process (where a later update to process 17 renders them), dropped
    /// from schema 24 documents, which had none, and clamped into range.
    #[test]
    fn noise_reduction_is_pinned_omitted_at_defaults_and_migrates_from_schema_24() {
        let mut settings = DevelopSettings::default();
        let plain = settings.encode();
        let plain_key = settings.render_key();
        assert_eq!(
            settings.to_edit_parameters().expect("edits").noise,
            NoiseReductionControls::DEFAULT
        );
        settings.adjustments.detail.noise_luminance = 40.0;
        settings.adjustments.detail.noise_luminance_contrast = 15.0;
        settings.adjustments.detail.noise_color = 50.0;
        settings.adjustments.detail.noise_color_smoothness = 70.0;
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"detail":{"noise_luminance":40.0,"noise_luminance_contrast":15.0,"noise_color":50.0,"noise_color_smoothness":70.0}}}"#
        );
        assert_eq!(DevelopSettings::decode(&encoded).expect("decode"), settings);
        assert_ne!(settings.render_key(), plain_key);
        let noise = settings.to_edit_parameters().expect("edits").noise;
        assert_eq!(
            noise,
            NoiseReductionControls {
                luminance: 40.0,
                luminance_contrast: 15.0,
                colour: 50.0,
                colour_smoothness: 70.0,
                ..NoiseReductionControls::DEFAULT
            }
        );

        // On process 16 the fields are kept (pasted, they survive a save),
        // and update to process 17 renders them.
        let older = DevelopSettings {
            process_version: ProcessVersion::V16,
            ..settings.clone()
        };
        let reloaded = DevelopSettings::decode(&older.encode()).expect("decode");
        assert_eq!(reloaded.adjustments.detail, settings.adjustments.detail);

        settings.adjustments.detail = DetailAdjustments::default();
        assert_eq!(settings.encode(), plain);
        assert_eq!(settings.render_key(), plain_key);

        // Schema 24 had no noise reduction: stray values are dropped, the
        // rest of Detail is kept.
        let schema_24 = r#"{"schema_version":24,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"detail":{"texture":20.0,"noise_luminance":60,"noise_color":0}}}"#;
        let migrated = DevelopSettings::decode(schema_24).expect("migrate 24");
        assert_eq!(
            migrated.encode(),
            r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"detail":{"texture":20.0}}}"#
        );

        let clamped = DevelopSettings::decode(
            r#"{"schema_version":29,"adjustments":{"detail":{"noise_luminance":150,"noise_color":-4}}}"#,
        )
        .expect("clamps");
        assert_eq!(
            (
                clamped.adjustments.detail.noise_luminance,
                clamped.adjustments.detail.noise_color
            ),
            (100.0, 0.0)
        );
    }

    /// Film grain (#265, schema 22) is pinned, omitted at its defaults (so
    /// documents and render keys keep their shape), reaches the render,
    /// is dropped from schema 21 documents, which had none, and is clamped
    /// into range.
    #[test]
    fn grain_is_pinned_omitted_at_defaults_and_migrates_from_schema_21() {
        let mut settings = DevelopSettings::default();
        let plain = settings.encode();
        let plain_key = settings.render_key();
        settings.adjustments.effects.grain_amount = 35.0;
        settings.adjustments.effects.grain_roughness = 70.0;
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"effects":{"grain_amount":35.0,"grain_roughness":70.0}}}"#
        );
        assert_eq!(DevelopSettings::decode(&encoded).expect("decode"), settings);
        assert_ne!(settings.render_key(), plain_key);
        let edits = settings.to_edit_parameters().expect("edits");
        assert_eq!(
            edits.grain,
            Grain {
                amount: 35.0,
                size: 25.0,
                roughness: 70.0
            }
        );

        // Size and Roughness alone, without an amount, are written (they
        // are the user's) but render nothing.
        settings.adjustments.effects.grain_amount = 0.0;
        assert!(
            !settings
                .to_edit_parameters()
                .expect("edits")
                .grain
                .is_active()
        );
        settings.adjustments.effects = EffectsAdjustments::default();
        assert_eq!(settings.encode(), plain);
        assert_eq!(settings.render_key(), plain_key);

        // Schema 21 had no grain: stray values are dropped, the rest of
        // Effects is kept.
        let schema_21 = r#"{"schema_version":21,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"effects":{"vignette":-30.0,"grain_amount":60,"grain_size":10}}}"#;
        let migrated = DevelopSettings::decode(schema_21).expect("migrate 21");
        assert_eq!(
            migrated.encode(),
            r#"{"schema_version":29,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"effects":{"vignette":-30.0}}}"#
        );
        let only_grain = r#"{"schema_version":21,"process_version":19,"adjustments":{"light":{"exposure_ev":0.0},"effects":{"grain_amount":60}}}"#;
        let migrated = DevelopSettings::decode(only_grain).expect("migrate 21");
        assert_eq!(migrated.encode(), plain);
        assert_eq!(migrated.render_key(), plain_key);

        let clamped = DevelopSettings::decode(
            r#"{"schema_version":22,"adjustments":{"effects":{"grain_amount":250,"grain_size":-5,"grain_roughness":101}}}"#,
        )
        .expect("clamps");
        assert_eq!(
            clamped.adjustments.effects.grain(),
            Grain {
                amount: 100.0,
                size: 0.0,
                roughness: 100.0
            }
        );
    }

    #[test]
    fn lut_is_pinned_omitted_while_absent_and_round_trips() {
        let mut settings = exposure(0.0);
        settings.process_version = ProcessVersion::V6;
        settings.adjustments.lut = LutAdjustments {
            strength: 65.0,
            ..LutAdjustments::with_lut(LUT_ID, "Teal F-Log2", LutInput::FLog2)
        };
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            format!(
                r#"{{"schema_version":29,"process_version":6,"adjustments":{{"light":{{"exposure_ev":0.0}},"lut":{{"id":"{LUT_ID}","name":"Teal F-Log2","strength":65.0,"input":"f_log2"}}}}}}"#
            )
        );
        assert_eq!(DevelopSettings::decode(&encoded).expect("decode"), settings);

        // Display input at full strength writes only the reference.
        settings.adjustments.lut = LutAdjustments::with_lut(LUT_ID, "Warm", LutInput::Display);
        assert!(
            settings
                .encode()
                .contains(&format!(r#""lut":{{"id":"{LUT_ID}","name":"Warm"}}"#))
        );

        // No LUT is not written, so earlier documents keep their shape.
        settings.adjustments.lut = LutAdjustments::default();
        assert!(!settings.encode().contains("lut"));
    }

    #[test]
    fn a_film_look_is_pinned_omitted_while_absent_and_migrates_from_schema_28() {
        let mut settings = exposure(0.0);
        settings.adjustments.film = Some(crate::film::tests::look());
        let encoded = settings.encode();
        let (a, b, c, d) = (
            "11".repeat(32),
            "22".repeat(32),
            "33".repeat(32),
            "44".repeat(32),
        );
        assert_eq!(
            encoded,
            format!(
                r#"{{"schema_version":29,"process_version":1,"adjustments":{{"light":{{"exposure_ev":0.0}},"film":{{"model":{{"spektrafilm":"28bf883","version":"0.1.0"}},"stock":{{"sha256":"{a}","name":"Kodak Portra 400"}},"paper":{{"sha256":"{b}","name":"Kodak Portra Endura"}},"table":{{"sha256":"{c}","name":"Arctic 2026"}},"presets":{{"sha256":"{d}","name":"Negs stocks presets"}},"neutral_filters":[0.0,62.5,51.0],"exposure_ev":0.5,"filtration_m":-4.0,"grain_amount":60.0,"development_time":6.5,"slide_view_gain":true,"grey_referenced_couplers":true}}}}}}"#
            )
        );
        assert_eq!(DevelopSettings::decode(&encoded).expect("decode"), settings);

        // At the stock's own settings, only the references, the slide view
        // gain and grey-referenced couplers (on for new looks) are written.
        let plain = crate::FilmLook::new(
            crate::FilmData::new(&a, "Fuji Provia 100F"),
            None,
            crate::FilmData::new(&c, "Arctic 2026"),
        );
        settings.adjustments.film = Some(plain);
        assert!(settings.encode().contains(&format!(
            r#""film":{{"model":{{"spektrafilm":"28bf883","version":"0.1.0"}},"stock":{{"sha256":"{a}","name":"Fuji Provia 100F"}},"table":{{"sha256":"{c}","name":"Arctic 2026"}},"slide_view_gain":true,"grey_referenced_couplers":true}}"#
        )));

        // A look saved before the slide view gain or grey-referenced
        // couplers existed loads with them off, so it renders as it did.
        let old = encoded.replace(
            r#","slide_view_gain":true,"grey_referenced_couplers":true"#,
            "",
        );
        let decoded = DevelopSettings::decode(&old).expect("decode");
        let film = decoded.adjustments.film.expect("film");
        assert!(!film.slide_view_gain && !film.grey_referenced_couplers);

        // No film look is not written, so earlier documents keep their
        // shape and their render keys.
        let without = exposure(0.0);
        assert!(!without.encode().contains("film"));
        let schema_28 = without
            .encode()
            .replace(r#""schema_version":29"#, r#""schema_version":28"#);
        let migrated = DevelopSettings::decode(&schema_28).expect("migrate");
        assert_eq!(migrated, without);
        assert_eq!(migrated.render_key(), without.render_key());

        // Schema 28 ignored unknown fields, so a stray `film` is dropped.
        let stray = encoded.replace(r#""schema_version":29"#, r#""schema_version":28"#);
        assert_eq!(
            DevelopSettings::decode(&stray)
                .expect("migrate")
                .adjustments
                .film,
            None
        );

        // A broken reference fails the document rather than being dropped.
        let broken = encoded.replace(&a, "nope");
        assert!(DevelopSettings::decode(&broken).is_err());
    }

    #[test]
    fn a_film_look_that_cannot_render_says_why_in_the_render_key() {
        let mut settings = exposure(0.0);
        settings.adjustments.film = Some(crate::film::tests::look());
        crate::film::install_stage(None);
        assert_eq!(
            settings.film_status(),
            Some(crate::FilmStatus::NotAvailable)
        );
        let not_available = settings.render_key();
        let rendered = serde_json::to_string(&RenderKeyInput {
            process_version: 18,
            adjustments: &settings.adjustments,
            lut_missing: false,
            profile_file: None,
            film_skipped: Some("not_available"),
            film_camera_diffusion: false,
        })
        .expect("json");
        assert!(rendered.ends_with(r#""film_skipped":"not_available"}"#));

        // Once the stage has its data, the same settings render with it:
        // a different picture, so a different key.
        crate::film::tests::install_everything();
        assert!(
            settings
                .film_status()
                .is_some_and(|status| status.renders())
        );
        assert_ne!(settings.render_key(), not_available);
        crate::film::install_stage(None);
        assert_eq!(settings.render_key(), not_available);
        assert_eq!(exposure(0.0).film_status(), None);
    }

    #[test]
    fn camera_diffusion_invalidates_only_old_active_diffusion_renders() {
        crate::film::tests::install_everything();
        let mut settings = exposure(0.0);
        settings.adjustments.film = Some(crate::film::tests::look());
        let old_key = |settings: &DevelopSettings| {
            let canonical = serde_json::to_vec(&RenderKeyInput {
                process_version: settings.process_version.number(),
                adjustments: &settings.adjustments,
                lut_missing: false,
                profile_file: None,
                film_skipped: None,
                film_camera_diffusion: false,
            })
            .unwrap();
            RenderKey(Sha256::digest(canonical).into())
        };
        assert_eq!(settings.render_key(), old_key(&settings));

        settings.adjustments.film.as_mut().unwrap().diffusion = 25.0;
        let quarter = settings.render_key();
        assert_ne!(quarter, old_key(&settings));
        settings.adjustments.film.as_mut().unwrap().diffusion = 50.0;
        assert_ne!(settings.render_key(), quarter);
        assert_ne!(settings.render_key(), old_key(&settings));
    }

    #[test]
    fn schema_ten_migrates_without_a_lut_and_drops_a_stray_one() {
        let plain = exposure(0.5).encode();
        let schema_10 = plain.replace(r#""schema_version":29"#, r#""schema_version":10"#);
        let migrated = DevelopSettings::decode(&schema_10).expect("migrate");
        assert_eq!(migrated, exposure(0.5));
        assert_eq!(migrated.render_key(), exposure(0.5).render_key());

        let stray = format!(
            r#"{{"schema_version":10,"process_version":1,"adjustments":{{"lut":{{"id":"{LUT_ID}"}}}}}}"#
        );
        let migrated = DevelopSettings::decode(&stray).expect("migrate");
        assert!(migrated.adjustments.lut.is_default());
    }

    #[test]
    fn loaded_luts_are_clamped_canonical_or_rejected() {
        let loud = format!(
            r#"{{"schema_version":29,"adjustments":{{"lut":{{"id":"{}","name":"X","strength":250}}}}}}"#,
            LUT_ID.to_ascii_uppercase()
        );
        let loaded = DevelopSettings::decode(&loud).expect("clamp");
        assert_eq!(loaded.adjustments.lut.id.as_deref(), Some(LUT_ID));
        assert_eq!(loaded.adjustments.lut.strength, 100.0);
        let nameless =
            r#"{"schema_version":29,"adjustments":{"lut":{"name":"orphan","strength":20}}}"#;
        let loaded = DevelopSettings::decode(nameless).expect("canonical");
        assert!(loaded.adjustments.lut.is_default(), "no LUT, no strength");
        for bad in [
            r#"{"schema_version":29,"adjustments":{"lut":{"id":"../../etc/passwd"}}}"#,
            r#"{"schema_version":29,"adjustments":{"lut":{"id":"abc"}}}"#,
            r#"{"schema_version":29,"adjustments":{"lut":{"input":"s_log3"}}}"#,
            r#"{"schema_version":29,"adjustments":{"lut":{"strength":"x"}}}"#,
        ] {
            assert!(DevelopSettings::decode(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_missing_lut_renders_without_it_keeps_the_reference_and_keys_apart() {
        let mut settings = exposure(0.0);
        settings.adjustments.lut =
            LutAdjustments::with_lut("f".repeat(64), "Gone", LutInput::Display);
        assert!(settings.lut_missing());
        let parameters = settings.to_edit_parameters().expect("renders");
        assert_eq!(parameters.lut, None);
        assert_eq!(
            DevelopSettings::decode(&settings.encode()).expect("kept"),
            settings
        );
        // The same reference, present, is a different picture.
        let rendered = serde_json::to_string(&RenderKeyInput {
            process_version: 1,
            adjustments: &settings.adjustments,
            lut_missing: settings.lut_missing(),
            profile_file: None,
            film_skipped: None,
            film_camera_diffusion: false,
        })
        .expect("json");
        assert!(rendered.ends_with(r#""lut_missing":true}"#));
        assert_ne!(settings.render_key(), exposure(0.0).render_key());
    }

    #[test]
    fn a_resolved_lut_reaches_the_render_and_strength_zero_is_inactive() {
        let dir =
            std::env::temp_dir().join(format!("lysarkiv-settings-lut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let source = dir.join("Invert.cube");
        let cube = image_domain::Lut3d::from_fn(3, |[r, g, b]| [1.0 - r, 1.0 - g, 1.0 - b])
            .expect("lut")
            .with_title("settings-test")
            .to_cube();
        std::fs::write(&source, cube).expect("write");
        let entry = crate::luts::LutStore::in_dir(&dir)
            .import(&source, "")
            .expect("import")
            .entry;

        let mut settings = exposure(0.0);
        settings.adjustments.lut = LutAdjustments::with_lut(&entry.id, &entry.name, entry.input);
        assert!(!settings.lut_missing());
        let look = settings
            .to_edit_parameters()
            .expect("parameters")
            .lut
            .expect("resolved");
        assert_eq!(look.strength, 1.0);
        assert_eq!(look.input, LutInput::Display);
        assert!(look.is_active());
        settings.adjustments.lut.strength = 0.0;
        let look = settings.to_edit_parameters().expect("parameters").lut;
        assert!(!look.expect("kept").is_active());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn edit_parameters_carry_the_photo_process() {
        let parameters = exposure(-2.0).to_edit_parameters().expect("parameters");
        assert_eq!(parameters.process, ProcessVersion::V1);
        assert_eq!(parameters.exposure.stops(), -2.0);
    }
}
