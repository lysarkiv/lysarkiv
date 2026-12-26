//! The declarative registry of numeric develop controls.
//!
//! Each numeric control is described exactly once here. The UI builds its
//! slider list, labels, ranges, steps, formatting, and reset targets from
//! this table; settings code clamps and validates through it; history labels
//! use its names. Rendering semantics stay in typed settings and the
//! process-versioned pipeline.
//!
//! Adding a simple numeric control requires a settings field, one entry in
//! [`CONTROLS`], and its pipeline evaluation.

use image_domain::Geometry;

use crate::error::SettingsError;
use crate::settings::{
    Adjustments, DetailAdjustments, LutAdjustments, WhiteBalanceAdjustments, WhiteBalanceMode,
};

/// A stable control identifier of the form `section.name`.
///
/// Identifiers are persisted in history labels, preset groups, and future
/// automation, so an id must never be reused for a different meaning.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ControlId(&'static str);

impl ControlId {
    pub const TEMPERATURE: Self = Self("white_balance.temperature");
    pub const TINT: Self = Self("white_balance.tint");
    pub const EXPOSURE: Self = Self("light.exposure");
    pub const CONTRAST: Self = Self("light.contrast");
    pub const HIGHLIGHTS: Self = Self("light.highlights");
    pub const SHADOWS: Self = Self("light.shadows");
    pub const WHITES: Self = Self("light.whites");
    pub const BLACKS: Self = Self("light.blacks");
    pub const VIBRANCE: Self = Self("color.vibrance");
    pub const SATURATION: Self = Self("color.saturation");
    pub const CURVE_HIGHLIGHTS: Self = Self("tone_curve.highlights");
    pub const CURVE_LIGHTS: Self = Self("tone_curve.lights");
    pub const CURVE_DARKS: Self = Self("tone_curve.darks");
    pub const CURVE_SHADOWS: Self = Self("tone_curve.shadows");
    pub const BW_RED: Self = Self("black_white.red");
    pub const BW_ORANGE: Self = Self("black_white.orange");
    pub const BW_YELLOW: Self = Self("black_white.yellow");
    pub const BW_GREEN: Self = Self("black_white.green");
    pub const BW_AQUA: Self = Self("black_white.aqua");
    pub const BW_BLUE: Self = Self("black_white.blue");
    pub const BW_PURPLE: Self = Self("black_white.purple");
    pub const BW_MAGENTA: Self = Self("black_white.magenta");
    pub const SHARPEN_AMOUNT: Self = Self("detail.sharpen_amount");
    pub const SHARPEN_RADIUS: Self = Self("detail.sharpen_radius");
    pub const SHARPEN_DETAIL: Self = Self("detail.sharpen_detail");
    pub const SHARPEN_MASKING: Self = Self("detail.sharpen_masking");
    pub const TEXTURE: Self = Self("detail.texture");
    pub const CLARITY: Self = Self("detail.clarity");
    pub const TEXTURE_THRESHOLD: Self = Self("detail.texture_threshold");
    pub const CLARITY_SIZE: Self = Self("detail.clarity_size");
    /// Detail ▸ Noise Reduction (#321), process 17 and later.
    pub const NOISE_LUMINANCE: Self = Self("detail.noise_luminance");
    pub const NOISE_LUMINANCE_DETAIL: Self = Self("detail.noise_luminance_detail");
    pub const NOISE_LUMINANCE_CONTRAST: Self = Self("detail.noise_luminance_contrast");
    pub const NOISE_COLOR: Self = Self("detail.noise_color");
    pub const NOISE_COLOR_DETAIL: Self = Self("detail.noise_color_detail");
    pub const NOISE_COLOR_SMOOTHNESS: Self = Self("detail.noise_color_smoothness");
    pub const PERSPECTIVE_VERTICAL: Self = Self("geometry.perspective_vertical");
    pub const PERSPECTIVE_HORIZONTAL: Self = Self("geometry.perspective_horizontal");
    pub const DISTORTION: Self = Self("geometry.distortion");
    pub const LUT_STRENGTH: Self = Self("lut.strength");
    pub const LENS_VIGNETTING: Self = Self("lens.vignetting");
    pub const LENS_VIGNETTING_MIDPOINT: Self = Self("lens.vignetting_midpoint");
    pub const LENS_VIGNETTING_HARDNESS: Self = Self("lens.vignetting_hardness");
    pub const LENS_VIGNETTING_ROUNDNESS: Self = Self("lens.vignetting_roundness");
    pub const LENS_VIGNETTING_X: Self = Self("lens.vignetting_x");
    pub const LENS_VIGNETTING_Y: Self = Self("lens.vignetting_y");
    pub const DEFRINGE_PURPLE_AMOUNT: Self = Self("lens.defringe_purple_amount");
    pub const DEFRINGE_PURPLE_HUE_MIN: Self = Self("lens.defringe_purple_hue_min");
    pub const DEFRINGE_PURPLE_HUE_MAX: Self = Self("lens.defringe_purple_hue_max");
    pub const DEFRINGE_GREEN_AMOUNT: Self = Self("lens.defringe_green_amount");
    pub const DEFRINGE_GREEN_HUE_MIN: Self = Self("lens.defringe_green_hue_min");
    pub const DEFRINGE_GREEN_HUE_MAX: Self = Self("lens.defringe_green_hue_max");
    pub const VIGNETTE: Self = Self("effects.vignette");
    pub const VIGNETTE_MIDPOINT: Self = Self("effects.vignette_midpoint");
    pub const VIGNETTE_ROUNDNESS: Self = Self("effects.vignette_roundness");
    pub const VIGNETTE_FEATHER: Self = Self("effects.vignette_feather");
    pub const VIGNETTE_HIGHLIGHTS: Self = Self("effects.vignette_highlights");
    /// Effects ▸ Grain (#265).
    pub const GRAIN_AMOUNT: Self = Self("effects.grain_amount");
    pub const GRAIN_SIZE: Self = Self("effects.grain_size");
    pub const GRAIN_ROUGHNESS: Self = Self("effects.grain_roughness");
    /// The Colour Mixer's first control (#249): its rows are
    /// `color_mixer.{band}_{hue|saturation|luminance}`.
    pub const MIXER_RED_HUE: Self = Self("color_mixer.red_hue");
    /// Calibration's first control and each primary's first (#249).
    pub const SHADOWS_TINT: Self = Self("calibration.shadows_tint");
    pub const RED_PRIMARY_HUE: Self = Self("calibration.red_hue");
    pub const GREEN_PRIMARY_HUE: Self = Self("calibration.green_hue");
    pub const BLUE_PRIMARY_HUE: Self = Self("calibration.blue_hue");
    /// Colour Grading's controls (#267): each range's
    /// `color_grading.{shadow,midtone,highlight,global}_{hue,saturation,
    /// luminance}`, then Blending and Balance.
    pub const GRADE_SHADOW_HUE: Self = Self("color_grading.shadow_hue");
    pub const GRADE_BLENDING: Self = Self("color_grading.blending");
    pub const GRADE_BALANCE: Self = Self("color_grading.balance");
    /// A masked local adjustment's controls (#198, [`crate::MASK_EDITS`]),
    /// read from and written to one mask rather than the adjustments.
    pub const MASK_AMOUNT: Self = Self("mask.amount");
    pub const MASK_EXPOSURE: Self = Self("mask.exposure");
    pub const MASK_CONTRAST: Self = Self("mask.contrast");
    pub const MASK_HIGHLIGHTS: Self = Self("mask.highlights");
    pub const MASK_SHADOWS: Self = Self("mask.shadows");
    pub const MASK_SATURATION: Self = Self("mask.saturation");
    pub const MASK_TEMPERATURE: Self = Self("mask.temperature");
    pub const MASK_TINT: Self = Self("mask.tint");
    pub const MASK_TEXTURE: Self = Self("mask.texture");
    pub const MASK_CLARITY: Self = Self("mask.clarity");

    pub const fn as_str(self) -> &'static str {
        self.0
    }
}

/// Develop panel sections, which are also the copy/paste and preset groups.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Section {
    /// The camera profile (#254, [`Adjustments::profile`]): which DCP
    /// gives the photo its colour. It travels by name, so each target
    /// finds its own camera's file.
    Profile,
    WhiteBalance,
    Light,
    /// Vibrance and saturation.
    Color,
    /// The Colour Mixer (#249, [`Adjustments::color_mixer`]): the eight
    /// hue bands' Hue, Saturation and Luminance.
    ColorMixer,
    /// The Tone Curve (#248, [`Adjustments::tone_curve`]): the parametric
    /// curve's four region amounts (controls), its splits and the point
    /// curves (structured values, edited on the curve).
    ToneCurve,
    /// Colour Grading (#267, [`Adjustments::color_grading`]): split toning
    /// plus the shadows, midtones, highlights and global tints, with
    /// Blending and Balance.
    ColorGrading,
    /// Black & white (#130): whether the photo is converted, and the
    /// per-hue mix ([`Adjustments::black_white`]).
    BlackWhite,
    /// A film look (#478, [`Adjustments::film`]): the film data it pins,
    /// its model and every Film setting, as one value.
    Film,
    /// A 3D LUT look (#81, [`Adjustments::lut`]): which LUT, its input
    /// encoding and its strength.
    Lut,
    /// Sharpening (#127) and Presence (Texture and Clarity, #128), by the
    /// spatial stage of processes 6 and later.
    Detail,
    /// Crop, straighten, quarter turns, flip and perspective
    /// ([`Adjustments::geometry`] apart from the [`Self::Lens`] fields).
    /// The crop tool edits the crop, angle, turns and flip as one value,
    /// because the crop must stay inside the straightened image;
    /// perspective is an ordinary control (#121), and the crop re-fits to
    /// it when it is framed.
    Geometry,
    /// Lens corrections: whether the lens's own profile corrects its
    /// distortion (#92, `geometry.profile_corrections`), the manual
    /// Distortion amount on top of it (#121, `geometry.distortion`) and,
    /// from process 10, manual vignetting (#189, [`Adjustments::lens`]).
    /// They describe the lens, not the composition, so unlike Crop & Rotate
    /// they travel by default; the profile itself is always the target
    /// photo's own.
    Lens,
    /// Creative effects (#189, [`Adjustments::effects`]): the post-crop
    /// vignette, and later film grain (#188).
    Effects,
    /// Calibration (#249, [`Adjustments::calibration`]): the red, green
    /// and blue primaries' Hue and Saturation and the Shadows' Tint.
    Calibration,
    /// Spot removal (#131): healed and cloned spots
    /// ([`Adjustments::spots`]), edited with the spot tool.
    Spots,
    /// Masked local adjustments (#198, [`Adjustments::masks`]): linear and
    /// radial masks in the as-shot frame, each with its own edits.
    Masks,
}

