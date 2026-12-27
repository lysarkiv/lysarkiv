//! Lightroom's local adjustment presets (#417): the settings the brush,
//! the gradients and the range masks save as `.lrtemplate` files of type
//! `LocalizedAdjustmentPreset`. Each is a short list of slider values for
//! the masked area, never the area itself, so it becomes a mask preset
//! ([`MaskPreset`]).
//!
//! The template's keys are Camera Raw's `Local*` field names in lower camel
//! case (`exposure2012` is `LocalExposure2012`, `exposure` the process 2010
//! `LocalExposure`), with Lightroom's stored values (`−1..1`, exposure in
//! quarters of the `±4` EV slider). They are mapped by the same table as a
//! photo's masks ([`crate::mapping`]); an adjustment Lysarkiv's masks lack is
//! listed by name.

use develop_settings::mask_presets::MaskPreset;

use crate::lua::{self, LuaKey, LuaTable, LuaValue};
use crate::mapping::local_adjustments;

/// The `type` of a local adjustment preset template.
pub const LOCAL_TYPE: &str = "LocalizedAdjustmentPreset";

/// A local adjustment preset read into a mask preset.
#[derive(Clone, Debug, PartialEq)]
pub struct LocalPreset {
    pub preset: MaskPreset,
    /// Its adjustments Lysarkiv's masks lack ("Dehaze", "Sharpness"), sorted.
    pub missing: Vec<String>,
    /// A value was beyond Lysarkiv's range and is at its limit.
    pub clamped: bool,
}

impl LocalPreset {
    /// What the review says of it: "Dehaze, Sharpness not carried", or "".
    pub fn note(&self) -> String {
        let mut parts = Vec::new();
        if !self.missing.is_empty() {
            parts.push(format!("{} not carried", self.missing.join(", ")));
        }
        if self.clamped {
            parts.push("an adjustment beyond Lysarkiv's range, at its limit".to_owned());
        }
        parts.join("; ")
    }
}

/// Reads a local adjustment preset template's text; `fallback` names it
/// when it has no title (its file's stem).
pub fn read_local_preset(text: &str, fallback: &str) -> Result<LocalPreset, String> {
    let (_, value) = lua::parse_assignment(text).map_err(|error| error.to_string())?;
    let table = value.as_table().ok_or("not a table")?;
    let kind = table.get("type").and_then(LuaValue::as_str);
    if kind != Some(LOCAL_TYPE) {
        return Err(format!(
            "not a local adjustment preset ({})",
            kind.unwrap_or("no type")
        ));
    }
    let value = table
        .get("value")
        .and_then(LuaValue::as_table)
        .ok_or("no adjustments")?;
    // Lightroom writes the values in `value`; accept them one level down
    // in `settings` too, as a develop template has them.
    let settings = value
        .get("settings")
        .and_then(LuaValue::as_table)
        .unwrap_or(value);
    let mut fields = LuaTable::default();
    let mut structures = Vec::new();
    for (key, value) in &settings.fields {
        let LuaKey::Name(key) = key else {
            continue;
        };
        let name = local_name(key);
        match value {
            LuaValue::Number(_) => fields.fields.push((LuaKey::Name(name), value.clone())),
            LuaValue::Table(table) if !table.fields.is_empty() => {
                structures.push(label(name.trim_start_matches("Local")));
            }
            _ => {}
        }
    }
    let read = local_adjustments(&fields, 1.0);
    let mut missing = read.missing;
    missing.extend(structures);
    missing.sort();
    missing.dedup();
    let title = ["title", "internalName"]
        .into_iter()
        .filter_map(|key| table.get(key).and_then(LuaValue::as_str))
        .map(shown)
        .find(|title| !title.is_empty())
        .unwrap_or(fallback);
    let title = if title.trim().is_empty() {
        "Mask Preset"
    } else {
        title
    };
    Ok(LocalPreset {
        preset: MaskPreset::new(title, read.edits),
        missing,
        clamped: read.clamped,
    })
}

/// A title as Lightroom shows it: a localised `$$$/Key=Text` is its text.
fn shown(title: &str) -> &str {
    let title = title.trim();
    title
        .strip_prefix("$$$/")
        .and_then(|keyed| keyed.split_once('='))
        .map_or(title, |(_, text)| text.trim())
}

/// A template key as Camera Raw's field: `exposure2012` →
/// `LocalExposure2012`; one already named `Local…` is kept.
fn local_name(key: &str) -> String {
    if key.starts_with("Local") {
        return key.to_owned();
    }
    let key = key.strip_prefix("local_").unwrap_or(key);
    let mut chars = key.chars();
    let first = chars.next().map(|c| c.to_ascii_uppercase());
    format!(
        "Local{}{}",
        first.map(String::from).unwrap_or_default(),
        chars.as_str()
    )
}

