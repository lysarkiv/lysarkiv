//! Develop presets (#188): named, partial sets of develop settings that are
//! applied in one step and then edited like any other settings.
//!
//! A [`Preset`] names its values in two ways:
//!
//! - **controls**, by registry id ([`crate::CONTROLS`]), so it is partial
//!   at the control level: it touches exactly the ids it lists;
//! - **parts**, by [`Section`]: the structured values a section owns
//!   besides its controls ([`Section::has_structured_values`]: the white
//!   balance mode, black & white's switch, the film look, the LUT, the
//!   vignette's style, the crop, the profile corrections switch, spots and
//!   masks), in the settings document's own shape.
//!
//! A preset's film look (#478) is kept by the hashes and names of the film
//! data it uses, like a LUT. Unlike a LUT it is applied even when that data
//! is not installed: the photo then shows without the film stage and says
//! what is missing, and gets the look once the data is installed.
//!
//! A preset holding the Tone Curve part may hold only some of its curves
//! ([`Preset::tone_curve_parts`]): a Lightroom preset that sets only the
//! RGB curve, say, leaves the photo's colour curves alone (#175).
//!
//! Both come from the registry and [`Section::copy`], never from a list of
//! fields here: a control added to [`crate::CONTROLS`] is saved and applied
//! by id with no change to this module, and a structured value added to a
//! section is carried once `Section::copy` copies it (which its exhaustive
//! match and the transfer tests already demand). The tests here capture a
//! preset of every section of the transfer tests' fully edited settings
//! and check that applying it reproduces them exactly.
//!
//! Presets live in a per-user folder ([`PresetStore`]), one JSON file per
//! preset in one level of group folders, so every catalog has them. A
//! preset's LUT is referred to by hash, and LUTs are app-wide too (the
//! [`crate::luts::LutStore`] beside the presets, #368), so a preset's LUT
//! works in every catalog ([`PresetStore::prepare_lut`]).
//!
//! A preset's values are stored at a settings schema and migrated forward
//! on load by the same migrations as a photo's ([`DevelopSettings::decode`]);
//! a preset from a newer build is refused, never rewritten. The process
//! version and guides are never part of a preset: the target keeps its own
//! ([`crate::EditDocument::apply_adjustments`]).

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use image_domain::{CurveChannel, MAX_CURVE_POINTS, TemperatureTint};
use serde::Serialize;
use serde::ser::SerializeMap;
use serde_json::Value;

use crate::document::EditDocument;
use crate::error::SettingsError;
use crate::history::Amended;
use crate::luts;
use crate::registry::{
    CONTROLS, ControlId, ControlKind, ControlSpec, Section, control, controls_in,
};
use crate::settings::{
    Adjustments, DevelopSettings, LutAdjustments, SETTINGS_SCHEMA_VERSION, WhiteBalanceAdjustments,
    WhiteBalanceMode,
};
use crate::tone_curve::{CurvePoints, ToneCurveAdjustments};

/// The `format` of a preset file.
pub const FORMAT: &str = "lysarkiv-preset";
const LEGACY_FORMAT: &str = "photo-workflow-lab-preset";

/// The preset file format version written by this build.
///
/// - 1: the first format (#188): `name`, `settings_schema`, `controls` (by
///   registry id), `parts` (section ids) with their values in `adjustments`
///   in the settings document's shape, and an optional `recipe`, kept as
///   written.
/// - 2: adds `tone_curve_parts` (curve channel ids; `parametric` is the
///   splits), the Tone Curve values a preset holding only some of them sets
///   (#175). Written only when present, so other presets stay at 1 and an
///   older build still reads them; an older build refuses a version 2
///   file rather than resetting the curves it does not hold.
///
/// Any version may hold `favourite: true` (#439): the preset is in the
/// Presets section's Favourites group. It is written only when set and an
/// older build ignores it, so it needs no new version.
pub const FORMAT_VERSION: u32 = 2;

/// The longest preset or group name kept.
pub const MAX_NAME_CHARS: usize = 128;

/// The presets folder in the per-user data folder.
pub const PRESETS_DIR: &str = "Presets";

/// Where presets kept copies of their LUTs before LUTs were app-wide
/// (#368); the app moves it into the LUT store once.
pub const LUT_SHELF_DIR: &str = "Preset LUTs";

/// The group a preset is saved in unless another is named.
pub const DEFAULT_GROUP: &str = "My Looks";

/// The Amount at which a preset applies exactly, in percent.
pub const FULL_AMOUNT: f32 = 100.0;

/// The per-user data folder for the desktop app. Prefer the
/// new location if it exists, but keep using older app data in place.
pub fn user_data_dir() -> Option<PathBuf> {
    if let Some(dir) = user_data_dir_override() {
        return Some(dir);
    }
    let (current, legacy) = user_data_dirs()?;
    let missing = |path: &Path| {
        std::fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    };
    Some(if missing(&current) && !missing(&legacy) {
        legacy
    } else {
        current
    })
}

pub fn user_data_dir_override() -> Option<PathBuf> {
    std::env::var_os("LYSARKIV_DATA_DIR")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

/// The current and pre-rename data locations, without creating either.
pub fn user_data_dirs() -> Option<(PathBuf, PathBuf)> {
    let env = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let parent = if cfg!(target_os = "macos") {
        PathBuf::from(env("HOME")?).join("Library/Application Support")
    } else if cfg!(windows) {
        PathBuf::from(env("APPDATA")?)
    } else {
        env("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| env("HOME").map(|home| PathBuf::from(home).join(".local/share")))?
    };
    let (current, legacy) = if cfg!(any(target_os = "macos", windows)) {
        ("Lysarkiv", "Photo Workflow Lab")
    } else {
        ("lysarkiv", "photo-workflow-lab")
    };
    Some((parent.join(current), parent.join(legacy)))
}

/// The longest file stem a preset or group name becomes.
const MAX_STEM_CHARS: usize = 100;

/// A group of the Save Preset checklist: a [`Section`], except that Light
/// is split into Exposure and Tone (a preset-only filter on control ids;
/// Copy Settings keeps Light whole).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PresetGroup {
    /// Light ▸ Exposure: `light.exposure`.
    Exposure,
    /// Light ▸ Tone: every other Light control.
    Tone,
    /// Any other section, whole.
    Section(Section),
}

impl PresetGroup {
    /// Every group, in panel order: the sections, Light as Exposure then
    /// Tone. A new section is a new group without any change here.
    pub fn all() -> Vec<Self> {
        Section::ALL
            .into_iter()
            .flat_map(|section| match section {
                Section::Light => vec![Self::Exposure, Self::Tone],
                section => vec![Self::Section(section)],
            })
            .collect()
    }

    pub const fn section(self) -> Section {
        match self {
            Self::Exposure | Self::Tone => Section::Light,
            Self::Section(section) => section,
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::Exposure => "exposure",
            Self::Tone => "tone",
            Self::Section(section) => section.id(),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Exposure => "Light ▸ Exposure",
            Self::Tone => "Light ▸ Tone",
            Self::Section(section) => section.label(),
        }
    }

    /// The group's short label in a Presets row's summary ("Tone,
    /// Colour +3"): a word, so a row shows what a preset touches.
    /// Exhaustive, so a new section needs one before the build passes.
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Exposure => "Exposure",
            Self::Tone => "Tone",
            Self::Section(section) => match section {
                Section::Profile => "Profile",
                Section::WhiteBalance => "WB",
                Section::Light => "Light",
                Section::Color => "Colour",
                Section::ColorMixer => "Mixer",
                Section::ToneCurve => "Curve",
                Section::ColorGrading => "Grading",
                Section::BlackWhite => "B&W",
                Section::Film => "Film",
                Section::Lut => "LUT",
                Section::Detail => "Detail",
                Section::Geometry => "Crop",
                Section::Lens => "Lens",
                Section::Effects => "Effects",
                Section::Calibration => "Calib",
                Section::Spots => "Spots",
                Section::Masks => "Masks",
            },
        }
    }

    /// The groups named by `id`: a group's own id, or `light` for both
    /// Exposure and Tone.
    pub fn from_id(id: &str) -> Option<Vec<Self>> {
        if id == Section::Light.id() {
            return Some(vec![Self::Exposure, Self::Tone]);
        }
        Self::all()
            .into_iter()
            .find(|group| group.id() == id)
            .map(|group| vec![group])
    }

    /// Whether the group holds `control`.
    pub fn includes(self, control: &ControlSpec) -> bool {
        match self {
            Self::Exposure => control.id == ControlId::EXPOSURE,
            Self::Tone => control.section == Section::Light && control.id != ControlId::EXPOSURE,
            Self::Section(section) => control.section == section,
        }
    }

    /// Whether Save Preset ticks the group until the user changes it: the
    /// look (Tone, Colour, Colour Mixer, Tone Curve, Black & White, Film,
    /// LUT, Detail, Effects, Calibration) but not what belongs to one photo, its
    /// light or its lens (White Balance, Exposure, Lens, Crop & Rotate, Spot
    /// Removal, Masks), nor the camera Profile (#254): a preset saved from a
    /// photo without one would otherwise take every photo's profile away
    /// (an imported Lightroom preset that names one still sets it). A new
    /// section follows [`Section::copied_by_default`].
    pub const fn saved_by_default(self) -> bool {
        match self {
            Self::Exposure => false,
            Self::Tone => true,
            Self::Section(Section::WhiteBalance | Section::Lens | Section::Profile) => false,
            Self::Section(section) => section.copied_by_default(),
        }
    }

    /// The groups Save Preset ticks by default.
    pub fn defaults() -> Vec<Self> {
        Self::all()
            .into_iter()
            .filter(|group| group.saved_by_default())
            .collect()
    }
}