impl Section {
    pub const ALL: [Self; 17] = [
        Self::WhiteBalance,
        Self::Light,
        Self::Color,
        Self::ColorMixer,
        Self::ToneCurve,
        Self::ColorGrading,
        Self::BlackWhite,
        Self::Film,
        Self::Lut,
        Self::Detail,
        Self::Geometry,
        Self::Lens,
        Self::Effects,
        Self::Calibration,
        Self::Profile,
        Self::Spots,
        Self::Masks,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Profile => "profile",
            Self::WhiteBalance => "white_balance",
            Self::Light => "light",
            Self::Color => "color",
            Self::ColorMixer => "color_mixer",
            Self::ToneCurve => "tone_curve",
            Self::ColorGrading => "color_grading",
            Self::BlackWhite => "black_white",
            Self::Film => "film",
            Self::Lut => "lut",
            Self::Detail => "detail",
            Self::Geometry => "geometry",
            Self::Lens => "lens",
            Self::Effects => "effects",
            Self::Calibration => "calibration",
            Self::Spots => "spots",
            Self::Masks => "masks",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Profile => "Profile",
            Self::WhiteBalance => "White Balance",
            Self::Light => "Light",
            Self::Color => "Colour",
            Self::ColorMixer => "Colour Mixer",
            Self::ToneCurve => "Tone Curve",
            Self::ColorGrading => "Colour Grading",
            Self::BlackWhite => "Black & White",
            Self::Film => "Film",
            Self::Lut => "LUT",
            Self::Detail => "Detail",
            Self::Geometry => "Crop & Rotate",
            Self::Lens => "Lens",
            Self::Effects => "Effects",
            Self::Calibration => "Calibration",
            Self::Spots => "Spot Removal",
            Self::Masks => "Masks",
        }
    }

    /// Resets this section's values in `adjustments` to their defaults.
    pub fn reset(self, adjustments: &mut Adjustments) {
        for control in controls_in(self) {
            control.reset(adjustments);
        }
        match self {
            Self::Geometry => {
                adjustments.geometry = Geometry {
                    distortion: adjustments.geometry.distortion,
                    profile_corrections: adjustments.geometry.profile_corrections,
                    ..Geometry::default()
                };
            }
            Self::Lens => adjustments.geometry.profile_corrections = true,
            Self::BlackWhite => adjustments.black_white = Default::default(),
            Self::ToneCurve => adjustments.tone_curve = Default::default(),
            Self::Film => adjustments.film = None,
            Self::Lut => adjustments.lut = Default::default(),
            Self::Profile => adjustments.profile = Default::default(),
            Self::Spots => adjustments.spots.clear(),
            Self::Masks => adjustments.masks.clear(),
            Self::Effects => adjustments.effects.vignette_style = Default::default(),
            _ => {}
        }
    }

    /// Whether this section of `adjustments` holds its default values.
    pub fn is_default(self, adjustments: &Adjustments) -> bool {
        controls_in(self).all(|control| control.is_default(adjustments))
            && match self {
                Self::Geometry => Geometry {
                    distortion: 0.0,
                    profile_corrections: true,
                    ..adjustments.geometry
                }
                .is_default(),
                Self::Lens => adjustments.geometry.profile_corrections,
                Self::BlackWhite => adjustments.black_white.is_default(),
                Self::ToneCurve => adjustments.tone_curve.is_default(),
                Self::Film => adjustments.film.is_none(),
                Self::Lut => adjustments.lut.is_default(),
                Self::Profile => adjustments.profile.is_default(),
                Self::Spots => adjustments.spots.is_empty(),
                Self::Masks => adjustments.masks.is_empty(),
                Self::Effects => adjustments.effects.vignette_style == Default::default(),
                _ => true,
            }
    }

    /// Copies this section's values from `from` into `to` (copy/paste,
    /// sync and presets): every registry control of the section plus any
    /// structured value the section owns.
    pub fn copy(self, from: &Adjustments, to: &mut Adjustments) {
        for control in controls_in(self) {
            (control.setter)(to, control.get(from));
        }
        // Exhaustive on purpose: a new section must say which structured
        // (non-slider) values it owns.
        match self {
            // The mode travels with the values: As Shot and Auto resolve on
            // the target photo, presets and Custom copy their values.
            Self::WhiteBalance => to.white_balance = from.white_balance,
            Self::Light
            | Self::Color
            | Self::ColorMixer
            | Self::ColorGrading
            | Self::Detail
            | Self::Calibration => {}
            // The vignette's style travels with its amount (#197).
            Self::Effects => to.effects.vignette_style = from.effects.vignette_style,
            // Whether the photo is black and white travels with its mix.
            Self::BlackWhite => to.black_white = from.black_white.clone(),
            // The curve travels whole: its splits and points with its
            // amounts.
            Self::ToneCurve => to.tone_curve = from.tone_curve.clone(),
            // A look travels whole: the LUT, its input and its strength.
            // A film look travels whole, with the data it pins (#478).
            Self::Film => to.film = from.film.clone(),
            Self::Lut => to.lut = from.lut.clone(),
            // The profile travels by name and file; each target resolves
            // it for its own camera (#254).
            Self::Profile => to.profile = from.profile.clone(),
            Self::Geometry => {
                to.geometry = Geometry {
                    distortion: to.geometry.distortion,
                    profile_corrections: to.geometry.profile_corrections,
                    ..from.geometry
                };
            }
            Self::Lens => to.geometry.profile_corrections = from.geometry.profile_corrections,
            // Dust sits on the sensor, so the spots land on the same
            // sensor pixels of the target (they are in the stored frame).
            Self::Spots => to.spots.clone_from(&from.spots),
            // Masks are in the as-shot frame, so they land at the same
            // relative places of the target, whatever its framing (#198).
            Self::Masks => to.masks.clone_from(&from.masks),
        }
    }

    /// Whether the section owns values beyond its registry controls: what
    /// [`Self::copy`]'s match copies besides them. A preset (#188) keeps
    /// such a section's structured values as a part of its own. Exhaustive
    /// on purpose, like `copy`.
    pub const fn has_structured_values(self) -> bool {
        match self {
            Self::WhiteBalance
            | Self::Effects
            | Self::BlackWhite
            | Self::ToneCurve
            | Self::Film
            | Self::Lut
            | Self::Profile
            | Self::Geometry
            | Self::Lens
            | Self::Spots
            | Self::Masks => true,
            Self::Light
            | Self::Color
            | Self::ColorMixer
            | Self::ColorGrading
            | Self::Detail
            | Self::Calibration => false,
        }
    }

    /// Whether copy and sync include this section unless the user opts in.
    /// Framing is per-photo composition, spots retouch what one shoot
    /// shows (#131) and masks are drawn for one picture (#198), so all
    /// three are opt-in.
    pub const fn copied_by_default(self) -> bool {
        !matches!(self, Self::Geometry | Self::Spots | Self::Masks)
    }

    /// Looks up a section by its stable id.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|section| section.id() == id)
    }
}

/// How a control's value relates to its section.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlKind {
    /// An independent value whose default is its neutral value.
    Value,
    /// A white balance component. Setting it makes the white balance
    /// Custom; resetting it returns the section to As Shot, which is its
    /// default. While the mode is As Shot or Auto the stored value is
    /// neutral and the UI shows the photo's resolved value instead.
    WhiteBalance,
    /// A black & white mix value (#130). Setting it turns black & white on,
    /// since the mix does nothing in colour; resetting it leaves the
    /// conversion on or off.
    BlackWhite,
}

/// One numeric develop control.
#[derive(Debug)]
pub struct ControlSpec {
    pub id: ControlId,
    pub label: &'static str,
    pub section: Section,
    /// The Develop panel heading the control is shown under: its section's
    /// label, or a sub-group of a section (Transform, Lens).
    pub group: &'static str,
    pub minimum: f32,
    pub maximum: f32,
    /// The neutral value used by new photos and resets.
    pub default: f32,
    /// The keyboard/nudge increment.
    pub step: f32,
    /// Decimal places shown, and the resolution interactive edits are
    /// rounded to before they are committed.
    pub precision: u8,
    /// Suffix appended to formatted values, including any leading space.
    pub unit: &'static str,
    pub kind: ControlKind,
    getter: fn(&Adjustments) -> f32,
    setter: fn(&mut Adjustments, f32),
}

/// A tone or colour control (#56): `-100..=100` in whole steps, neutral 0,
/// evaluated by `image_domain::ToneAdjustments` in the final pass.
macro_rules! tone_control {
    ($id:expr, $label:literal, $section:expr, $group:ident . $field:ident) => {
        ControlSpec {
            id: $id,
            label: $label,
            section: $section,
            group: $section.label(),
            minimum: image_domain::ToneAdjustments::MIN,
            maximum: image_domain::ToneAdjustments::MAX,
            default: 0.0,
            step: 5.0,
            precision: 0,
            unit: "",
            kind: ControlKind::Value,
            getter: |adjustments| adjustments.$group.$field,
            setter: |adjustments, value| adjustments.$group.$field = value,
        }
    };
}

/// A black & white mix slider (#130): `-100..=100` in whole steps, neutral
/// 0, evaluated by `image_domain::BlackWhite` in the final pass.
macro_rules! black_white_control {
    ($id:expr, $label:literal, $field:ident) => {
        ControlSpec {
            id: $id,
            label: $label,
            section: Section::BlackWhite,
            group: Section::BlackWhite.label(),
            minimum: image_domain::BlackWhite::MIN,
            maximum: image_domain::BlackWhite::MAX,
            default: 0.0,
            step: 5.0,
            precision: 0,
            unit: "",
            kind: ControlKind::BlackWhite,
            getter: |adjustments| adjustments.black_white.$field,
            setter: |adjustments, value| adjustments.black_white.$field = value,
        }
    };
}

/// A Colour Mixer slider (#249): `-100..=100` in whole steps, neutral 0,
/// evaluated by `image_domain::ColourMixer` in the final pass.
macro_rules! color_mixer_control {
    ($label:literal, $field:ident) => {
        ControlSpec {
            id: ControlId(concat!("color_mixer.", stringify!($field))),
            label: $label,
            section: Section::ColorMixer,
            // Shown under Colour, behind its Mixer disclosure, so the
            // panel still fits a 13" screen.
            group: Section::Color.label(),
            minimum: image_domain::ColourMixer::MIN,
            maximum: image_domain::ColourMixer::MAX,
            default: 0.0,
            step: 5.0,
            precision: 0,
            unit: "",
            kind: ControlKind::Value,
            getter: |adjustments| adjustments.color_mixer.$field,
            setter: |adjustments, value| adjustments.color_mixer.$field = value,
        }
    };
}