/// `MainCurve` → `Main Curve`.
fn label(name: &str) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up template in Lightroom's shape (keys in `value`).
    const BURN: &str = r#"s = {
	id = "00000000-0000-0000-0000-000000000417",
	internalName = "Synthetic Burn",
	title = "Synthetic Burn",
	type = "LocalizedAdjustmentPreset",
	value = {
		clarity2012 = 0,
		contrast2012 = 0.1,
		dehaze = 0.2,
		exposure = 0,
		exposure2012 = -0.08,
		highlights2012 = -0.25,
		saturation = 0,
		sharpness = 0,
		temperature = 0.05,
		texture = -0.3,
		toningHue = 240,
		toningSaturation = 0,
		whites2012 = 0,
		blacks2012 = -0.1,
		curveRefineSaturation = 100,
		uuid = "synthetic",
	},
	version = 0,
}"#;

    #[test]
    fn a_template_maps_onto_the_mask_sliders_and_lists_the_rest() {
        let read = read_local_preset(BURN, "Stem").expect("read");
        let edits = read.preset.edits();
        assert_eq!(read.preset.name(), "Synthetic Burn");
        assert!((edits.exposure + 0.32).abs() < 1e-6, "{}", edits.exposure);
        assert!((edits.contrast - 10.0).abs() < 1e-4);
        assert!((edits.highlights + 25.0).abs() < 1e-4);
        assert!((edits.temperature - 5.0).abs() < 1e-4);
        assert!((edits.texture + 30.0).abs() < 1e-4);
        assert_eq!(
            (edits.shadows, edits.saturation, edits.clarity),
            (0.0, 0.0, 0.0)
        );
        // Toning hue without saturation, sharpness at 0 and Refine
        // Saturation at 100 change nothing, so they are not listed.
        assert_eq!(read.missing, ["Blacks", "Dehaze"]);
        assert!(!read.clamped);
        assert_eq!(read.note(), "Blacks, Dehaze not carried");
    }

    /// Lightroom's own key names, `local_…` straight in `value`.
    const LIFT: &str = include_str!("../tests/local-fixtures/Synthetic Lift.lrtemplate");

    #[test]
    fn lightrooms_local_keys_scale_onto_the_mask_sliders() {
        let read = read_local_preset(LIFT, "Stem").expect("read");
        let edits = read.preset.edits();
        assert_eq!(read.preset.name(), "Synthetic Lift");
        let near = |value: f32, expected: f32| (value - expected).abs() < 1e-4;
        // Exposure is in quarters of the ±4 EV slider; the rest −1..1.
        assert!(near(edits.exposure, 0.5), "{}", edits.exposure);
        assert!(near(edits.contrast, 20.0), "{}", edits.contrast);
        assert!(near(edits.clarity, -15.0), "{}", edits.clarity);
        assert!(near(edits.temperature, 10.0), "{}", edits.temperature);
        assert!(near(edits.tint, -5.0), "{}", edits.tint);
        assert!(near(edits.saturation, 30.0), "{}", edits.saturation);
        assert!(near(edits.highlights, -40.0), "{}", edits.highlights);
        assert_eq!(
            read.missing,
            ["Dehaze", "Luminance Noise", "Sharpness", "Toning Luminance"]
        );
        assert!(!read.clamped);
    }

    #[test]
    fn a_localised_title_is_its_text() {
        let text = "s = { title = \"$$$/AgPreset/Synthetic=Soft Glow\", \
                    type = \"LocalizedAdjustmentPreset\", value = { local_Clarity2012 = -0.2 } }";
        let read = read_local_preset(text, "Stem").expect("read");
        assert_eq!(read.preset.name(), "Soft Glow");
    }

    #[test]
    fn older_and_settings_shaped_templates_read_too() {
        // Process 2010's `exposure`, values under `settings`, and a curve.
        let old = "s = { title = \"\", type = \"LocalizedAdjustmentPreset\", value = { settings = \
                   { Exposure = -0.25, Clarity = 0.5, mainCurve = { 0, 0, 255, 255 } } } }";
        let read = read_local_preset(old, "Darken").expect("read");
        assert_eq!(read.preset.name(), "Darken");
        assert_eq!(read.preset.edits().exposure, -1.0);
        assert_eq!(read.preset.edits().clarity, 50.0);
        assert_eq!(read.missing, ["Main Curve"]);

        let wild = "s = { type = \"LocalizedAdjustmentPreset\", value = { exposure2012 = 2 } }";
        let read = read_local_preset(wild, "Wild").expect("read");
        assert_eq!(read.preset.edits().exposure, 4.0);
        assert!(read.clamped);

        let develop = "s = { title = \"X\", type = \"Develop\", value = { settings = {} } }";
        assert!(read_local_preset(develop, "X").is_err());
    }
}