/// Why a preset could not be read, written or found.
#[derive(Debug)]
pub enum PresetError {
    Io(io::Error),
    /// Not JSON, or not a preset's shape.
    Malformed(String),
    /// JSON of another kind (no or another `format`).
    NotAPreset,
    /// Written by a newer build in a newer file format.
    NewerFormat {
        found: u64,
        supported: u32,
    },
    /// The values could not be read (for example a newer settings schema).
    Settings(SettingsError),
    /// A preset with this name is already in the group.
    Exists {
        name: String,
        group: String,
    },
    /// No preset has this name.
    NotFound(String),
    /// Several groups have a preset with this name.
    Ambiguous(String),
    /// The preset's file cannot be read, so it is not rewritten.
    Unreadable(String),
    /// A name that is empty once trimmed.
    EmptyName,
}

impl fmt::Display for PresetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Malformed(reason) => write!(formatter, "not a valid preset: {reason}"),
            Self::NotAPreset => write!(formatter, "not a Lysarkiv preset"),
            Self::NewerFormat { found, supported } => write!(
                formatter,
                "preset format {found} is newer than this version reads ({supported})"
            ),
            Self::Settings(error) => write!(formatter, "{error}"),
            Self::Exists { name, group } => {
                write!(
                    formatter,
                    "a preset named “{name}” is already in {}",
                    group_label(group)
                )
            }
            Self::NotFound(name) => write!(formatter, "no preset named “{name}”"),
            Self::Ambiguous(name) => write!(
                formatter,
                "several groups have a preset named “{name}”: name the group"
            ),
            Self::Unreadable(reason) => {
                write!(
                    formatter,
                    "the preset cannot be read, so it is left as it is: {reason}"
                )
            }
            Self::EmptyName => write!(formatter, "a preset needs a name"),
        }
    }
}

impl std::error::Error for PresetError {}

impl From<io::Error> for PresetError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<SettingsError> for PresetError {
    fn from(error: SettingsError) -> Self {
        Self::Settings(error)
    }
}

fn group_label(group: &str) -> String {
    if group.is_empty() {
        "the presets folder".to_owned()
    } else {
        format!("“{group}”")
    }
}

/// A named, partial set of develop settings (#188).
#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    name: String,
    /// Registry controls and their values, in panel order.
    controls: Vec<(ControlId, f32)>,
    /// Sections whose structured values the preset holds, in panel order.
    parts: Vec<Section>,
    /// The structured values of `parts`; every other value is the default.
    values: Adjustments,
    /// The Tone Curve values the Tone Curve part sets, in channel order
    /// (`Parametric` is the splits; the region amounts are controls), or
    /// `None` for all of them.
    tone_curve_parts: Option<Vec<CurveChannel>>,
    /// The camera recipe a preset was made from, kept as written.
    recipe: Option<Value>,
    /// Shown in the Presets section's Favourites group (#439). Kept in the
    /// preset's own file, so it follows a rename or a move.
    favourite: bool,
}

impl Preset {
    /// A preset named `name` of `groups` of `source`: every control of a
    /// chosen group, including those at their default (so a preset can
    /// reset, say, Clarity to 0), and the structured values of their
    /// sections.
    pub fn capture(name: &str, source: &Adjustments, groups: &[PresetGroup]) -> Self {
        let controls = CONTROLS
            .iter()
            // The white balance's temperature and tint belong to its mode,
            // which its part carries.
            .filter(|spec| spec.kind != ControlKind::WhiteBalance)
            .filter(|spec| groups.iter().any(|group| group.includes(spec)))
            .map(|spec| (spec.id, spec.get(source)))
            .collect();
        let parts: Vec<Section> = Section::ALL
            .into_iter()
            .filter(|section| section.has_structured_values())
            .filter(|section| groups.iter().any(|group| group.section() == *section))
            .collect();
        Self {
            name: clean_name(name),
            controls,
            values: structure_of(&parts, source),
            parts,
            tone_curve_parts: None,
            recipe: None,
            favourite: false,
        }
    }

    /// A preset named `name` of exactly `controls` (registry ids; white
    /// balance temperature and tint included, which make the white balance
    /// Custom unless `parts` holds its mode) and the structured values of
    /// `parts` taken from `source`: what a converter builds (#175).
    /// Unknown ids are dropped and values clamped; later duplicates win.
    pub fn from_parts(
        name: &str,
        controls: &[(&str, f32)],
        parts: &[Section],
        source: &Adjustments,
    ) -> Self {
        let mut kept: Vec<(ControlId, f32)> = Vec::new();
        for (id, value) in controls {
            let Some(spec) = control(id) else {
                continue;
            };
            let Some(value) = spec.clamp(*value) else {
                continue;
            };
            kept.retain(|(known, _)| *known != spec.id);
            kept.push((spec.id, value));
        }
        kept.sort_by_key(|(id, _)| control_index(*id));
        let mut parts: Vec<Section> = parts
            .iter()
            .copied()
            .filter(|section| section.has_structured_values())
            .collect();
        parts.sort_by_key(|section| section_index(*section));
        parts.dedup();
        Self {
            name: clean_name(name),
            controls: kept,
            values: structure_of(&parts, source),
            parts,
            tone_curve_parts: None,
            recipe: None,
            favourite: false,
        }
    }

    /// The Tone Curve values its Tone Curve part sets (`Parametric` being
    /// the splits), or `None` for all of them.
    pub fn tone_curve_parts(&self) -> Option<&[CurveChannel]> {
        self.tone_curve_parts.as_deref()
    }

    /// Limits the Tone Curve part to `channels` (`None`: all of them).
    pub fn set_tone_curve_parts(&mut self, channels: Option<&[CurveChannel]>) {
        self.tone_curve_parts = channels.and_then(normalized_curve_parts);
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn set_name(&mut self, name: &str) {
        self.name = clean_name(name);
    }

    /// The registry controls and their values, in panel order.
    pub fn controls(&self) -> impl ExactSizeIterator<Item = (ControlId, f32)> + '_ {
        self.controls.iter().copied()
    }

    /// The sections whose structured values the preset holds.
    pub fn parts(&self) -> &[Section] {
        &self.parts
    }

    /// The groups the preset holds anything of, in panel order (the
    /// summary in a Presets row).
    pub fn groups(&self) -> Vec<PresetGroup> {
        PresetGroup::all()
            .into_iter()
            .filter(|group| {
                self.controls
                    .iter()
                    .any(|(id, _)| control(id.as_str()).is_some_and(|spec| group.includes(spec)))
                    || match group {
                        PresetGroup::Section(section) => self.parts.contains(section),
                        _ => false,
                    }
            })
            .collect()
    }

    /// The preset's LUT, if it sets one.
    pub fn lut(&self) -> Option<&LutAdjustments> {
        (self.parts.contains(&Section::Lut) && self.values.lut.id.is_some())
            .then_some(&self.values.lut)
    }