/// A Calibration slider (#249): `-100..=100` in whole steps, neutral 0,
/// evaluated by `image_domain::Calibration` in the final pass.
macro_rules! calibration_control {
    ($label:literal, $field:ident) => {
        ControlSpec {
            id: ControlId(concat!("calibration.", stringify!($field))),
            label: $label,
            section: Section::Calibration,
            group: Section::Calibration.label(),
            minimum: image_domain::Calibration::MIN,
            maximum: image_domain::Calibration::MAX,
            default: 0.0,
            step: 5.0,
            precision: 0,
            unit: "",
            kind: ControlKind::Value,
            getter: |adjustments| adjustments.calibration.$field,
            setter: |adjustments, value| adjustments.calibration.$field = value,
        }
    };
}

/// A Colour Grading slider (#267), stored in [`Adjustments::color_grading`]
/// and evaluated by `image_domain::ColourGrading` on the display values:
/// a Hue in degrees, a Saturation or a Luminance, in whole steps.
macro_rules! grading_control {
    ($label:literal, $field:ident, $minimum:expr, $maximum:expr, $default:expr, $unit:literal) => {
        ControlSpec {
            id: ControlId(concat!("color_grading.", stringify!($field))),
            label: $label,
            section: Section::ColorGrading,
            group: Section::ColorGrading.label(),
            minimum: $minimum,
            maximum: $maximum,
            default: $default,
            step: 5.0,
            precision: 0,
            unit: $unit,
            kind: ControlKind::Value,
            getter: |adjustments| adjustments.color_grading.$field,
            setter: |adjustments, value| adjustments.color_grading.$field = value,
        }
    };
    (hue $label:literal, $field:ident) => {
        grading_control!($label, $field, 0.0, 360.0, 0.0, "°")
    };
    (saturation $label:literal, $field:ident) => {
        grading_control!($label, $field, 0.0, 100.0, 0.0, "")
    };
    (luminance $label:literal, $field:ident) => {
        grading_control!($label, $field, -100.0, 100.0, 0.0, "")
    };
}

/// A Tone Curve region amount (#248): `-100..=100` in whole steps,
/// neutral 0, stored in [`Adjustments::tone_curve`] and evaluated by
/// `image_domain::ParametricCurve` on the display values.
macro_rules! curve_control {
    ($id:expr, $label:literal, $field:ident) => {
        ControlSpec {
            id: $id,
            label: $label,
            section: Section::ToneCurve,
            group: Section::ToneCurve.label(),
            minimum: image_domain::ParametricCurve::AMOUNT_MIN,
            maximum: image_domain::ParametricCurve::AMOUNT_MAX,
            default: 0.0,
            step: 5.0,
            precision: 0,
            unit: "",
            kind: ControlKind::Value,
            getter: |adjustments| adjustments.tone_curve.$field,
            setter: |adjustments, value| adjustments.tone_curve.$field = value,
        }
    };
}

/// A perspective or distortion slider (#121): `-100..=100` in whole steps,
/// neutral 0, stored in [`Adjustments::geometry`] and evaluated by
/// `image_domain::Geometry::warp` when the photo is framed.
macro_rules! warp_control {
    ($id:expr, $label:literal, $section:expr, $group:literal, $field:ident) => {
        ControlSpec {
            id: $id,
            label: $label,
            section: $section,
            group: $group,
            minimum: -image_domain::Geometry::MAX_WARP,
            maximum: image_domain::Geometry::MAX_WARP,
            default: 0.0,
            step: 1.0,
            precision: 0,
            unit: "",
            kind: ControlKind::Value,
            getter: |adjustments| adjustments.geometry.$field,
            setter: |adjustments, value| adjustments.geometry.$field = value,
        }
    };
}

/// A sharpening control (#127), stored in [`Adjustments::detail`] and
/// evaluated by the spatial stage as `image_domain::SharpeningControls`.
/// Its default is process 6's fixed sharpening.
macro_rules! sharpen_control {
    ($id:expr, $label:literal, $field:ident, $range:expr, $step:expr, $precision:expr, $unit:expr) => {
        ControlSpec {
            id: $id,
            label: $label,
            section: Section::Detail,
            group: "Sharpening",
            minimum: $range.0,
            maximum: $range.1,
            default: image_domain::SharpeningControls::DEFAULT.$field,
            step: $step,
            precision: $precision,
            unit: $unit,
            kind: ControlKind::Value,
            getter: |adjustments| adjustments.detail.sharpening().$field,
            setter: |adjustments, value| set_sharpening(adjustments, |c| c.$field = value),
        }
    };
}

/// A Presence control (#128), stored in [`Adjustments::detail`] and
/// evaluated by the spatial stage as `image_domain::PresenceControls`:
/// `-100..=100` in whole steps, off at 0.
macro_rules! presence_control {
    ($id:expr, $label:literal, $field:ident) => {
        ControlSpec {
            id: $id,
            label: $label,
            section: Section::Detail,
            group: "Presence",
            minimum: image_domain::PresenceControls::MIN,
            maximum: image_domain::PresenceControls::MAX,
            default: 0.0,
            step: 5.0,
            precision: 0,
            unit: "",
            kind: ControlKind::Value,
            getter: |adjustments| adjustments.detail.$field,
            setter: |adjustments, value| adjustments.detail.$field = value,
        }
    };
}

/// A Presence detail control (#172), Texture ▸ Threshold or Clarity ▸
/// Size: `0..=100` in whole steps, process 9's own look at 50. See
/// `image_domain::SpatialLook::with_presence_detail`.
macro_rules! presence_detail_control {
    ($id:expr, $label:literal, $field:ident) => {
        ControlSpec {
            id: $id,
            label: $label,
            section: Section::Detail,
            group: "Presence",
            minimum: image_domain::PresenceControls::DETAIL_MIN,
            maximum: image_domain::PresenceControls::DETAIL_MAX,
            default: image_domain::PresenceControls::DEFAULT.$field,
            step: 5.0,
            precision: 0,
            unit: "",
            kind: ControlKind::Value,
            getter: |adjustments| adjustments.detail.$field,
            setter: |adjustments, value| adjustments.detail.$field = value,
        }
    };
}

/// A Noise Reduction control (#321), stored in [`Adjustments::detail`] and
/// evaluated by the spatial stage of process 17 and later as
/// `image_domain::NoiseReductionControls`: `0..=100` in whole steps.
macro_rules! noise_control {
    ($id:expr, $label:literal, $field:ident, $setting:ident) => {
        ControlSpec {
            id: $id,
            label: $label,
            section: Section::Detail,
            group: "Noise Reduction",
            minimum: 0.0,
            maximum: image_domain::NoiseReductionControls::MAX,
            default: image_domain::NoiseReductionControls::DEFAULT.$field,
            step: 5.0,
            precision: 0,
            unit: "",
            kind: ControlKind::Value,
            getter: |adjustments| adjustments.detail.$setting,
            setter: |adjustments, value| adjustments.detail.$setting = value,
        }
    };
}

/// A Lens ▸ Vignetting Correction control (#189), stored in [`Adjustments::lens`] and
/// evaluated by process 10's final pass as `image_domain::LensVignetting`.
macro_rules! lens_vignetting_control {
    ($id:expr, $label:literal, $field:ident, $default:ident, $range:expr) => {
        ControlSpec {
            id: $id,
            label: $label,
            section: Section::Lens,
            group: "Lens",
            minimum: $range.0,
            maximum: $range.1,
            default: image_domain::LensVignetting::OFF.$default,
            step: 5.0,
            precision: 0,
            unit: "",
            kind: ControlKind::Value,
            getter: |adjustments| adjustments.lens.$field,
            setter: |adjustments, value| adjustments.lens.$field = value,
        }
    };
}

/// A Lens ▸ Defringe control (#173), stored in [`Adjustments::lens`] and
/// evaluated by the spatial stage's pre-pass as
/// `image_domain::DefringeControls`: an amount `0..=20` or a hue in
/// degrees.
macro_rules! defringe_control {
    ($id:expr, $label:literal, $field:ident, $default:ident, amount) => {
        ControlSpec {
            id: $id,
            label: $label,
            section: Section::Lens,
            group: "Lens",
            minimum: 0.0,
            maximum: image_domain::DefringeControls::AMOUNT_MAX,
            default: image_domain::DefringeControls::OFF.$default,
            step: 1.0,
            precision: 0,
            unit: "",
            kind: ControlKind::Value,
            getter: |adjustments| adjustments.lens.$field,
            setter: |adjustments, value| adjustments.lens.$field = value,
        }
    };
    ($id:expr, $label:literal, $field:ident, $default:ident, hue) => {
        ControlSpec {
            id: $id,
            label: $label,
            section: Section::Lens,
            group: "Lens",
            minimum: 0.0,
            maximum: image_domain::DefringeControls::HUE_MAX,
            default: image_domain::DefringeControls::OFF.$default,
            step: 5.0,
            precision: 0,
            unit: "°",
            kind: ControlKind::Value,
            getter: |adjustments| adjustments.lens.$field,
            setter: |adjustments, value| adjustments.lens.$field = value,
        }
    };
}

/// An Effects ▸ Post-Crop Vignette control (#189), stored in
/// [`Adjustments::effects`] and evaluated last in the final pass as
/// `image_domain::PostCropVignette`.
macro_rules! vignette_control {
    ($id:expr, $label:literal, $field:ident, $default:ident, $range:expr) => {
        ControlSpec {
            id: $id,
            label: $label,
            section: Section::Effects,
            group: "Effects",
            minimum: $range.0,
            maximum: $range.1,
            default: image_domain::PostCropVignette::OFF.$default,
            step: 5.0,
            precision: 0,
            unit: "",
            kind: ControlKind::Value,
            getter: |adjustments| adjustments.effects.$field,
            setter: |adjustments, value| adjustments.effects.$field = value,
        }
    };
}

/// Effects ▸ Grain's controls (#265).
macro_rules! grain_control {
    ($id:expr, $label:literal, $field:ident, $default:ident) => {
        ControlSpec {
            id: $id,
            label: $label,
            section: Section::Effects,
            group: "Effects",
            minimum: PERCENT.0,
            maximum: PERCENT.1,
            default: image_domain::Grain::OFF.$default,
            step: 5.0,
            precision: 0,
            unit: "",
            kind: ControlKind::Value,
            getter: |adjustments| adjustments.effects.$field,
            setter: |adjustments, value| adjustments.effects.$field = value,
        }
    };
}

