//! Typed develop settings and their versioned serialized document.

use std::fmt;

use image_domain::{EditParameters, ExposureEv, Geometry, ProcessVersion};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::SettingsError;
use crate::registry::CONTROLS;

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
pub const SETTINGS_SCHEMA_VERSION: u32 = 2;

/// The complete nondestructive develop state of one photo.
///
/// `process_version` is per-photo state, not an adjustment: copy, paste,
/// presets, and sync transfer [`Adjustments`] only, so a target photo always
/// keeps its own process. Only an explicit full reset or "update to current
/// process" moves a photo to [`ProcessVersion::LATEST`].
#[derive(Clone, Debug, PartialEq)]
pub struct DevelopSettings {
    pub process_version: ProcessVersion,
    pub adjustments: Adjustments,
}

impl Default for DevelopSettings {
    /// Neutral adjustments under the latest process: the state of a new
    /// photo and the result of a full reset.
    fn default() -> Self {
        Self {
            process_version: ProcessVersion::LATEST,
            adjustments: Adjustments::default(),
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
    pub light: LightAdjustments,
    /// Framing: crop, straighten, quarter turns and flip. See
    /// [`Geometry`] for the coordinate system. Omitted from the document
    /// while it is the as-shot default, so unframed documents and their
    /// render keys look exactly as before the field existed.
    #[serde(skip_serializing_if = "Geometry::is_default")]
    pub geometry: Geometry,
}

/// The Light section.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LightAdjustments {
    /// Scene-linear exposure in stops.
    pub exposure_ev: f32,
}

impl Default for LightAdjustments {
    fn default() -> Self {
        Self { exposure_ev: 0.0 }
    }
}

#[derive(Serialize)]
struct DocumentOut<'a> {
    schema_version: u32,
    process_version: u32,
    adjustments: &'a Adjustments,
}

#[derive(Deserialize)]
struct DocumentIn {
    schema_version: u32,
    #[serde(default)]
    process_version: Option<u32>,
    #[serde(default)]
    adjustments: Adjustments,
}

#[derive(Serialize)]
struct RenderKeyInput<'a> {
    process_version: u32,
    adjustments: &'a Adjustments,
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
        if found < 1 {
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
        }
        .sanitized()
    }

    /// Migrates the pre-document catalog representation (schema "0": a
    /// single `exposure_ev REAL` column, as written by the catalog/preview
    /// spike's `edit_state` table) into typed settings. The value is kept
    /// exactly, apart from clamping into the registry range, and is
    /// interpreted by [`Self::UNVERSIONED_PROCESS`].
    pub fn from_legacy_exposure_ev(exposure_ev: f64) -> Result<Self, SettingsError> {
        Self {
            process_version: Self::UNVERSIONED_PROCESS,
            adjustments: Adjustments {
                light: LightAdjustments {
                    exposure_ev: exposure_ev as f32,
                },
                ..Adjustments::default()
            },
        }
        .sanitized()
    }

    /// The validated render-facing projection of these settings.
    pub fn to_edit_parameters(&self) -> Result<EditParameters, SettingsError> {
        Ok(EditParameters::with_process(
            self.process_version,
            ExposureEv::new(self.adjustments.light.exposure_ev)?,
        )
        .with_geometry(self.adjustments.geometry))
    }

    /// A deterministic digest of everything that affects rendering: the
    /// process version and every adjustment value. Derived artifacts
    /// (previews, developed caches, exports) must include it in their keys so
    /// a process change can never reuse output rendered by another process.
    /// The schema version is deliberately excluded: a pure storage migration
    /// does not change pixels.
    pub fn render_key(&self) -> RenderKey {
        let canonical = serde_json::to_vec(&RenderKeyInput {
            process_version: self.process_version.number(),
            adjustments: &self.adjustments,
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

/// Clamps loaded framing into range: the crop into the frame, the angle to
/// ±45° and the turns modulo four. Non-finite values are rejected.
pub(crate) fn sanitized_geometry(mut geometry: Geometry) -> Result<Geometry, SettingsError> {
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
                light: LightAdjustments { exposure_ev: value },
                ..Adjustments::default()
            },
        }
    }

    #[test]
    fn current_schema_document_is_pinned_and_round_trips() {
        let settings = exposure(1.25);
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":2,"process_version":1,"adjustments":{"light":{"exposure_ev":1.25}}}"#
        );
        assert_eq!(DevelopSettings::decode(&encoded).expect("decode"), settings);
    }

    #[test]
    fn geometry_document_is_pinned_and_round_trips() {
        let mut settings = exposure(0.0);
        settings.adjustments.geometry = Geometry {
            crop: Some(CropRect::new(0.125, 0.25, 0.5, 0.625)),
            straighten_degrees: -2.5,
            quarter_turns: 1,
            flip_horizontal: true,
        };
        let encoded = settings.encode();
        assert_eq!(
            encoded,
            r#"{"schema_version":2,"process_version":1,"adjustments":{"light":{"exposure_ev":0.0},"geometry":{"crop":{"x":0.125,"y":0.25,"width":0.5,"height":0.625},"straighten_degrees":-2.5,"quarter_turns":1,"flip_horizontal":true}}}"#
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

    #[test]
    fn schema_one_migrates_to_the_as_shot_framing() {
        let migrated = DevelopSettings::decode(
            r#"{"schema_version":1,"process_version":1,"adjustments":{"light":{"exposure_ev":0.5},"geometry":{"quarter_turns":2}}}"#,
        )
        .expect("migrate");
        assert_eq!(migrated, exposure(0.5));
        assert!(migrated.adjustments.geometry.is_default());
        assert!(migrated.encode().starts_with(r#"{"schema_version":2,"#));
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
            DevelopSettings::decode(r#"{"schema_version":3}"#),
            Err(SettingsError::NewerSchema {
                found: 3,
                supported: 2
            })
        ));
        assert!(matches!(
            DevelopSettings::decode(r#"{"schema_version":0}"#),
            Err(SettingsError::UnsupportedSchema(0))
        ));
        assert!(matches!(
            DevelopSettings::decode(r#"{"schema_version":1,"process_version":9}"#),
            Err(SettingsError::UnknownProcess(9))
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
        })
        .expect("json");
        assert!(rendered.starts_with(r#"{"process_version":1,"#));
    }

    #[test]
    fn edit_parameters_carry_the_photo_process() {
        let parameters = exposure(-2.0).to_edit_parameters().expect("parameters");
        assert_eq!(parameters.process, ProcessVersion::V1);
        assert_eq!(parameters.exposure.stops(), -2.0);
    }
}