    /// The camera profile it chooses (#254), when it holds the Profile
    /// section with a named profile.
    pub fn profile(&self) -> Option<&crate::ProfileAdjustments> {
        (self.parts.contains(&Section::Profile) && !self.values.profile.name.is_empty())
            .then_some(&self.values.profile)
    }

    /// Renames a named profile without changing which file it pins.
    pub fn set_profile_name(&mut self, name: &str) {
        if let Some(profile) = self.profile().filter(|_| !name.trim().is_empty()) {
            self.values.profile = crate::ProfileAdjustments::from_file(name, &profile.hash);
        }
    }

    /// Sets the Profile part, or removes it so this preset leaves the photo's profile alone.
    pub fn set_profile(&mut self, profile: Option<crate::ProfileAdjustments>) {
        if profile.is_some() {
            if !self.parts.contains(&Section::Profile) {
                self.parts.push(Section::Profile);
                self.parts.sort_by_key(|section| section_index(*section));
            }
        } else {
            self.parts.retain(|section| *section != Section::Profile);
        }
        self.values.profile = profile.unwrap_or_default();
    }

    /// Gives its LUT the name `name` when its fingerprint is `id` (#368: the
    /// LUT was renamed in the store); whether it changed.
    pub fn rename_lut(&mut self, id: &str, name: &str) -> bool {
        let lut = &mut self.values.lut;
        if self.parts.contains(&Section::Lut) && lut.id.as_deref() == Some(id) && lut.name != name {
            lut.name = name.chars().take(LutAdjustments::MAX_NAME_CHARS).collect();
            true
        } else {
            false
        }
    }

    /// The preset without its LUT section: what is applied when the LUT
    /// store lacks its LUT, so the photo keeps its own.
    pub fn without_lut(&self) -> Self {
        let mut preset = self.clone();
        preset.parts.retain(|section| *section != Section::Lut);
        preset
            .controls
            .retain(|(id, _)| control(id.as_str()).is_none_or(|spec| spec.section != Section::Lut));
        preset.values.lut = LutAdjustments::default();
        preset
    }

    /// The camera recipe it was made from, as written.
    pub fn recipe(&self) -> Option<&Value> {
        self.recipe.as_ref()
    }

    pub fn set_recipe(&mut self, recipe: Option<Value>) {
        self.recipe = recipe;
    }

    /// In the Presets section's Favourites group (#439).
    pub fn is_favourite(&self) -> bool {
        self.favourite
    }

    pub fn set_favourite(&mut self, favourite: bool) {
        self.favourite = favourite;
    }

    /// `target` with the preset's parts and controls replaced and every
    /// other value kept.
    pub fn apply_to(&self, target: &Adjustments) -> Adjustments {
        let mut adjustments = target.clone();
        for section in &self.parts {
            match (section, &self.tone_curve_parts) {
                (Section::ToneCurve, Some(channels)) => {
                    copy_curve_parts(channels, &self.values, &mut adjustments);
                }
                _ => copy_structure(*section, &self.values, &mut adjustments),
            }
        }
        for (id, value) in &self.controls {
            let Some(spec) = control(id.as_str()) else {
                continue;
            };
            spec.store_clamped(&mut adjustments, *value);
            // Without its section's part, a value behaves as a slider
            // does: a temperature makes the white balance Custom, a mix
            // value turns black & white on.
            if !self.parts.contains(&spec.section) {
                match spec.kind {
                    ControlKind::Value => {}
                    ControlKind::WhiteBalance => {
                        adjustments.white_balance.mode = WhiteBalanceMode::Custom;
                    }
                    ControlKind::BlackWhite => adjustments.black_white.enabled = true,
                }
            }
        }
        adjustments
    }

    /// The preset file: pretty JSON at the current format and settings
    /// schema.
    pub fn encode(&self) -> String {
        let parts: Vec<&'static str> = self.parts.iter().map(|section| section.id()).collect();
        let adjustments = (!self.parts.is_empty()).then(|| sparse(&self.values));
        let tone_curve_parts: Option<Vec<&'static str>> = self
            .tone_curve_parts
            .as_ref()
            .filter(|_| self.parts.contains(&Section::ToneCurve))
            .map(|channels| channels.iter().map(|channel| channel.id()).collect());
        let mut text = serde_json::to_string_pretty(&PresetOut {
            format: FORMAT,
            // Version 1 unless it needs version 2's partial curve.
            version: if tone_curve_parts.is_some() {
                FORMAT_VERSION
            } else {
                1
            },
            name: &self.name,
            settings_schema: SETTINGS_SCHEMA_VERSION,
            controls: ControlsOut(&self.controls),
            parts,
            tone_curve_parts,
            adjustments,
            recipe: self.recipe.as_ref(),
            favourite: self.favourite,
        })
        .expect("presets contain only finite numbers and strings");
        text.push('\n');
        text
    }

    /// Reads a preset file, migrating its values to the current settings
    /// schema. Unknown control ids and sections are skipped and reported,
    /// values are clamped to their ranges, and a newer format or schema is
    /// refused. Returns the preset and what was skipped.
    pub fn decode(text: &str) -> Result<(Self, Vec<String>), PresetError> {
        let value: Value = serde_json::from_str(text)
            .map_err(|error| PresetError::Malformed(error.to_string()))?;
        let object = value
            .as_object()
            .ok_or_else(|| PresetError::Malformed("not a JSON object".to_owned()))?;
        if !matches!(
            object.get("format").and_then(Value::as_str),
            Some(FORMAT | LEGACY_FORMAT)
        ) {
            return Err(PresetError::NotAPreset);
        }
        let version = object
            .get("version")
            .and_then(Value::as_u64)
            .ok_or_else(|| PresetError::Malformed("missing version".to_owned()))?;
        if version > u64::from(FORMAT_VERSION) {
            return Err(PresetError::NewerFormat {
                found: version,
                supported: FORMAT_VERSION,
            });
        }
        if version == 0 {
            return Err(PresetError::Malformed("version 0".to_owned()));
        }
        let name = object
            .get("name")
            .and_then(Value::as_str)
            .map(clean_name)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| PresetError::Malformed("missing name".to_owned()))?;
        let schema = object
            .get("settings_schema")
            .and_then(Value::as_u64)
            .ok_or_else(|| PresetError::Malformed("missing settings_schema".to_owned()))?;
        let schema =
            u32::try_from(schema).map_err(|_| SettingsError::UnsupportedSchema(u32::MAX))?;
        if schema > SETTINGS_SCHEMA_VERSION {
            return Err(SettingsError::NewerSchema {
                found: schema,
                supported: SETTINGS_SCHEMA_VERSION,
            }
            .into());
        }
        let mut warnings = Vec::new();

        let mut parts = Vec::new();
        match object.get("parts") {
            None | Some(Value::Null) => {}
            Some(Value::Array(ids)) => {
                for id in ids {
                    match id.as_str().and_then(Section::from_id) {
                        Some(section) if !section.has_structured_values() => {}
                        Some(section) => {
                            if !parts.contains(&section) {
                                parts.push(section);
                            }
                        }
                        None => warnings.push(format!("unknown part {id} skipped")),
                    }
                }
            }
            Some(_) => return Err(PresetError::Malformed("parts must be a list".to_owned())),
        }
        parts.sort_by_key(|section| section_index(*section));

        let written: Adjustments = match object.get("adjustments") {
            None | Some(Value::Null) => Adjustments::default(),
            Some(adjustments) => serde_json::from_value(adjustments.clone())
                .map_err(|error| PresetError::Malformed(format!("adjustments: {error}")))?,
        };
        // Only the listed parts' values count; stray ones are ignored.
        let mut stored = structure_of(&parts, &written);