const PERCENT: (f32, f32) = (0.0, 100.0);
const SIGNED: (f32, f32) = (-100.0, 100.0);
/// The vignettes' amounts reach ±200 (#204): ±4 EV, 2 EV per 100 as before;
/// the lens correction's reaches ±400 (#384), ±8 EV at the uncropped corners.
const LENS_VIGNETTING_AMOUNT: (f32, f32) = (
    image_domain::LensVignetting::AMOUNT_MIN,
    image_domain::LensVignetting::AMOUNT_MAX,
);
const VIGNETTE_AMOUNT: (f32, f32) = (
    image_domain::PostCropVignette::AMOUNT_MIN,
    image_domain::PostCropVignette::AMOUNT_MAX,
);

/// Every numeric develop control, in panel order.
pub static CONTROLS: &[ControlSpec] = &[
    ControlSpec {
        id: ControlId::TEMPERATURE,
        label: "Temp",
        section: Section::WhiteBalance,
        group: Section::WhiteBalance.label(),
        minimum: image_domain::TEMPERATURE_MIN_K,
        maximum: image_domain::TEMPERATURE_MAX_K,
        default: WhiteBalanceAdjustments::NEUTRAL_TEMPERATURE_K,
        step: 50.0,
        precision: 0,
        unit: " K",
        kind: ControlKind::WhiteBalance,
        getter: |adjustments| adjustments.white_balance.temperature_k,
        setter: |adjustments, value| adjustments.white_balance.temperature_k = value,
    },
    ControlSpec {
        id: ControlId::TINT,
        label: "Tint",
        section: Section::WhiteBalance,
        group: Section::WhiteBalance.label(),
        minimum: image_domain::TINT_MIN,
        maximum: image_domain::TINT_MAX,
        default: WhiteBalanceAdjustments::NEUTRAL_TINT,
        step: 1.0,
        precision: 0,
        unit: "",
        kind: ControlKind::WhiteBalance,
        getter: |adjustments| adjustments.white_balance.tint,
        setter: |adjustments, value| adjustments.white_balance.tint = value,
    },
    ControlSpec {
        id: ControlId::EXPOSURE,
        label: "Exposure",
        section: Section::Light,
        group: Section::Light.label(),
        minimum: -5.0,
        maximum: 5.0,
        default: 0.0,
        step: 0.1,
        precision: 2,
        unit: " EV",
        kind: ControlKind::Value,
        getter: |adjustments| adjustments.light.exposure_ev,
        setter: |adjustments, value| adjustments.light.exposure_ev = value,
    },
    tone_control!(
        ControlId::CONTRAST,
        "Contrast",
        Section::Light,
        light.contrast
    ),
    tone_control!(
        ControlId::HIGHLIGHTS,
        "Highlights",
        Section::Light,
        light.highlights
    ),
    tone_control!(ControlId::SHADOWS, "Shadows", Section::Light, light.shadows),
    tone_control!(ControlId::WHITES, "Whites", Section::Light, light.whites),
    tone_control!(ControlId::BLACKS, "Blacks", Section::Light, light.blacks),
    tone_control!(
        ControlId::VIBRANCE,
        "Vibrance",
        Section::Color,
        color.vibrance
    ),
    tone_control!(
        ControlId::SATURATION,
        "Saturation",
        Section::Color,
        color.saturation
    ),
    color_mixer_control!("Red Hue", red_hue),
    color_mixer_control!("Red Saturation", red_saturation),
    color_mixer_control!("Red Luminance", red_luminance),
    color_mixer_control!("Orange Hue", orange_hue),
    color_mixer_control!("Orange Saturation", orange_saturation),
    color_mixer_control!("Orange Luminance", orange_luminance),
    color_mixer_control!("Yellow Hue", yellow_hue),
    color_mixer_control!("Yellow Saturation", yellow_saturation),
    color_mixer_control!("Yellow Luminance", yellow_luminance),
    color_mixer_control!("Green Hue", green_hue),
    color_mixer_control!("Green Saturation", green_saturation),
    color_mixer_control!("Green Luminance", green_luminance),
    color_mixer_control!("Aqua Hue", aqua_hue),
    color_mixer_control!("Aqua Saturation", aqua_saturation),
    color_mixer_control!("Aqua Luminance", aqua_luminance),
    color_mixer_control!("Blue Hue", blue_hue),
    color_mixer_control!("Blue Saturation", blue_saturation),
    color_mixer_control!("Blue Luminance", blue_luminance),
    color_mixer_control!("Purple Hue", purple_hue),
    color_mixer_control!("Purple Saturation", purple_saturation),
    color_mixer_control!("Purple Luminance", purple_luminance),
    color_mixer_control!("Magenta Hue", magenta_hue),
    color_mixer_control!("Magenta Saturation", magenta_saturation),
    color_mixer_control!("Magenta Luminance", magenta_luminance),
    black_white_control!(ControlId::BW_RED, "Red", red),
    black_white_control!(ControlId::BW_ORANGE, "Orange", orange),
    black_white_control!(ControlId::BW_YELLOW, "Yellow", yellow),
    black_white_control!(ControlId::BW_GREEN, "Green", green),
    black_white_control!(ControlId::BW_AQUA, "Aqua", aqua),
    black_white_control!(ControlId::BW_BLUE, "Blue", blue),
    black_white_control!(ControlId::BW_PURPLE, "Purple", purple),
    black_white_control!(ControlId::BW_MAGENTA, "Magenta", magenta),
    // The LUT's strength (#81); it shows, and sets, only with a LUT.
    ControlSpec {
        id: ControlId::LUT_STRENGTH,
        label: "Strength",
        section: Section::Lut,
        group: Section::Lut.label(),
        minimum: 0.0,
        maximum: LutAdjustments::FULL_STRENGTH,
        default: LutAdjustments::FULL_STRENGTH,
        step: 5.0,
        precision: 0,
        unit: " %",
        kind: ControlKind::Value,
        getter: |adjustments| adjustments.lut.strength,
        // Without a LUT there is nothing to weaken.
        setter: |adjustments, value| {
            if adjustments.lut.id.is_some() {
                adjustments.lut.strength = value;
            }
        },
    },
    sharpen_control!(
        ControlId::SHARPEN_AMOUNT,
        "Amount",
        amount,
        (0.0, image_domain::SharpeningControls::AMOUNT_MAX),
        5.0,
        0,
        ""
    ),
    sharpen_control!(
        ControlId::SHARPEN_RADIUS,
        "Radius",
        radius,
        (
            image_domain::SharpeningControls::RADIUS_MIN,
            image_domain::SharpeningControls::RADIUS_MAX
        ),
        0.1,
        1,
        " px"
    ),
    sharpen_control!(
        ControlId::SHARPEN_DETAIL,
        "Detail",
        detail,
        (0.0, image_domain::SharpeningControls::DETAIL_MAX),
        5.0,
        0,
        ""
    ),
    sharpen_control!(
        ControlId::SHARPEN_MASKING,
        "Masking",
        masking,
        (0.0, image_domain::SharpeningControls::MASKING_MAX),
        5.0,
        0,
        ""
    ),
    presence_control!(ControlId::TEXTURE, "Texture", texture),
    presence_detail_control!(
        ControlId::TEXTURE_THRESHOLD,
        "Texture Threshold",
        texture_threshold
    ),
    presence_control!(ControlId::CLARITY, "Clarity", clarity),
    presence_detail_control!(ControlId::CLARITY_SIZE, "Clarity Size", clarity_size),
    noise_control!(
        ControlId::NOISE_LUMINANCE,
        "Luminance",
        luminance,
        noise_luminance
    ),
    noise_control!(
        ControlId::NOISE_LUMINANCE_DETAIL,
        "Luminance Detail",
        luminance_detail,
        noise_luminance_detail
    ),
    noise_control!(
        ControlId::NOISE_LUMINANCE_CONTRAST,
        "Luminance Contrast",
        luminance_contrast,
        noise_luminance_contrast
    ),
    noise_control!(ControlId::NOISE_COLOR, "Colour", colour, noise_color),
    noise_control!(
        ControlId::NOISE_COLOR_DETAIL,
        "Colour Detail",
        colour_detail,
        noise_color_detail
    ),
    noise_control!(
        ControlId::NOISE_COLOR_SMOOTHNESS,
        "Colour Smoothness",
        colour_smoothness,
        noise_color_smoothness
    ),
    warp_control!(
        ControlId::PERSPECTIVE_VERTICAL,
        "Vertical",
        Section::Geometry,
        "Transform",
        perspective_vertical
    ),
    warp_control!(
        ControlId::PERSPECTIVE_HORIZONTAL,
        "Horizontal",
        Section::Geometry,
        "Transform",
        perspective_horizontal
    ),
    warp_control!(
        ControlId::DISTORTION,
        "Distortion",
        Section::Lens,
        "Lens",
        distortion
    ),
    lens_vignetting_control!(
        ControlId::LENS_VIGNETTING,
        "Vignetting Correction",
        vignetting,
        amount,
        LENS_VIGNETTING_AMOUNT
    ),
    lens_vignetting_control!(
        ControlId::LENS_VIGNETTING_MIDPOINT,
        "Vignetting Correction Midpoint",
        vignetting_midpoint,
        midpoint,
        PERCENT
    ),
    lens_vignetting_control!(
        ControlId::LENS_VIGNETTING_HARDNESS,
        "Vignetting Correction Hardness",
        vignetting_hardness,
        hardness,
        PERCENT
    ),
    lens_vignetting_control!(
        ControlId::LENS_VIGNETTING_ROUNDNESS,
        "Vignetting Correction Roundness",
        vignetting_roundness,
        roundness,
        PERCENT
    ),
    lens_vignetting_control!(
        ControlId::LENS_VIGNETTING_X,
        "Vignetting Correction Centre X",
        vignetting_x,
        offset_x,
        SIGNED
    ),
    lens_vignetting_control!(
        ControlId::LENS_VIGNETTING_Y,
        "Vignetting Correction Centre Y",
        vignetting_y,
        offset_y,
        SIGNED
    ),
    defringe_control!(
        ControlId::DEFRINGE_PURPLE_AMOUNT,
        "Defringe Purple Amount",
        defringe_purple_amount,
        purple_amount,
        amount
    ),
    defringe_control!(
        ControlId::DEFRINGE_PURPLE_HUE_MIN,
        "Defringe Purple Hue Min",
        defringe_purple_hue_min,
        purple_hue_min,
        hue
    ),
    defringe_control!(
        ControlId::DEFRINGE_PURPLE_HUE_MAX,
        "Defringe Purple Hue Max",
        defringe_purple_hue_max,
        purple_hue_max,
        hue
    ),
    defringe_control!(
        ControlId::DEFRINGE_GREEN_AMOUNT,
        "Defringe Green Amount",
        defringe_green_amount,
        green_amount,
        amount
    ),
    defringe_control!(
        ControlId::DEFRINGE_GREEN_HUE_MIN,
        "Defringe Green Hue Min",
        defringe_green_hue_min,
        green_hue_min,
        hue
    ),
    defringe_control!(
        ControlId::DEFRINGE_GREEN_HUE_MAX,
        "Defringe Green Hue Max",
        defringe_green_hue_max,
        green_hue_max,
        hue
    ),
    vignette_control!(
        ControlId::VIGNETTE,
        "Post-Crop Vignette",
        vignette,
        amount,
        VIGNETTE_AMOUNT
    ),
    vignette_control!(
        ControlId::VIGNETTE_MIDPOINT,
        "Post-Crop Vignette Midpoint",
        vignette_midpoint,
        midpoint,
        PERCENT
    ),
    vignette_control!(
        ControlId::VIGNETTE_ROUNDNESS,
        "Post-Crop Vignette Roundness",
        vignette_roundness,
        roundness,
        SIGNED
    ),
    vignette_control!(
        ControlId::VIGNETTE_FEATHER,
        "Post-Crop Vignette Feather",
        vignette_feather,
        feather,
        PERCENT
    ),
    vignette_control!(
        ControlId::VIGNETTE_HIGHLIGHTS,
        "Post-Crop Vignette Highlights",
        vignette_highlights,
        highlights,
        PERCENT
    ),
    grain_control!(
        ControlId::GRAIN_AMOUNT,
        "Grain Amount",
        grain_amount,
        amount
    ),
    grain_control!(ControlId::GRAIN_SIZE, "Grain Size", grain_size, size),
    grain_control!(
        ControlId::GRAIN_ROUGHNESS,
        "Grain Roughness",
        grain_roughness,
        roughness
    ),
    // The Tone Curve (#248) below Effects (Calibration, #249, after it): its heading
    // would push Effects off a 13" screen with the histogram collapsed.
    // Lightroom's order within it: the regions from the top of the curve
    // down.
    curve_control!(ControlId::CURVE_HIGHLIGHTS, "Curve Highlights", highlights),
    curve_control!(ControlId::CURVE_LIGHTS, "Curve Lights", lights),
    curve_control!(ControlId::CURVE_DARKS, "Curve Darks", darks),
    curve_control!(ControlId::CURVE_SHADOWS, "Curve Shadows", shadows),
    // Colour Grading (#267) after the Tone Curve, as it renders and as in
    // Lightroom (not after Colour: its heading would push Effects off a
    // 13" screen, as the Tone Curve's would). One range shows at a time.
    grading_control!(hue "Shadows Hue", shadow_hue),
    grading_control!(saturation "Shadows Saturation", shadow_saturation),
    grading_control!(luminance "Shadows Luminance", shadow_luminance),
    grading_control!(hue "Midtones Hue", midtone_hue),
    grading_control!(saturation "Midtones Saturation", midtone_saturation),
    grading_control!(luminance "Midtones Luminance", midtone_luminance),
    grading_control!(hue "Highlights Hue", highlight_hue),
    grading_control!(saturation "Highlights Saturation", highlight_saturation),
    grading_control!(luminance "Highlights Luminance", highlight_luminance),
    grading_control!(hue "Global Hue", global_hue),
    grading_control!(saturation "Global Saturation", global_saturation),
    grading_control!(luminance "Global Luminance", global_luminance),
    grading_control!("Blending", blending, 0.0, 100.0, 50.0, ""),
    grading_control!("Balance", balance, -100.0, 100.0, 0.0, ""),
    calibration_control!("Shadows Tint", shadows_tint),
    calibration_control!("Red Primary Hue", red_hue),
    calibration_control!("Red Primary Saturation", red_saturation),
    calibration_control!("Green Primary Hue", green_hue),
    calibration_control!("Green Primary Saturation", green_saturation),
    calibration_control!("Blue Primary Hue", blue_hue),
    calibration_control!("Blue Primary Saturation", blue_saturation),
];