        let mut controls: Vec<(&'static ControlSpec, f32)> = Vec::new();
        match object.get("controls") {
            None | Some(Value::Null) => {}
            Some(Value::Object(map)) => {
                for (id, value) in map {
                    let Some(spec) = control(id) else {
                        warnings.push(format!("unknown control {id} skipped"));
                        continue;
                    };
                    let Some(number) = value.as_f64().map(|number| number as f32) else {
                        warnings.push(format!("{id}: {value} is not a number, skipped"));
                        continue;
                    };
                    if !number.is_finite() {
                        warnings.push(format!("{id}: {value} is out of range, skipped"));
                        continue;
                    }
                    if !controls.iter().any(|(known, _)| known.id == spec.id) {
                        controls.push((spec, number));
                    }
                }
            }
            Some(_) => {
                return Err(PresetError::Malformed(
                    "controls must be an object".to_owned(),
                ));
            }
        }
        controls.sort_by_key(|(spec, _)| control_index(spec.id));

        // The values go through the photo migrations as a document of
        // their schema, then are read back by id and section.
        // The white balance's temperature and tint mean something only
        // with its mode, so they stay out (as Shot, they would be reset).
        for (spec, value) in &controls {
            if spec.kind != ControlKind::WhiteBalance {
                spec.store_raw(&mut stored, *value);
            }
        }
        let migrated = DevelopSettings::decode(
            &serde_json::json!({
                "schema_version": schema,
                "process_version": crate::ProcessVersion::LATEST.number(),
                "adjustments": stored,
            })
            .to_string(),
        )?
        .adjustments;

        let controls = controls
            .into_iter()
            .filter_map(|(spec, value)| {
                // A value that needs its part to be stored (LUT strength
                // without a LUT) or that only means something with its
                // mode (the white balance) is clamped as written.
                if spec.kind == ControlKind::WhiteBalance || spec.get(&stored) != value {
                    return Some((spec.id, spec.clamp(value)?));
                }
                let migrated_value = spec.get(&migrated);
                if migrated_value == spec.default && value != spec.default {
                    warnings.push(format!(
                        "{} did not exist in settings schema {schema}, skipped",
                        spec.id.as_str()
                    ));
                    return None;
                }
                Some((spec.id, migrated_value))
            })
            .collect();

        let neutral = Adjustments::default();
        for section in Section::ALL
            .into_iter()
            .filter(|section| section.has_structured_values())
        {
            let before = structure_of(&[section], &stored);
            let after = structure_of(&[section], &migrated);
            if before == after {
                continue;
            }
            if parts.contains(&section) {
                if after == neutral {
                    warnings.push(format!(
                        "{} did not exist in settings schema {schema}, skipped",
                        section.label()
                    ));
                    parts.retain(|part| *part != section);
                }
            } else {
                // A migration that derives a structured value from a
                // control (schema 14's vignette amount → its style) adds it.
                parts.push(section);
            }
        }
        parts.sort_by_key(|section| section_index(*section));

        let tone_curve_parts = match object.get("tone_curve_parts") {
            None | Some(Value::Null) => None,
            Some(Value::Array(ids)) => {
                let mut channels = Vec::new();
                for id in ids {
                    match id.as_str().and_then(CurveChannel::from_id) {
                        Some(channel) => channels.push(channel),
                        None => warnings.push(format!("unknown tone curve part {id} skipped")),
                    }
                }
                // Nothing known left: the part holds nothing.
                if channels.is_empty() {
                    parts.retain(|part| *part != Section::ToneCurve);
                }
                normalized_curve_parts(&channels)
            }
            Some(_) => {
                return Err(PresetError::Malformed(
                    "tone_curve_parts must be a list".to_owned(),
                ));
            }
        }
        .filter(|_| parts.contains(&Section::ToneCurve));
        let recipe = object
            .get("recipe")
            .filter(|recipe| !recipe.is_null())
            .cloned();
        let favourite = object
            .get("favourite")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        Ok((
            Self {
                name,
                controls,
                values: structure_of(&parts, &migrated),
                parts,
                tone_curve_parts,
                recipe,
                favourite,
            },
            warnings,
        ))
    }
}

/// The Apply Preset step's history label: "Apply Preset ‘Name’", with the
/// Amount below 100 %.
pub fn apply_label(name: &str, amount: f32) -> String {
    let amount = clamp_amount(amount);
    if amount >= FULL_AMOUNT {
        format!("Apply Preset ‘{name}’")
    } else {
        format!("Apply Preset ‘{name}’ {amount:.0} %")
    }
}

fn clamp_amount(amount: f32) -> f32 {
    if amount.is_finite() {
        amount.clamp(0.0, FULL_AMOUNT)
    } else {
        FULL_AMOUNT
    }
}

/// The settings at Amount `amount` (percent) between `before`, the photo's
/// own, and `full`, the preset applied at 100 %:
///
/// - numeric controls interpolate (and round to their slider precision);
/// - the white balance interpolates in mireds and tint through `resolve`,
///   which gives a white balance's temperature and tint on this photo
///   (As Shot and Auto are per photo), to a Custom one; when an end cannot
///   be resolved, the preset's applies at any Amount above 0;
/// - a different LUT (or none before) applies at `amount` of its
///   strength; a preset without a LUT fades the photo's out;
/// - the Tone Curve's point curves and splits fade (#256,
///   [`blend_tone_curve`]);
/// - Colour Grading's hues (#267) turn along the shorter way round the
///   wheel while both ends tint that range, and otherwise are the hue of
///   the end that does ([`blend_grading_hues`]);
/// - the post-crop vignette's style is that of the end with the larger
///   share of the blended vignette;
/// - film grain (#265) fades by its Amount alone when one end has none:
///   the grain's Size and Roughness are those of the end with grain, so a
///   preset's grain fades in (or the photo's out) without changing
///   character;
/// - the other switches and choices (black & white, the film look (#478),
///   the camera profile (#254), the crop, the profile corrections, spots
///   and masks, a LUT
///   that replaces the photo's) are
///   the preset's at any Amount above 0: [`switched_parts`] names them for
///   the Amount control. Black & white's mix blends with the other
///   controls; the conversion itself switches, because the renderer's tone
///   controls and Colour Mixer act on the colour or the grey image, so no
///   blend of the settings fades it without a step.
///
/// 0 % is exactly `before` and 100 % exactly `full`.
pub fn blend(
    before: &Adjustments,
    full: &Adjustments,
    amount: f32,
    resolve: &dyn Fn(&WhiteBalanceAdjustments) -> Option<TemperatureTint>,
) -> Adjustments {
    let amount = clamp_amount(amount);
    if amount <= 0.0 {
        return before.clone();
    }
    if amount >= FULL_AMOUNT {
        return full.clone();
    }
    let a = amount / FULL_AMOUNT;
    let mut blended = full.clone();
    for spec in CONTROLS
        .iter()
        .filter(|spec| spec.kind != ControlKind::WhiteBalance)
    {
        let (from, to) = (spec.get(before), spec.get(full));
        if from != to
            && let Some(value) = spec.normalize(from + a * (to - from))
        {
            spec.store_clamped(&mut blended, value);
        }
    }
    blend_tone_curve(
        &before.tone_curve,
        &full.tone_curve,
        a,
        &mut blended.tone_curve,
    );
    blend_grading_hues(before, full, a, &mut blended);
    if before.effects.vignette_style != full.effects.vignette_style {
        let (from, to) = (before.effects.vignette.abs(), full.effects.vignette.abs());
        blended.effects.vignette_style = if a * to >= (1.0 - a) * from {
            full.effects.vignette_style
        } else {
            before.effects.vignette_style
        };
    }
    for (without, with) in [(before, full), (full, before)] {
        if without.effects.grain_amount == 0.0 && with.effects.grain_amount != 0.0 {
            blended.effects.grain_size = with.effects.grain_size;
            blended.effects.grain_roughness = with.effects.grain_roughness;
        }
    }
    if before.lut.id != full.lut.id {
        match full.lut.id {
            Some(_) => blended.lut.strength = (a * full.lut.strength).round(),
            None => {
                blended.lut = LutAdjustments {
                    strength: ((1.0 - a) * before.lut.strength).round(),
                    ..before.lut.clone()
                };
            }
        }
    }
    if before.white_balance != full.white_balance
        && let (Some(from), Some(to)) =
            (resolve(&before.white_balance), resolve(&full.white_balance))
    {
        let mired = |kelvin: f32| 1.0e6 / kelvin.max(1.0);
        let temperature = 1.0e6
            / (mired(from.temperature_k)
                + a * (mired(to.temperature_k) - mired(from.temperature_k)));
        let tint = from.tint + a * (to.tint - from.tint);
        blended.white_balance =
            WhiteBalanceAdjustments::custom(TemperatureTint::new(temperature, tint));
    }
    blended
}

/// Colour Grading's ranges (#267) as `(hue, saturation)` control pairs.
const GRADE_HUES: [(&str, &str); 4] = [
    (
        "color_grading.shadow_hue",
        "color_grading.shadow_saturation",
    ),
    (
        "color_grading.midtone_hue",
        "color_grading.midtone_saturation",
    ),
    (
        "color_grading.highlight_hue",
        "color_grading.highlight_saturation",
    ),
    (
        "color_grading.global_hue",
        "color_grading.global_saturation",
    ),
];

/// Colour Grading's hues (#267) at share `a` into `blended`, which holds
/// the linear blend of every control: a hue is an angle, so while both
/// ends give its range a saturation it turns the shorter way round the
/// wheel (from 350 to 10 through 0, not through 180); while only one end
/// does, the hue is that end's, since the other's tints nothing; with
/// neither, the preset's.
fn blend_grading_hues(before: &Adjustments, full: &Adjustments, a: f32, blended: &mut Adjustments) {
    for (hue, saturation) in GRADE_HUES {
        let (Some(hue), Some(saturation)) = (control(hue), control(saturation)) else {
            continue;
        };
        let (from, to) = (hue.get(before), hue.get(full));
        let value = match (saturation.get(before) > 0.0, saturation.get(full) > 0.0) {
            (true, true) => {
                let turn = (to - from + 180.0).rem_euclid(360.0) - 180.0;
                (from + a * turn).round().rem_euclid(360.0)
            }
            (true, false) => from,
            (false, _) => to,
        };
        hue.store_clamped(blended, value);
    }
}

/// The point curves [`blend_tone_curve`] fades.
const POINT_CHANNELS: [CurveChannel; 4] = [
    CurveChannel::Rgb,
    CurveChannel::Red,
    CurveChannel::Green,
    CurveChannel::Blue,
];

/// Fades the Tone Curve's structured values from `before`'s to `full`'s at
/// share `a` (#256) into `blended`, which holds `full`'s; the region
/// amounts are registry controls and blend with the others.
///
/// - The splits interpolate and round to whole percent; both ends are in
///   order and apart, so the blend is too.
/// - A point curve that differs takes points at the inputs of both ends'
///   points (16 evenly spaced inputs from 0 to 255 when they are more than
///   [`MAX_CURVE_POINTS`]), each output `before(x) + a·(full(x) −
///   before(x))` with both curves evaluated as the renderer does
///   ([`image_domain::PointCurve::evaluate`]), rounded to whole numbers as
///   stored. A straight line is either end's identity, and a blend that
///   lands on the diagonal is stored as the straight line.
fn blend_tone_curve(
    before: &ToneCurveAdjustments,
    full: &ToneCurveAdjustments,
    a: f32,
    blended: &mut ToneCurveAdjustments,
) {
    let (from, to) = (before.splits(), full.splits());
    if from != to {
        blended.set_splits(std::array::from_fn(|index| {
            from[index] + a * (to[index] - from[index])
        }));
    }
    let (from_curves, to_curves) = (before.curves(), full.curves());
    for channel in POINT_CHANNELS {
        if before.points(channel) == full.points(channel) {
            continue;
        }
        let (Some(from), Some(to)) = (
            from_curves.point_curve(channel),
            to_curves.point_curve(channel),
        ) else {
            continue;
        };
        let mut inputs: Vec<f32> = before
            .shown_points(channel)
            .into_iter()
            .chain(full.shown_points(channel))
            .map(|[x, _]| x)
            .collect();
        inputs.sort_by(f32::total_cmp);
        inputs.dedup();
        if inputs.len() > MAX_CURVE_POINTS {
            let last = (MAX_CURVE_POINTS - 1) as f32;
            inputs = (0..MAX_CURVE_POINTS)
                .map(|index| (255.0 * index as f32 / last).round())
                .collect();
        }
        let points: CurvePoints = inputs
            .into_iter()
            .map(|x| {
                let (from, to) = (from.evaluate(x / 255.0), to.evaluate(x / 255.0));
                [x, 255.0 * (from + a * (to - from))]
            })
            .collect();
        blended
            .set_points(channel, &points)
            .expect("finite and at most MAX_CURVE_POINTS points");
        if blended.is_channel_identity(channel) {
            blended.set_points(channel, &[]).expect("the straight line");
        }
    }
}

/// What applying a preset over `before` as `full` switches to the
/// preset's at any Amount above 0 rather than fading (#256): the labels of
/// the parts whose values differ, in panel order, for the note under the
/// Amount. Empty when everything fades.
pub fn switched_parts(before: &Adjustments, full: &Adjustments) -> Vec<&'static str> {
    Section::ALL
        .into_iter()
        .filter(|section| section.has_structured_values() && switches(*section, before, full))
        .filter(|section| structure_of(&[*section], before) != structure_of(&[*section], full))
        .map(|section| match section {
            Section::Lens => "Profile Corrections",
            section => section.label(),
        })
        .collect()
}

/// Whether [`blend`] switches `section`'s structured values rather than
/// fading them. Exhaustive on purpose: a new section must say.
fn switches(section: Section, before: &Adjustments, full: &Adjustments) -> bool {
    match section {
        Section::WhiteBalance
        | Section::Light
        | Section::Color
        | Section::ColorMixer
        | Section::ToneCurve
        | Section::ColorGrading
        | Section::Detail
        | Section::Effects
        | Section::Calibration => false,
        // A LUT fades in or out, but one replacing the photo's other LUT
        // (or its input) switches.
        Section::Lut => {
            before.lut.id.is_some()
                && full.lut.id.is_some()
                && (before.lut.id != full.lut.id || before.lut.input != full.lut.input)
        }
        // A film look switches whole: its stock, paper and table are
        // choices, and its settings mean nothing without them (#478).
        Section::BlackWhite
        | Section::Film
        | Section::Profile
        | Section::Geometry
        | Section::Lens
        | Section::Spots
        | Section::Masks => true,
    }
}

/// A white balance's temperature and tint on a photo whose As Shot and
/// Auto white balances are `as_shot` and `auto`: what [`blend`] resolves
/// with.
pub fn resolve_white_balance(
    white_balance: &WhiteBalanceAdjustments,
    as_shot: Option<TemperatureTint>,
    auto: Option<TemperatureTint>,
) -> Option<TemperatureTint> {
    match white_balance.mode {
        WhiteBalanceMode::AsShot => as_shot,
        WhiteBalanceMode::Auto => auto,
        _ => Some(TemperatureTint::new(
            white_balance.temperature_k,
            white_balance.tint,
        )),
    }
}

/// A preset applied to a photo, while its Amount can still change: the
/// photo's settings before it, the preset at 100 %, and the history step
/// it is (#188). The Amount rescales that step in place
/// ([`EditDocument::amend_latest`]) while it is the photo's latest step;
/// any other edit ends that.
#[derive(Clone, Debug, PartialEq)]
pub struct PresetApplication {
    name: String,
    before: Adjustments,
    full: Adjustments,
    amount: f32,
    /// The step, or `None` while the Amount is 0 and nothing is recorded.
    step: Option<u64>,
    /// The step before it, which is the latest while `step` is `None`.
    anchor: Option<u64>,
}

/// Why the Amount cannot change.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NotLatest;

impl fmt::Display for NotLatest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the Amount applies only while “Apply Preset” is the photo's latest step"
        )
    }
}

impl std::error::Error for NotLatest {}