fn set_sharpening(
    adjustments: &mut Adjustments,
    change: impl FnOnce(&mut image_domain::SharpeningControls),
) {
    let mut controls = adjustments.detail.sharpening();
    change(&mut controls);
    adjustments.detail = DetailAdjustments {
        sharpen_amount: controls.amount,
        sharpen_radius: controls.radius,
        sharpen_detail: controls.detail,
        sharpen_masking: controls.masking,
        ..adjustments.detail
    };
}

/// Looks up a control by its stable id.
pub fn control(id: &str) -> Option<&'static ControlSpec> {
    CONTROLS.iter().find(|control| control.id.as_str() == id)
}

/// The controls of one section, in panel order.
pub fn controls_in(section: Section) -> impl Iterator<Item = &'static ControlSpec> {
    CONTROLS
        .iter()
        .filter(move |control| control.section == section)
}

impl ControlSpec {
    /// Whether the control does anything under `process`: sharpening,
    /// Texture and Clarity need a spatial stage (processes 6 and later),
    /// and so does Lens ▸ Defringe, its pre-pass (#173); Texture ▸
    /// Threshold and Clarity ▸ Size process 9's (#172), Lens ▸ Vignetting
    /// process 10's (#189), Noise Reduction process 17's (#321), every
    /// other control (the post-crop vignette too) applies to every process.
    pub fn applies_to(&self, process: image_domain::ProcessVersion) -> bool {
        if self.is_noise_reduction() {
            return process.has_noise_reduction_controls();
        }
        if self.id == ControlId::TEXTURE_THRESHOLD || self.id == ControlId::CLARITY_SIZE {
            return process.has_presence_controls();
        }
        if self.is_lens_vignetting() {
            return process.has_lens_vignetting();
        }
        if self.is_defringe() {
            return image_domain::SpatialLook::for_process(process).is_some();
        }
        self.section != Section::Detail || image_domain::SpatialLook::for_process(process).is_some()
    }

    /// The oldest process the control applies to (#140): what a photo on an
    /// older process must be updated to before the control does anything.
    pub fn minimum_process(&self) -> image_domain::ProcessVersion {
        image_domain::ProcessVersion::ALL
            .into_iter()
            .find(|process| self.applies_to(*process))
            .unwrap_or(image_domain::ProcessVersion::LATEST)
    }

    /// Whether this is one of Lens ▸ Vignetting Correction's controls (#189).
    pub fn is_lens_vignetting(&self) -> bool {
        self.id.as_str().starts_with("lens.vignetting")
    }

    /// Whether this is one of Effects ▸ Grain's controls (#265).
    pub fn is_grain(&self) -> bool {
        self.id.as_str().starts_with("effects.grain")
    }

    /// Whether this is one of Detail ▸ Noise Reduction's controls (#321).
    pub fn is_noise_reduction(&self) -> bool {
        self.id.as_str().starts_with("detail.noise_")
    }

    /// Whether this is one of Lens ▸ Defringe's controls (#173).
    pub fn is_defringe(&self) -> bool {
        self.id.as_str().starts_with("lens.defringe")
    }

    pub fn get(&self, adjustments: &Adjustments) -> f32 {
        (self.getter)(adjustments)
    }

    /// Clamps a finite value into range. Non-finite values have no valid
    /// interpretation and return `None`.
    pub fn clamp(&self, value: f32) -> Option<f32> {
        value
            .is_finite()
            .then(|| value.clamp(self.minimum, self.maximum) + 0.0)
    }

    /// Clamps and rounds an interactive value to [`Self::precision`].
    pub fn normalize(&self, value: f32) -> Option<f32> {
        let clamped = self.clamp(value)?;
        let scale = 10_f64.powi(i32::from(self.precision));
        let rounded = ((f64::from(clamped) * scale).round() / scale) as f32;
        self.clamp(rounded)
    }

    /// Stores a normalized value and returns what was stored.
    pub fn set(&self, adjustments: &mut Adjustments, value: f32) -> Result<f32, SettingsError> {
        let value = self.normalize(value).ok_or(SettingsError::NonFiniteValue {
            control: self.id.as_str(),
        })?;
        (self.setter)(adjustments, value);
        match self.kind {
            ControlKind::Value => {}
            ControlKind::WhiteBalance => {
                adjustments.white_balance.mode = WhiteBalanceMode::Custom;
            }
            ControlKind::BlackWhite => adjustments.black_white.enabled = true,
        }
        Ok(value)
    }

    pub fn reset(&self, adjustments: &mut Adjustments) {
        match self.kind {
            ControlKind::Value | ControlKind::BlackWhite => {
                (self.setter)(adjustments, self.default)
            }
            ControlKind::WhiteBalance => {
                adjustments.white_balance = WhiteBalanceAdjustments::default();
            }
        }
    }

    pub fn is_default(&self, adjustments: &Adjustments) -> bool {
        match self.kind {
            ControlKind::Value | ControlKind::BlackWhite => self.get(adjustments) == self.default,
            ControlKind::WhiteBalance => adjustments.white_balance.is_as_shot(),
        }
    }

    /// Formats a value for display, with an explicit sign for signed ranges.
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

    /// Clamps without rounding, for loading persisted values exactly.
    pub(crate) fn store_clamped(&self, adjustments: &mut Adjustments, value: f32) {
        if let Some(value) = self.clamp(value) {
            (self.setter)(adjustments, value);
        }
    }