impl PresetApplication {
    /// Applies `preset` to `document` at `amount` (percent) as one step,
    /// discarding any preview. `None` when the preset would not change the
    /// photo, which records nothing.
    pub fn apply(
        document: &mut EditDocument,
        preset: &Preset,
        amount: f32,
        resolve: &dyn Fn(&WhiteBalanceAdjustments) -> Option<TemperatureTint>,
    ) -> Option<Self> {
        document.cancel_preview();
        let before = document.committed().adjustments.clone();
        let full = preset.apply_to(&before);
        if full == before {
            return None;
        }
        let amount = clamp_amount(amount);
        let anchor = document.history().undo_seq();
        let blended = blend(&before, &full, amount, resolve);
        let committed = document.apply_adjustments(blended, apply_label(preset.name(), amount));
        Some(Self {
            name: preset.name().to_owned(),
            before,
            full,
            amount,
            step: committed.then(|| document.history().undo_seq()).flatten(),
            anchor,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The Amount, in percent.
    pub const fn amount(&self) -> f32 {
        self.amount
    }

    /// What it switches at any Amount above 0 rather than fading
    /// ([`switched_parts`]).
    pub fn switched_parts(&self) -> Vec<&'static str> {
        switched_parts(&self.before, &self.full)
    }

    /// The history step it is, `None` at Amount 0.
    pub const fn step(&self) -> Option<u64> {
        self.step
    }

    /// Whether the application is still `document`'s latest step, so its
    /// Amount can change.
    pub fn is_latest(&self, document: &EditDocument) -> bool {
        let history = document.history();
        !history.can_redo()
            && match self.step {
                Some(seq) => history.undo_seq() == Some(seq),
                None => {
                    history.undo_seq() == self.anchor
                        && document.committed().adjustments == self.before
                }
            }
    }

    /// Shows the application at `amount` percent as `document`'s live
    /// preview (an Amount drag), recording nothing; [`Self::set_amount`]
    /// commits it. `false` (and nothing changes) when it is no longer the
    /// latest step.
    pub fn preview_amount(
        &self,
        document: &mut EditDocument,
        amount: f32,
        resolve: &dyn Fn(&WhiteBalanceAdjustments) -> Option<TemperatureTint>,
    ) -> bool {
        if !self.is_latest(document) {
            return false;
        }
        document.preview_adjustments(blend(&self.before, &self.full, amount, resolve));
        true
    }

    /// Sets the Amount (percent) by amending the step, which stays one
    /// undo step labelled with the Amount; 0 % removes it. Returns whether
    /// the settings changed.
    pub fn set_amount(
        &mut self,
        document: &mut EditDocument,
        amount: f32,
        resolve: &dyn Fn(&WhiteBalanceAdjustments) -> Option<TemperatureTint>,
    ) -> Result<bool, NotLatest> {
        if !self.is_latest(document) {
            return Err(NotLatest);
        }
        let amount = clamp_amount(amount);
        document.cancel_preview();
        if amount == self.amount {
            return Ok(false);
        }
        let blended = blend(&self.before, &self.full, amount, resolve);
        let label = apply_label(&self.name, amount);
        let changed = match self.step {
            Some(seq) => {
                let previous = document.committed().clone();
                match document.amend_latest(seq, blended, label) {
                    Some(Amended::Replaced(new)) => self.step = Some(new),
                    Some(Amended::Removed) => self.step = None,
                    None => return Err(NotLatest),
                }
                *document.committed() != previous
            }
            None => {
                let committed = document.apply_adjustments(blended, label);
                if committed {
                    self.step = document.history().undo_seq();
                }
                committed
            }
        };
        self.amount = amount;
        Ok(changed)
    }
}

/// A preset file in the presets folder.
#[derive(Clone, Debug)]
pub struct PresetEntry {
    /// Its group folder's name; empty for a file directly in the presets
    /// folder.
    pub group: String,
    pub path: PathBuf,
    /// The preset's name, or its file's stem when it cannot be read.
    pub name: String,
    /// The preset, or why it cannot be read (it is then listed, greyed,
    /// and never rewritten).
    pub preset: Result<Preset, String>,
    /// What loading skipped.
    pub warnings: Vec<String>,
}

/// A group folder and its presets, sorted by name.
#[derive(Clone, Debug)]
pub struct PresetFolder {
    pub group: String,
    pub presets: Vec<PresetEntry>,
}

/// What [`PresetStore::prepare_lut`] found for a preset's LUT.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LutOutcome {
    /// The preset has no LUT.
    None,
    /// The LUT store has it.
    Present,
    /// The LUT store lacks it: apply [`Preset::without_lut`].
    Missing { name: String },
}

/// The per-user presets folder (#188) and the app's LUT store beside it
/// (#368).
///
/// The app passes its own folder; tests and scripts pass a temporary one,
/// so nothing but the app ever writes to the user's.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PresetStore {
    presets: PathBuf,
    luts: luts::LutStore,
}

impl PresetStore {
    /// The presets folder and LUT store in the per-user data folder
    /// `root`: `root/Presets` and `root/LUTs`.
    pub fn in_dir(root: &Path) -> Self {
        Self::new(root.join(PRESETS_DIR), luts::LutStore::in_dir(root))
    }

    pub fn new(presets: PathBuf, luts: luts::LutStore) -> Self {
        Self { presets, luts }
    }

    pub fn presets_dir(&self) -> &Path {
        &self.presets
    }

    pub fn lut_store(&self) -> &luts::LutStore {
        &self.luts
    }

    /// Every preset, read again: the presets folder's own files (group
    /// "") then each group folder, groups and presets sorted by name. A
    /// missing folder has none.
    pub fn list(&self) -> Vec<PresetFolder> {
        let mut folders = Vec::new();
        let mut root = PresetFolder {
            group: String::new(),
            presets: Vec::new(),
        };
        let mut groups = Vec::new();
        for item in fs::read_dir(&self.presets).into_iter().flatten().flatten() {
            let path = item.path();
            let Some(name) = item.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            if path.is_dir() {
                groups.push(PresetFolder {
                    presets: read_group(&path, &name),
                    group: name,
                });
            } else if is_preset_file(&path) {
                root.presets.push(read_entry(&path, ""));
            }
        }
        if !root.presets.is_empty() {
            sort_entries(&mut root.presets);
            folders.push(root);
        }
        groups.sort_by_key(|folder| folder.group.to_lowercase());
        folders.extend(groups);
        folders
    }

    /// The preset named `name` (in `group`, when given; else in whichever
    /// group has the only one).
    pub fn find(&self, name: &str, group: Option<&str>) -> Result<PresetEntry, PresetError> {
        let matches: Vec<PresetEntry> = self
            .list()
            .into_iter()
            .filter(|folder| group.is_none_or(|group| same_name(&folder.group, group)))
            .flat_map(|folder| folder.presets)
            .filter(|entry| entry.name == name)
            .collect();
        match matches.len() {
            0 => Err(PresetError::NotFound(name.to_owned())),
            1 => Ok(matches.into_iter().next().expect("one")),
            _ => Err(PresetError::Ambiguous(name.to_owned())),
        }
    }

    /// Saves `preset` in `group` (created if needed; "" for the presets
    /// folder itself), atomically. A preset of the same name in the group
    /// is replaced only with `replace`, and stays a favourite if it was
    /// one. Returns its file.
    pub fn save(
        &self,
        group: &str,
        preset: &Preset,
        replace: bool,
    ) -> Result<PathBuf, PresetError> {
        if preset.name().is_empty() {
            return Err(PresetError::EmptyName);
        }
        let dir = self.group_dir(group);
        let existing = read_group(&dir, group)
            .into_iter()
            .find(|entry| same_name(&entry.name, preset.name()));
        let path = match existing {
            Some(_) if !replace => {
                return Err(PresetError::Exists {
                    name: preset.name().to_owned(),
                    group: group_name(group),
                });
            }
            Some(entry) => {
                if entry.preset.as_ref().is_ok_and(Preset::is_favourite) {
                    let mut kept = preset.clone();
                    kept.set_favourite(true);
                    write_atomically(&entry.path, kept.encode().as_bytes())?;
                    return Ok(entry.path);
                }
                entry.path
            }
            None => unique_path(&dir, &file_stem_for(preset.name()), None),
        };
        write_atomically(&path, preset.encode().as_bytes())?;
        Ok(path)
    }

    /// Adds `entry` to the Favourites (#439) or removes it, rewriting its
    /// file in place. An unreadable preset is never rewritten.
    pub fn set_favourite(&self, entry: &PresetEntry, favourite: bool) -> Result<(), PresetError> {
        let mut preset = entry.preset.clone().map_err(PresetError::Unreadable)?;
        if preset.is_favourite() == favourite {
            return Ok(());
        }
        preset.set_favourite(favourite);
        write_atomically(&entry.path, preset.encode().as_bytes())?;
        Ok(())
    }

    /// A writer for many new presets in a row (an import): it reads each
    /// group's folder once, where [`Self::save`] reads it for every preset.
    pub fn batch(&self) -> PresetBatch<'_> {
        PresetBatch {
            store: self,
            groups: HashMap::new(),
        }
    }

    /// Renames `entry` to `name` and moves it to `group` (when given) as
    /// one atomic write; the old file goes once the new one is written.
    pub fn rename(
        &self,
        entry: &PresetEntry,
        name: &str,
        group: Option<&str>,
    ) -> Result<PathBuf, PresetError> {
        let mut preset = entry.preset.clone().map_err(PresetError::Unreadable)?;
        preset.set_name(name);
        if preset.name().is_empty() {
            return Err(PresetError::EmptyName);
        }
        let group = group.unwrap_or(&entry.group);
        let dir = self.group_dir(group);
        if read_group(&dir, group).iter().any(|other| {
            !same_file(&other.path, &entry.path) && same_name(&other.name, preset.name())
        }) {
            return Err(PresetError::Exists {
                name: preset.name().to_owned(),
                group: group_name(group),
            });
        }
        let stem = file_stem_for(preset.name());
        let path = unique_path(&dir, &stem, Some(&entry.path));
        move_rewritten(&entry.path, &path, preset.encode().as_bytes())?;
        Ok(path)
    }

    /// Deletes `entry`'s file (readable or not).
    pub fn delete(&self, entry: &PresetEntry) -> Result<(), PresetError> {
        fs::remove_file(&entry.path)?;
        Ok(())
    }

    /// Imports the preset file at `source` into `group`, under a name not
    /// yet in the group ("Name 2" if "Name" is). The file is read like any
    /// preset (a newer one is refused) and written at the current format.
    /// Returns the preset as saved and its file.
    pub fn import(&self, source: &Path, group: &str) -> Result<(Preset, PathBuf), PresetError> {
        let text = fs::read_to_string(source)?;
        let (mut preset, _) = Preset::decode(&text)?;
        preset.set_name(&self.unique_name(group, preset.name()));
        preset.set_favourite(false);
        let path = self.save(group, &preset, false)?;
        Ok((preset, path))
    }

    /// Saves a copy of `entry` in its group under a name not yet in it
    /// ("Name 2" if "Name" is). Returns the copy and its file.
    pub fn duplicate(&self, entry: &PresetEntry) -> Result<(Preset, PathBuf), PresetError> {
        let mut preset = entry.preset.clone().map_err(PresetError::Unreadable)?;
        preset.set_name(&self.unique_name(&entry.group, preset.name()));
        preset.set_favourite(false);
        let path = self.save(&entry.group, &preset, false)?;
        Ok((preset, path))
    }

    /// `name`, or "`name` N" for the first N from 2 not yet in `group`.
    pub fn unique_name(&self, group: &str, name: &str) -> String {
        let taken: Vec<String> = read_group(&self.group_dir(group), group)
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        let mut candidate = name.to_owned();
        let mut count = 1;
        while taken.iter().any(|taken| same_name(taken, &candidate)) {
            count += 1;
            candidate = format!("{name} {count}");
        }
        candidate
    }

    /// Whether `preset` applies whole: it has no LUT, or the LUT store
    /// has it.
    pub fn lut_available(&self, preset: &Preset) -> bool {
        preset
            .lut()
            .is_none_or(|lut| luts::resolve(lut.id.as_deref().unwrap_or_default()).is_some())
    }

    /// Writes `entry` to `destination` (a file, or a folder to write
    /// `<name>.json` into), atomically. Only the JSON is written: a LUT is
    /// named by its hash and name, never copied. Returns the file written.
    pub fn export(&self, entry: &PresetEntry, destination: &Path) -> Result<PathBuf, PresetError> {
        let mut preset = entry.preset.clone().map_err(PresetError::Unreadable)?;
        // Favourites are this app's own choice, not part of a shared look.
        preset.set_favourite(false);
        let path = if destination.is_dir() {
            destination.join(format!("{}.json", file_stem_for(preset.name())))
        } else {
            destination.to_path_buf()
        };
        write_atomically(&path, preset.encode().as_bytes())?;
        Ok(path)
    }

    /// Whether `preset`'s LUT is in the store, so it applies whole.
    pub fn prepare_lut(&self, preset: &Preset) -> LutOutcome {
        match preset.lut() {
            None => LutOutcome::None,
            Some(_) if self.lut_available(preset) => LutOutcome::Present,
            Some(lut) => LutOutcome::Missing {
                name: lut.name.clone(),
            },
        }
    }

    /// The presets whose LUT has fingerprint `id`, as (group, name).
    pub fn using_lut(&self, id: &str) -> Vec<(String, String)> {
        self.list()
            .into_iter()
            .flat_map(|folder| folder.presets)
            .filter(|entry| {
                entry.preset.as_ref().is_ok_and(|preset| {
                    preset
                        .lut()
                        .is_some_and(|lut| lut.id.as_deref() == Some(id))
                })
            })
            .map(|entry| (entry.group, entry.name))
            .collect()
    }

    /// The presets that choose the camera profile `name`, as (group, name).
    pub fn using_profile(&self, name: &str) -> Vec<(String, String)> {
        self.list()
            .into_iter()
            .flat_map(|folder| folder.presets)
            .filter(|entry| {
                entry.preset.as_ref().is_ok_and(|preset| {
                    preset.profile().is_some_and(|profile| profile.name == name)
                })
            })
            .map(|entry| (entry.group, entry.name))
            .collect()
    }

    /// Gives each preset's LUT the name `names` picks for it (its
    /// fingerprint and stored name in, the new name out, or `None` to keep
    /// it), after LUTs were renamed or moved in the store (#368). Rewrites
    /// only presets whose name changes; returns how many.
    pub fn rename_luts(
        &self,
        names: impl Fn(&str, &str) -> Option<String>,
    ) -> Result<usize, PresetError> {
        let mut count = 0;
        for entry in self.list().into_iter().flat_map(|folder| folder.presets) {
            let Ok(mut preset) = entry.preset else {
                continue;
            };
            let Some((id, current)) = preset
                .lut()
                .and_then(|lut| Some((lut.id.clone()?, lut.name.clone())))
            else {
                continue;
            };
            if let Some(name) = names(&id, &current)
                && preset.rename_lut(&id, &name)
            {
                write_atomically(&entry.path, preset.encode().as_bytes())?;
                count += 1;
            }
        }
        Ok(count)
    }

    fn group_dir(&self, group: &str) -> PathBuf {
        let group = group.trim();
        if group.is_empty() {
            self.presets.clone()
        } else {
            self.presets.join(file_stem_for(group))
        }
    }
}

/// Saves many new presets, reading each group's folder once ([`PresetStore::batch`]).
/// It knows the names and files it wrote itself; one saved into a group
/// by something else meanwhile is still never written over (the disk has
/// the last word on file names), but its name may then be in the group
/// twice.
#[derive(Debug)]
pub struct PresetBatch<'a> {
    store: &'a PresetStore,
    /// Per group folder: its presets' names and its file names, folded.
    groups: HashMap<PathBuf, (HashSet<String>, HashSet<String>)>,
}

impl PresetBatch<'_> {
    /// Saves `preset` in `group` like [`PresetStore::save`] without
    /// `replace`: a preset of the same name in the group is
    /// [`PresetError::Exists`].
    pub fn save(&mut self, group: &str, preset: &Preset) -> Result<PathBuf, PresetError> {
        if preset.name().is_empty() {
            return Err(PresetError::EmptyName);
        }
        let dir = self.store.group_dir(group);
        let (names, files) = self.groups.entry(dir.clone()).or_insert_with(|| {
            let names = read_group(&dir, group)
                .iter()
                .map(|entry| fold(&entry.name))
                .collect();
            let files = fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|item| item.file_name().to_str().map(fold))
                .collect();
            (names, files)
        });
        let name = fold(preset.name());
        if names.contains(&name) {
            return Err(PresetError::Exists {
                name: preset.name().to_owned(),
                group: group_name(group),
            });
        }
        let path = free_path(&dir, &file_stem_for(preset.name()), None, files);
        write_atomically(&path, preset.encode().as_bytes())?;
        names.insert(name);
        if let Some(file) = path.file_name().and_then(|file| file.to_str()) {
            files.insert(fold(file));
        }
        Ok(path)
    }
}

/// A group's name as its folder is named.
pub(crate) fn group_name(group: &str) -> String {
    let group = group.trim();
    if group.is_empty() {
        String::new()
    } else {
        file_stem_for(group)
    }
}