    /// Stores a value exactly as given, unclamped: a preset's values
    /// (#188) on their way through the settings migrations, which clamp
    /// them to the range of the schema they were written in.
    pub(crate) fn store_raw(&self, adjustments: &mut Adjustments, value: f32) {
        (self.setter)(adjustments, value);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use image_domain::{LutInput, ProcessVersion};

    use super::*;
    use crate::DevelopSettings;

    #[test]
    fn ids_are_unique_stable_and_scoped_by_section() {
        let mut seen = HashSet::new();
        for control in CONTROLS {
            assert!(seen.insert(control.id), "duplicate id {:?}", control.id);
            let (section, name) = control
                .id
                .as_str()
                .split_once('.')
                .expect("ids are section.name");
            // Distortion moved to the Lens section (#92) but keeps its
            // #121 id: it is still stored in the geometry.
            let expected = match control.section {
                Section::Lens if control.id == ControlId::DISTORTION => "geometry",
                other => other.id(),
            };
            assert_eq!(section, expected);
            assert!(!name.is_empty());
            assert!(control.minimum < control.maximum);
            assert!((control.minimum..=control.maximum).contains(&control.default));
            assert!(control.step > 0.0);
        }
        assert_eq!(ControlId::EXPOSURE.as_str(), "light.exposure");
    }

    #[test]
    fn lut_strength_sets_only_with_a_lut() {
        let strength = super::control("lut.strength").expect("registered");
        let mut adjustments = Adjustments::default();
        strength.set(&mut adjustments, 30.0).expect("set");
        assert!(adjustments.lut.is_default());
        adjustments.lut = LutAdjustments::with_lut("a".repeat(64), "Look", LutInput::Display);
        assert_eq!(strength.set(&mut adjustments, 30.0).expect("set"), 30.0);
        assert_eq!(adjustments.lut.strength, 30.0);
    }

    #[test]
    fn every_registry_id_round_trips_and_clamps() {
        for control in CONTROLS {
            assert!(std::ptr::eq(
                control,
                super::control(control.id.as_str()).expect("lookup")
            ));
            let mut adjustments = Adjustments::default();
            if control.section == Section::Lut {
                // Its strength sets only with a LUT.
                adjustments.lut =
                    LutAdjustments::with_lut("a".repeat(64), "Look", LutInput::Display);
            }
            let span = control.maximum - control.minimum;
            for value in [
                control.minimum,
                control.maximum,
                control.default,
                control.minimum + span * 0.25,
                control.maximum - control.step,
            ] {
                let stored = control.set(&mut adjustments, value).expect("set");
                assert_eq!(control.get(&adjustments), stored);
                assert!((stored - value).abs() <= 0.5 * 10_f32.powi(-i32::from(control.precision)));
                let again = control.set(&mut adjustments, stored).expect("idempotent");
                assert_eq!(again, stored, "{} set/get is not idempotent", control.label);
            }
            assert_eq!(
                control
                    .set(&mut adjustments, control.maximum + span)
                    .expect("high"),
                control.maximum
            );
            assert_eq!(
                control
                    .set(&mut adjustments, control.minimum - span)
                    .expect("low"),
                control.minimum
            );
            assert!(control.set(&mut adjustments, f32::NAN).is_err());
            assert!(control.set(&mut adjustments, f32::INFINITY).is_err());
            assert_eq!(
                control.get(&adjustments),
                control.minimum,
                "failed set is a no-op"
            );
            control.reset(&mut adjustments);
            assert!(control.is_default(&adjustments));
        }
    }

    #[test]
    fn neutral_defaults_match_the_registry() {
        let neutral = Adjustments::default();
        for control in CONTROLS {
            assert_eq!(control.get(&neutral), control.default, "{}", control.label);
        }
    }

    #[test]
    fn registry_ranges_are_valid_render_parameters() {
        for control in CONTROLS {
            for value in [control.minimum, control.maximum, control.default] {
                let mut settings = DevelopSettings {
                    process_version: ProcessVersion::LATEST,
                    adjustments: Adjustments::default(),
                    ..DevelopSettings::default()
                };
                control.set(&mut settings.adjustments, value).expect("set");
                settings
                    .to_edit_parameters()
                    .unwrap_or_else(|error| panic!("{} {value}: {error}", control.label));
            }
        }
    }

    #[test]
    fn sections_list_every_control_once() {
        let total: usize = Section::ALL
            .iter()
            .map(|section| controls_in(*section).count())
            .sum();
        assert_eq!(total, CONTROLS.len());
    }

    #[test]
    fn exposure_formats_with_sign_precision_and_unit() {
        let exposure = control("light.exposure").expect("exposure");
        assert_eq!(exposure.format(1.25), "+1.25 EV");
        assert_eq!(exposure.format(-0.5), "-0.50 EV");
        assert_eq!(exposure.format(0.0), "0.00 EV");
        assert_eq!(exposure.format(-0.0001), "0.00 EV");
        assert_eq!(exposure.format(12.0), "+5.00 EV");
        assert_eq!(exposure.normalize(1.234_9), Some(1.23));
        assert!(control("light.unknown").is_none());
    }

    #[test]
    fn registry_ids_apply_edits_and_reject_non_finite_values() {
        let mut edits = Adjustments::default();
        for (id, value) in [
            ("light.exposure", -1.25),
            ("light.contrast", 25.0),
            ("color.vibrance", -40.0),
            ("lens.defringe_purple_amount", 8.0),
            ("lens.defringe_green_hue_max", 170.0),
        ] {
            let spec = control(id).unwrap();
            assert_eq!(spec.set(&mut edits, value).unwrap(), value);
            assert!(spec.set(&mut edits, f32::NAN).is_err());
        }
        assert_eq!(edits.light.exposure_ev, -1.25);
        assert_eq!(edits.light.contrast, 25.0);
        assert_eq!(edits.color.vibrance, -40.0);
        let defringe = edits.lens.defringe();
        assert_eq!(
            (defringe.purple_amount, defringe.green_hue_max),
            (8.0, 170.0)
        );
        assert!(control("detail.dehaze").is_none());
    }

    #[test]
    fn tone_controls_format_signed_whole_numbers_and_reach_the_render() {
        let ids = [
            "light.contrast",
            "light.highlights",
            "light.shadows",
            "light.whites",
            "light.blacks",
            "color.vibrance",
            "color.saturation",
        ];
        for id in ids {
            let spec = control(id).unwrap_or_else(|| panic!("{id}"));
            assert_eq!(spec.format(25.4), "+25");
            assert_eq!(spec.format(-100.0), "-100");
            assert_eq!(spec.format(0.0), "0");
            assert_eq!(spec.format(250.0), "+100");
            let mut settings = DevelopSettings::default();
            spec.set(&mut settings.adjustments, 30.0).expect("set");
            let tone = settings.to_edit_parameters().expect("edits").tone;
            assert!(!tone.is_identity(), "{id} reaches the render");
            spec.reset(&mut settings.adjustments);
            assert!(settings.adjustments.tone().is_identity());
        }
        assert_eq!(
            controls_in(Section::Light)
                .map(|spec| spec.label)
                .collect::<Vec<_>>(),
            [
                "Exposure",
                "Contrast",
                "Highlights",
                "Shadows",
                "Whites",
                "Blacks"
            ]
        );
        assert_eq!(
            controls_in(Section::Color)
                .map(|spec| spec.label)
                .collect::<Vec<_>>(),
            ["Vibrance", "Saturation"]
        );
    }

    #[test]
    fn black_white_controls_turn_the_conversion_on_and_reach_the_render() {
        let specs: Vec<_> = controls_in(Section::BlackWhite).collect();
        assert_eq!(
            specs
                .iter()
                .map(|spec| spec.id.as_str())
                .collect::<Vec<_>>(),
            image_domain::MIX_HUES.map(|hue| format!("black_white.{hue}"))
        );
        assert_eq!(specs[4].label, "Aqua");
        for (index, spec) in specs.iter().enumerate() {
            assert_eq!(spec.kind, ControlKind::BlackWhite);
            assert_eq!(spec.group, "Black & White");
            assert_eq!(spec.format(-40.0), "-40");
            assert!(spec.applies_to(ProcessVersion::V1), "every process");
            let mut settings = DevelopSettings::default();
            spec.set(&mut settings.adjustments, 40.0).expect("set");
            let edits = settings.to_edit_parameters().expect("edits");
            assert!(edits.tone.black_white.enabled, "setting turns it on");
            assert_eq!(edits.tone.black_white.mix[index], 40.0);
            assert!(!Section::BlackWhite.is_default(&settings.adjustments));
            // Resetting a slider keeps the photo black and white.
            spec.reset(&mut settings.adjustments);
            assert!(spec.is_default(&settings.adjustments));
            assert!(settings.adjustments.black_white.enabled);
            Section::BlackWhite.reset(&mut settings.adjustments);
            assert!(Section::BlackWhite.is_default(&settings.adjustments));
            assert!(settings.adjustments.tone().is_identity());
        }
        assert_eq!(
            Section::ALL.map(Section::id),
            [
                "white_balance",
                "light",
                "color",
                "color_mixer",
                "tone_curve",
                "color_grading",
                "black_white",
                "film",
                "lut",
                "detail",
                "geometry",
                "lens",
                "effects",
                "calibration",
                "profile",
                "spots",
                "masks"
            ]
        );
        assert_eq!(Section::BlackWhite.label(), "Black & White");
    }

    #[test]
    fn colour_mixer_and_calibration_controls_reach_the_render() {
        let mixer: Vec<_> = controls_in(Section::ColorMixer).collect();
        assert_eq!(mixer.len(), 24);
        for (index, hue) in image_domain::MIX_HUES.iter().enumerate() {
            for (offset, channel) in ["hue", "saturation", "luminance"].iter().enumerate() {
                let spec = mixer[index * 3 + offset];
                assert_eq!(spec.id.as_str(), format!("color_mixer.{hue}_{channel}"));
                assert_eq!(spec.group, "Colour", "under the Colour heading");
                assert_eq!(spec.kind, ControlKind::Value);
                assert!(spec.applies_to(ProcessVersion::V1), "every process");
                let mut settings = DevelopSettings::default();
                spec.set(&mut settings.adjustments, -30.0).expect("set");
                let tone = settings.to_edit_parameters().expect("edits").tone;
                let values = [
                    tone.colour_mixer.hue,
                    tone.colour_mixer.saturation,
                    tone.colour_mixer.luminance,
                ][offset];
                assert_eq!(values[index], -30.0, "{}", spec.id.as_str());
                assert!(!Section::ColorMixer.is_default(&settings.adjustments));
                Section::ColorMixer.reset(&mut settings.adjustments);
                assert!(settings.adjustments.tone().is_identity());
            }
        }
        assert_eq!(mixer[0].label, "Red Hue");
        let calibration: Vec<_> = controls_in(Section::Calibration).collect();
        assert_eq!(
            calibration
                .iter()
                .map(|spec| spec.label)
                .collect::<Vec<_>>(),
            [
                "Shadows Tint",
                "Red Primary Hue",
                "Red Primary Saturation",
                "Green Primary Hue",
                "Green Primary Saturation",
                "Blue Primary Hue",
                "Blue Primary Saturation"
            ]
        );
        for spec in calibration {
            let mut settings = DevelopSettings::default();
            spec.set(&mut settings.adjustments, 25.0).expect("set");
            let tone = settings.to_edit_parameters().expect("edits").tone;
            assert!(!tone.calibration.is_neutral(), "{}", spec.id.as_str());
            assert_eq!(spec.format(25.0), "+25");
        }
        assert!(Section::ColorMixer.copied_by_default());
        assert!(Section::Calibration.copied_by_default());
    }

    #[test]
    fn perspective_and_distortion_are_geometry_controls_that_reach_the_framing() {
        let ids = [
            ("geometry.perspective_vertical", "Vertical", "Transform"),
            ("geometry.perspective_horizontal", "Horizontal", "Transform"),
            ("geometry.distortion", "Distortion", "Lens"),
        ];
        assert_eq!(
            controls_in(Section::Geometry)
                .chain(
                    controls_in(Section::Lens)
                        .filter(|spec| !spec.is_lens_vignetting() && !spec.is_defringe()),
                )
                .map(|spec| (spec.id.as_str(), spec.label, spec.group))
                .collect::<Vec<_>>(),
            ids
        );
        for (id, _, group) in ids {
            let section = if group == "Lens" {
                Section::Lens
            } else {
                Section::Geometry
            };
            let spec = control(id).unwrap_or_else(|| panic!("{id}"));
            assert_eq!(
                (spec.minimum, spec.maximum),
                (
                    -image_domain::Geometry::MAX_WARP,
                    image_domain::Geometry::MAX_WARP
                )
            );
            assert_eq!(spec.format(-40.4), "-40");
            assert_eq!(spec.format(12.0), "+12");
            let mut settings = DevelopSettings::default();
            spec.set(&mut settings.adjustments, -40.0).expect("set");
            let geometry = settings.to_edit_parameters().expect("edits").geometry;
            assert!(geometry.is_warped(), "{id} reaches the framing");
            assert!(!section.is_default(&settings.adjustments));
            let mut copied = Adjustments::default();
            section.copy(&settings.adjustments, &mut copied);
            assert_eq!(spec.get(&copied), -40.0, "{id} travels with {section:?}");
            for other in Section::ALL.into_iter().filter(|&other| other != section) {
                assert!(other.is_default(&settings.adjustments), "{other:?}");
                let mut untouched = Adjustments::default();
                other.copy(&settings.adjustments, &mut untouched);
                assert_eq!(spec.get(&untouched), 0.0, "{id} stays out of {other:?}");
                other.reset(&mut settings.adjustments);
                assert_eq!(spec.get(&settings.adjustments), -40.0, "{other:?} reset");
            }
            section.reset(&mut settings.adjustments);
            assert!(section.is_default(&settings.adjustments));
        }
        // Other sections keep their label as their panel heading, apart
        // from Detail's Sharpening group and the Colour Mixer (a
        // disclosure under Colour); Lens is its own heading, under Crop &
        // Rotate's Transform.
        for spec in CONTROLS.iter().filter(|spec| {
            !matches!(
                spec.section,
                Section::Geometry | Section::Detail | Section::ColorMixer
            )
        }) {
            assert_eq!(spec.group, spec.section.label(), "{}", spec.label);
        }
    }

    /// Profile corrections (#92) travel with the Lens section, by default,
    /// and Crop & Rotate leaves them alone: copying a crop never turns the
    /// target's profile off, and resetting it never turns it back on.
    #[test]
    fn profile_corrections_belong_to_the_lens_section() {
        assert_eq!(Section::Lens.label(), "Lens");
        assert!(Section::Lens.copied_by_default());
        assert!(!Section::Geometry.copied_by_default());
        let mut off = Adjustments::default();
        assert!(off.geometry.profile_corrections, "on by default");
        assert!(Section::Lens.is_default(&off));
        off.geometry.profile_corrections = false;
        off.geometry.straighten_degrees = 3.0;
        assert!(!Section::Lens.is_default(&off));
        let mut crop_only = Adjustments::default();
        Section::Geometry.copy(&off, &mut crop_only);
        assert_eq!(crop_only.geometry.straighten_degrees, 3.0);
        assert!(crop_only.geometry.profile_corrections);
        let mut lens_only = Adjustments::default();
        Section::Lens.copy(&off, &mut lens_only);
        assert!(!lens_only.geometry.profile_corrections);
        assert_eq!(lens_only.geometry.straighten_degrees, 0.0);
        Section::Geometry.reset(&mut off);
        assert!(Section::Geometry.is_default(&off));
        assert!(!off.geometry.profile_corrections);
        Section::Lens.reset(&mut off);
        assert_eq!(off, Adjustments::default());
    }

    #[test]
    fn sharpening_controls_are_detail_controls_that_reach_the_render() {
        let ids = [
            ("detail.sharpen_amount", "Amount", 0.0, 150.0, 40.0, "40"),
            ("detail.sharpen_radius", "Radius", 0.5, 3.0, 1.0, "1.0 px"),
            ("detail.sharpen_detail", "Detail", 0.0, 100.0, 25.0, "25"),
            ("detail.sharpen_masking", "Masking", 0.0, 100.0, 0.0, "0"),
        ];
        assert_eq!(
            controls_in(Section::Detail)
                .filter(|spec| spec.group == "Sharpening")
                .map(|spec| (spec.id.as_str(), spec.label, spec.group))
                .collect::<Vec<_>>(),
            ids.map(|(id, label, ..)| (id, label, "Sharpening"))
        );
        assert_eq!(Section::Detail.label(), "Detail");
        assert!(Section::Detail.copied_by_default());
        let neutral = DevelopSettings::default();
        assert_eq!(
            neutral.to_edit_parameters().expect("edits").sharpening,
            image_domain::SharpeningControls::DEFAULT
        );
        for (id, _, minimum, maximum, default, formatted) in ids {
            let spec = control(id).unwrap_or_else(|| panic!("{id}"));
            assert_eq!(
                (spec.minimum, spec.maximum, spec.default),
                (minimum, maximum, default)
            );
            assert_eq!(spec.format(default), formatted);
            let mut settings = DevelopSettings::default();
            spec.set(&mut settings.adjustments, maximum).expect("set");
            let sharpening = settings.to_edit_parameters().expect("edits").sharpening;
            assert!(!sharpening.is_default(), "{id} reaches the render");
            assert!(!Section::Detail.is_default(&settings.adjustments));
            let mut copied = Adjustments::default();
            Section::Detail.copy(&settings.adjustments, &mut copied);
            assert_eq!(spec.get(&copied), maximum, "{id} travels with Detail");
            Section::Detail.reset(&mut settings.adjustments);
            assert!(settings.adjustments.detail.is_default());
        }
        let detail_controls = [ControlId::TEXTURE_THRESHOLD, ControlId::CLARITY_SIZE];
        for process in ProcessVersion::ALL {
            let sharpened = image_domain::SpatialLook::for_process(process).is_some();
            for spec in CONTROLS {
                let applies = if detail_controls.contains(&spec.id) {
                    process.has_presence_controls()
                } else if spec.is_lens_vignetting() {
                    process.has_lens_vignetting()
                } else if spec.is_defringe() {
                    sharpened
                } else if spec.is_noise_reduction() {
                    process.has_noise_reduction_controls()
                } else {
                    spec.section != Section::Detail || sharpened
                };
                assert_eq!(
                    spec.applies_to(process),
                    applies,
                    "{} {process:?}",
                    spec.label
                );
            }
        }
        assert!(
            !control("detail.sharpen_amount")
                .unwrap()
                .applies_to(ProcessVersion::V5)
        );
        assert!(
            control("detail.sharpen_amount")
                .unwrap()
                .applies_to(ProcessVersion::V6)
        );
        for spec in CONTROLS {
            let minimum = spec.minimum_process();
            assert!(spec.applies_to(minimum), "{}", spec.label);
            assert!(spec.applies_to(ProcessVersion::LATEST), "{}", spec.label);
            let expected = if detail_controls.contains(&spec.id) {
                ProcessVersion::V9
            } else if spec.is_lens_vignetting() {
                ProcessVersion::V10
            } else if spec.is_noise_reduction() {
                ProcessVersion::V17
            } else if spec.section == Section::Detail || spec.is_defringe() {
                ProcessVersion::V6
            } else {
                ProcessVersion::V1
            };
            assert_eq!(minimum, expected, "{}", spec.label);
        }
        let radius = control("detail.sharpen_radius").expect("radius");
        assert_eq!(radius.normalize(1.26), Some(1.3));
        assert_eq!(radius.format(0.0), "0.5 px");
    }

    /// Effects ▸ Grain (#265): three controls in their own group after the
    /// post-crop vignette, for every process, with Lightroom's ranges and
    /// defaults. Each reaches the render (Size and Roughness once there is
    /// an amount) and travels, resets and copies with Effects.
    #[test]
    fn grain_controls_reach_the_render_with_effects() {
        let grain = [
            ("effects.grain_amount", "Grain Amount", 0.0),
            ("effects.grain_size", "Grain Size", 25.0),
            ("effects.grain_roughness", "Grain Roughness", 50.0),
        ];
        assert_eq!(
            controls_in(Section::Effects)
                .filter(|spec| spec.is_grain())
                .map(|spec| {
                    assert_eq!((spec.minimum, spec.maximum), (0.0, 100.0));
                    assert_eq!(spec.format(25.4), "25");
                    (spec.id.as_str(), spec.label, spec.default)
                })
                .collect::<Vec<_>>(),
            grain
        );
        let last_vignette = CONTROLS
            .iter()
            .position(|spec| spec.id == ControlId::VIGNETTE_HIGHLIGHTS);
        let first_grain = CONTROLS
            .iter()
            .position(|spec| spec.id == ControlId::GRAIN_AMOUNT);
        assert_eq!(first_grain, last_vignette.map(|at| at + 1));
        assert_eq!(
            DevelopSettings::default()
                .to_edit_parameters()
                .expect("edits")
                .grain,
            image_domain::Grain::OFF
        );
        for (id, _, _) in grain {
            let spec = control(id).unwrap_or_else(|| panic!("{id}"));
            assert_eq!(spec.minimum_process(), ProcessVersion::V1, "{id}");
            let mut settings = DevelopSettings::default();
            settings.adjustments.effects.grain_amount = 10.0;
            let before = settings.to_edit_parameters().expect("edits").grain;
            spec.set(&mut settings.adjustments, 80.0).expect("set");
            let after = settings.to_edit_parameters().expect("edits").grain;
            assert!(
                after.is_active() && after != before,
                "{id} reaches the render"
            );
            assert!(!Section::Effects.is_default(&settings.adjustments));
            let mut copied = Adjustments::default();
            Section::Effects.copy(&settings.adjustments, &mut copied);
            assert_eq!(spec.get(&copied), 80.0, "{id} travels with Effects");
            Section::Effects.reset(&mut settings.adjustments);
            assert!(settings.adjustments.effects.is_default());
        }
    }

    /// Lens ▸ Vignetting (#189) is process 10's, in the Lens section; the
    /// post-crop vignette applies to every process, in Effects. Each control
    /// reaches the render and travels, resets and copies with its own
    /// section only.
    #[test]
    fn vignetting_controls_reach_the_render_with_their_sections() {
        let lens = [
            (
                "lens.vignetting",
                "Vignetting Correction",
                -400.0,
                400.0,
                0.0,
            ),
            (
                "lens.vignetting_midpoint",
                "Vignetting Correction Midpoint",
                0.0,
                100.0,
                50.0,
            ),
            (
                "lens.vignetting_hardness",
                "Vignetting Correction Hardness",
                0.0,
                100.0,
                0.0,
            ),
            (
                "lens.vignetting_roundness",
                "Vignetting Correction Roundness",
                0.0,
                100.0,
                100.0,
            ),
            (
                "lens.vignetting_x",
                "Vignetting Correction Centre X",
                -100.0,
                100.0,
                0.0,
            ),
            (
                "lens.vignetting_y",
                "Vignetting Correction Centre Y",
                -100.0,
                100.0,
                0.0,
            ),
        ];
        let effects = [
            ("effects.vignette", "Post-Crop Vignette", -200.0, 200.0, 0.0),
            (
                "effects.vignette_midpoint",
                "Post-Crop Vignette Midpoint",
                0.0,
                100.0,
                50.0,
            ),
            (
                "effects.vignette_roundness",
                "Post-Crop Vignette Roundness",
                -100.0,
                100.0,
                0.0,
            ),
            (
                "effects.vignette_feather",
                "Post-Crop Vignette Feather",
                0.0,
                100.0,
                50.0,
            ),
            (
                "effects.vignette_highlights",
                "Post-Crop Vignette Highlights",
                0.0,
                100.0,
                0.0,
            ),
        ];
        assert_eq!(
            controls_in(Section::Lens)
                .filter(|spec| spec.is_lens_vignetting())
                .map(|spec| (
                    spec.id.as_str(),
                    spec.label,
                    spec.minimum,
                    spec.maximum,
                    spec.default
                ))
                .collect::<Vec<_>>(),
            lens
        );
        assert_eq!(
            controls_in(Section::Effects)
                .filter(|spec| !spec.is_grain())
                .map(|spec| (
                    spec.id.as_str(),
                    spec.label,
                    spec.minimum,
                    spec.maximum,
                    spec.default
                ))
                .collect::<Vec<_>>(),
            effects
        );
        assert!(Section::Effects.copied_by_default());
        assert_eq!(Section::from_id("effects"), Some(Section::Effects));
        let neutral = DevelopSettings::default()
            .to_edit_parameters()
            .expect("edits");
        assert_eq!(neutral.lens_vignetting, image_domain::LensVignetting::OFF);
        assert_eq!(
            neutral.post_crop_vignette,
            image_domain::PostCropVignette::OFF
        );
        for (id, section) in lens
            .iter()
            .map(|entry| (entry.0, Section::Lens))
            .chain(effects.iter().map(|entry| (entry.0, Section::Effects)))
        {
            let spec = control(id).unwrap_or_else(|| panic!("{id}"));
            assert_eq!(spec.group, section.label());
            assert_eq!(
                spec.applies_to(ProcessVersion::V9),
                section == Section::Effects,
                "{id}"
            );
            let value = if spec.default == spec.maximum {
                20.0
            } else {
                spec.maximum
            };
            let mut settings = DevelopSettings::default();
            spec.set(&mut settings.adjustments, value).expect("set");
            let edits = settings.to_edit_parameters().expect("edits");
            assert!(
                edits.lens_vignetting != image_domain::LensVignetting::OFF
                    || edits.post_crop_vignette != image_domain::PostCropVignette::OFF,
                "{id} reaches the render"
            );
            assert!(!section.is_default(&settings.adjustments));
            for other in Section::ALL.into_iter().filter(|&other| other != section) {
                assert!(other.is_default(&settings.adjustments), "{other:?}");
                let mut untouched = Adjustments::default();
                other.copy(&settings.adjustments, &mut untouched);
                assert_eq!(
                    spec.get(&untouched),
                    spec.default,
                    "{id} stays out of {other:?}"
                );
            }
            let mut copied = Adjustments::default();
            section.copy(&settings.adjustments, &mut copied);
            assert_eq!(spec.get(&copied), value, "{id} travels with {section:?}");
            section.reset(&mut settings.adjustments);
            assert!(settings.adjustments.lens.is_default());
            assert!(settings.adjustments.effects.is_default());
        }
    }

    /// The post-crop vignette's style (#197) is Effects state: it makes the
    /// section edited, travels with it and resets with it.
    #[test]
    fn the_vignette_style_belongs_to_effects() {
        let mut painted = Adjustments::default();
        painted.effects.vignette_style = image_domain::VignetteStyle::Paint;
        assert!(!Section::Effects.is_default(&painted));
        for other in Section::ALL
            .into_iter()
            .filter(|&other| other != Section::Effects)
        {
            assert!(other.is_default(&painted), "{other:?}");
        }
        let mut copied = Adjustments::default();
        Section::Effects.copy(&painted, &mut copied);
        assert_eq!(copied.effects, painted.effects);
        Section::Effects.reset(&mut painted);
        assert!(painted.effects.is_default());
    }

    #[test]
    fn presence_controls_are_detail_controls_that_reach_the_render() {
        assert_eq!(
            controls_in(Section::Detail)
                .map(|spec| (spec.id.as_str(), spec.group))
                .collect::<Vec<_>>(),
            [
                ("detail.sharpen_amount", "Sharpening"),
                ("detail.sharpen_radius", "Sharpening"),
                ("detail.sharpen_detail", "Sharpening"),
                ("detail.sharpen_masking", "Sharpening"),
                ("detail.texture", "Presence"),
                ("detail.texture_threshold", "Presence"),
                ("detail.clarity", "Presence"),
                ("detail.clarity_size", "Presence"),
                ("detail.noise_luminance", "Noise Reduction"),
                ("detail.noise_luminance_detail", "Noise Reduction"),
                ("detail.noise_luminance_contrast", "Noise Reduction"),
                ("detail.noise_color", "Noise Reduction"),
                ("detail.noise_color_detail", "Noise Reduction"),
                ("detail.noise_color_smoothness", "Noise Reduction"),
            ]
        );
        for (id, label) in [("detail.texture", "Texture"), ("detail.clarity", "Clarity")] {
            let spec = control(id).unwrap_or_else(|| panic!("{id}"));
            assert_eq!(spec.label, label);
            assert_eq!(
                (spec.minimum, spec.maximum, spec.default, spec.step),
                (-100.0, 100.0, 0.0, 5.0)
            );
            assert_eq!(spec.format(0.0), "0");
            assert_eq!(spec.format(-35.0), "-35");
            assert_eq!(spec.format(35.0), "+35");
            assert!(!spec.applies_to(ProcessVersion::V5));
            assert!(spec.applies_to(ProcessVersion::V6));
            let mut settings = DevelopSettings::default();
            spec.set(&mut settings.adjustments, -60.0).expect("set");
            let edits = settings.to_edit_parameters().expect("edits");
            assert!(!edits.presence.is_default(), "{id} reaches the render");
            assert!(edits.sharpening.is_default(), "{id} is not sharpening");
            assert!(!Section::Detail.is_default(&settings.adjustments));
            // Sharpening changes keep it, and it travels with Detail.
            control("detail.sharpen_amount")
                .unwrap()
                .set(&mut settings.adjustments, 80.0)
                .expect("set");
            assert_eq!(spec.get(&settings.adjustments), -60.0);
            let mut copied = Adjustments::default();
            Section::Detail.copy(&settings.adjustments, &mut copied);
            assert_eq!(copied, settings.adjustments, "{id} travels with Detail");
            Section::Detail.reset(&mut settings.adjustments);
            assert!(settings.adjustments.detail.is_default());
        }
    }

    /// Texture ▸ Threshold and Clarity ▸ Size (#172): Presence controls
    /// that only process 9 and later render, so older processes grey them
    /// out with "Update to Current Process" (#140).
    #[test]
    fn presence_detail_controls_need_process_nine_and_travel_with_presence() {
        for (id, label) in [
            ("detail.texture_threshold", "Texture Threshold"),
            ("detail.clarity_size", "Clarity Size"),
        ] {
            let spec = control(id).unwrap_or_else(|| panic!("{id}"));
            assert_eq!((spec.label, spec.group), (label, "Presence"));
            assert_eq!(
                (spec.minimum, spec.maximum, spec.default, spec.step),
                (0.0, 100.0, 50.0, 5.0)
            );
            assert_eq!(spec.format(50.0), "50");
            assert_eq!(spec.minimum_process(), ProcessVersion::V9);
            for process in ProcessVersion::ALL {
                assert_eq!(spec.applies_to(process), process >= ProcessVersion::V9);
            }
            let mut settings = DevelopSettings {
                process_version: ProcessVersion::V9,
                ..DevelopSettings::default()
            };
            assert!(spec.is_default(&settings.adjustments));
            spec.set(&mut settings.adjustments, 20.0).expect("set");
            assert!(!Section::Detail.is_default(&settings.adjustments));
            let edits = settings.to_edit_parameters().expect("edits");
            assert!(!edits.presence.is_default(), "{id} reaches the render");
            let mut copied = Adjustments::default();
            Section::Detail.copy(&settings.adjustments, &mut copied);
            assert_eq!(spec.get(&copied), 20.0, "{id} travels with Detail");
            Section::Detail.reset(&mut settings.adjustments);
            assert!(settings.adjustments.detail.is_default());
        }
    }

    #[test]
    fn white_balance_controls_switch_to_custom_and_reset_to_as_shot() {
        let temperature = control("white_balance.temperature").expect("temperature");
        let tint = control("white_balance.tint").expect("tint");
        assert_eq!(temperature.format(5512.4), "5512 K");
        assert_eq!(tint.format(12.0), "+12");
        assert_eq!(tint.format(-7.6), "-8");
        let mut adjustments = Adjustments::default();
        assert!(temperature.is_default(&adjustments) && tint.is_default(&adjustments));
        tint.set(&mut adjustments, 10.0).expect("set");
        assert_eq!(adjustments.white_balance.mode, WhiteBalanceMode::Custom);
        assert!(!temperature.is_default(&adjustments));
        temperature.reset(&mut adjustments);
        assert_eq!(
            adjustments.white_balance,
            WhiteBalanceAdjustments::default()
        );
        assert!(tint.is_default(&adjustments));
    }
}