/// A preset or group name made safe as a file name: no path separators,
/// colons, wildcards, quotes or control characters (each becomes `-`), no
/// leading dot or trailing dots and spaces, at most 100 characters;
/// "Preset" for none.
pub fn file_stem_for(name: &str) -> String {
    let mapped: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '-'
            } else {
                c
            }
        })
        .take(MAX_STEM_CHARS)
        .collect();
    let trimmed = mapped
        .trim()
        .trim_start_matches('.')
        .trim_end_matches(['.', ' '])
        .trim();
    if trimmed.is_empty() {
        "Preset".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// `dir/<stem>.json`, or `dir/<stem> N.json` for the first N that no other
/// file uses (file names compare without case and in NFC, as on macOS,
/// and a name the disk already has is taken); `own` may be reused.
pub(crate) fn unique_path(dir: &Path, stem: &str, own: Option<&Path>) -> PathBuf {
    let taken: HashSet<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|item| own.is_none_or(|own| !same_file(&item.path(), own)))
        .filter_map(|item| item.file_name().to_str().map(fold))
        .collect();
    free_path(dir, stem, own, &taken)
}

/// The first of `stem.json`, `stem 2.json`, … in `dir` that is not in
/// `taken` (folded file names) nor on the disk.
fn free_path(dir: &Path, stem: &str, own: Option<&Path>, taken: &HashSet<String>) -> PathBuf {
    let mut count = 1;
    loop {
        let file = if count == 1 {
            format!("{stem}.json")
        } else {
            format!("{stem} {count}.json")
        };
        // The disk has the last word too: whatever else it takes as the
        // same file name (beyond case and Unicode form) is never written
        // over.
        let path = dir.join(&file);
        let on_disk =
            fs::symlink_metadata(&path).is_ok() && own.is_none_or(|own| !same_file(&path, own));
        if !taken.contains(&fold(&file)) && !on_disk {
            return path;
        }
        count += 1;
    }
}

/// Whether `a` and `b` name one file: the same path, or, on a
/// case-insensitive disk, paths that differ only in case.
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (fs::metadata(a), fs::metadata(b)) {
            (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        fold(&a.to_string_lossy()) == fold(&b.to_string_lossy())
    }
}

/// Writes `bytes` as `to`, a renamed `from`, and removes `from`. On a
/// case-insensitive disk (macOS's usual APFS) a path that differs only in
/// case is the same file: writing `to` overwrites `from`, and removing
/// `from` then would delete the only copy. So such a rename rewrites
/// `from` in place and renames it, which changes the case on any disk.
pub(crate) fn move_rewritten(from: &Path, to: &Path, bytes: &[u8]) -> io::Result<()> {
    let durable = crate::files::Flush::Durable;
    if from == to {
        return crate::files::write_atomically(to, bytes, durable);
    }
    if same_file(from, to) {
        crate::files::write_atomically(from, bytes, durable)?;
        if let Some(dir) = to.parent() {
            fs::create_dir_all(dir)?;
        }
        return fs::rename(from, to);
    }
    crate::files::write_atomically(to, bytes, durable)?;
    fs::remove_file(from)
}

/// Writes `bytes` beside `path` and renames them into place, so a reader
/// never sees half a preset.
fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    crate::files::write_atomically(path, bytes, crate::files::Flush::Durable)
}

/// Whether a store takes two preset names as one: a group holds one
/// preset of each. Case aside, and in one Unicode form: "Café" typed with
/// "é" (NFC) and with a combining accent (NFD) is one name, as it is one
/// file name on macOS's APFS.
pub fn same_name(a: &str, b: &str) -> bool {
    fold(a) == fold(b)
}

/// `name` as names and file names compare: NFC, then lowercased; two
/// names are [`same_name`] when these are equal.
pub fn fold(name: &str) -> String {
    icu_normalizer::ComposingNormalizerBorrowed::new_nfc()
        .normalize(name)
        .to_lowercase()
}

fn is_preset_file(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
}

fn read_group(dir: &Path, group: &str) -> Vec<PresetEntry> {
    let mut entries: Vec<PresetEntry> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|item| !item.file_name().to_string_lossy().starts_with('.'))
        .map(|item| item.path())
        .filter(|path| is_preset_file(path))
        .map(|path| read_entry(&path, group))
        .collect();
    sort_entries(&mut entries);
    entries
}

fn read_entry(path: &Path, group: &str) -> PresetEntry {
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let loaded = fs::read_to_string(path)
        .map_err(PresetError::from)
        .and_then(|text| Preset::decode(&text));
    match loaded {
        Ok((preset, warnings)) => PresetEntry {
            group: group.to_owned(),
            path: path.to_path_buf(),
            name: preset.name().to_owned(),
            preset: Ok(preset),
            warnings,
        },
        Err(error) => PresetEntry {
            group: group.to_owned(),
            path: path.to_path_buf(),
            name: stem,
            preset: Err(error.to_string()),
            warnings: Vec::new(),
        },
    }
}

fn sort_entries(entries: &mut [PresetEntry]) {
    entries.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });
}

pub(crate) fn clean_name(name: &str) -> String {
    name.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn section_index(section: Section) -> usize {
    Section::ALL
        .iter()
        .position(|known| *known == section)
        .unwrap_or(usize::MAX)
}

fn control_index(id: ControlId) -> usize {
    CONTROLS
        .iter()
        .position(|spec| spec.id == id)
        .unwrap_or(usize::MAX)
}

/// Copies `section`'s structured values from `from` into `to`, keeping
/// `to`'s registry controls (but the white balance's temperature and tint,
/// which belong to its mode).
fn copy_structure(section: Section, from: &Adjustments, to: &mut Adjustments) {
    let kept: Vec<(&ControlSpec, f32)> = controls_in(section)
        .filter(|spec| spec.kind != ControlKind::WhiteBalance)
        .map(|spec| (spec, spec.get(to)))
        .collect();
    section.copy(from, to);
    for (spec, value) in kept {
        spec.store_raw(to, value);
    }
}

/// `channels` in order without repeats; `None` when empty or all of them.
fn normalized_curve_parts(channels: &[CurveChannel]) -> Option<Vec<CurveChannel>> {
    let kept: Vec<CurveChannel> = CurveChannel::ALL
        .into_iter()
        .filter(|channel| channels.contains(channel))
        .collect();
    (!kept.is_empty() && kept.len() < CurveChannel::ALL.len()).then_some(kept)
}

/// Copies the Tone Curve's `channels` (`Parametric`: the splits) from
/// `from` into `to`, keeping the rest of `to`'s curve.
fn copy_curve_parts(channels: &[CurveChannel], from: &Adjustments, to: &mut Adjustments) {
    let (from, to) = (&from.tone_curve, &mut to.tone_curve);
    for channel in channels {
        match channel {
            CurveChannel::Parametric => {
                to.shadow_split = from.shadow_split;
                to.midtone_split = from.midtone_split;
                to.highlight_split = from.highlight_split;
            }
            CurveChannel::Rgb => to.point = from.point.clone(),
            CurveChannel::Red => to.red = from.red.clone(),
            CurveChannel::Green => to.green = from.green.clone(),
            CurveChannel::Blue => to.blue = from.blue.clone(),
        }
    }
}

/// The structured values of `parts` of `source`, everything else default.
fn structure_of(parts: &[Section], source: &Adjustments) -> Adjustments {
    let mut values = Adjustments::default();
    for section in parts {
        copy_structure(*section, source, &mut values);
    }
    values
}

/// `values` as a document's `adjustments`, without the groups at their
/// defaults.
fn sparse(values: &Adjustments) -> Value {
    let mut value = serde_json::to_value(values).expect("adjustments serialize");
    let neutral = serde_json::to_value(Adjustments::default()).expect("adjustments serialize");
    if let (Some(map), Some(neutral)) = (value.as_object_mut(), neutral.as_object()) {
        map.retain(|key, value| neutral.get(key) != Some(value));
    }
    value
}

#[derive(Serialize)]
struct PresetOut<'a> {
    format: &'static str,
    version: u32,
    name: &'a str,
    settings_schema: u32,
    #[serde(skip_serializing_if = "ControlsOut::is_empty")]
    controls: ControlsOut<'a>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    parts: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tone_curve_parts: Option<Vec<&'static str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    adjustments: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recipe: Option<&'a Value>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    favourite: bool,
}

/// The controls as a JSON object in panel order.
struct ControlsOut<'a>(&'a [(ControlId, f32)]);

impl ControlsOut<'_> {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Serialize for ControlsOut<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (id, value) in self.0 {
            map.serialize_entry(id.as_str(), value)?;
        }
        map.end()
    }
}

#[cfg(test)]
mod tests;
