//! Lightroom develop settings as written, read from a `.lrtemplate`, a
//! Camera Raw `.xmp` preset or a catalog's develop settings text, into one
//! list of named fields that [`crate::convert`] maps.

use std::fmt;

use raw_loader::{XmpValue, read_xmp_properties};

use crate::lua::{self, LuaKey, LuaTable, LuaValue};

/// The Camera Raw settings namespace of `crs:` fields.
pub const CRS_NAMESPACE: &str = "http://ns.adobe.com/camera-raw-settings/1.0/";

/// A develop field's value as written.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldValue {
    Number(f64),
    Bool(bool),
    Text(String),
    /// A point curve: `(input, output)` pairs in `0..=255`.
    Points(Vec<[f32; 2]>),
    /// A list, table or structure (local corrections, a Look): carried
    /// as its kind only.
    Structure,
}

impl FieldValue {
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            Self::Number(value) => Some(*value != 0.0),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }
}

impl fmt::Display for FieldValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(value) => write!(formatter, "{}", format_number(*value)),
            Self::Bool(value) => write!(formatter, "{value}"),
            Self::Text(text) => write!(formatter, "“{text}”"),
            Self::Points(points) => write!(
                formatter,
                "{}",
                points
                    .iter()
                    .map(|[x, y]| format!("{x}:{y}"))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Self::Structure => write!(formatter, "(structure)"),
        }
    }
}

/// A number as Lightroom shows it: whole numbers without a point, others
/// to two decimals at most, with a sign when non-zero.
pub fn format_number(value: f64) -> String {
    let text = if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        let text = format!("{value:.2}");
        text.trim_end_matches('0').to_owned()
    };
    if value > 0.0 {
        format!("+{text}")
    } else {
        text
    }
}

/// A Lightroom preset or develop settings as written: its name, its
/// group (a Camera Raw preset's `crs:Group`), and its fields in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LightroomSettings {
    pub name: Option<String>,
    pub group: Option<String>,
    pub fields: Vec<(String, FieldValue)>,
    /// The Lua tables of [`FieldValue::Structure`] fields as written
    /// (local corrections, spots), for a photo's conversion
    /// ([`crate::convert_photo`]). Camera Raw `.xmp` files keep none.
    pub structures: Vec<(String, LuaValue)>,
}

impl LightroomSettings {
    /// The value of `field`, if present.
    pub fn get(&self, field: &str) -> Option<&FieldValue> {
        self.fields
            .iter()
            .rev()
            .find(|(name, _)| name == field)
            .map(|(_, value)| value)
    }

    pub fn has(&self, field: &str) -> bool {
        self.get(field).is_some()
    }

    /// The Lua table of the structure `field`, if it was read from Lua.
    pub fn structure(&self, field: &str) -> Option<&LuaValue> {
        self.structures
            .iter()
            .rev()
            .find(|(name, _)| name == field)
            .map(|(_, value)| value)
    }

    fn push(&mut self, name: &str, value: FieldValue) {
        match self.fields.iter_mut().find(|(known, _)| known == name) {
            Some((_, known)) => *known = value,
            None => self.fields.push((name.to_owned(), value)),
        }
    }
}

/// Why a file is not a Lightroom develop preset.
#[derive(Clone, Debug, PartialEq)]
pub enum ReadError {
    /// Not Lua or XMP as expected.
    Malformed(String),
    /// A preset of another kind (an export, metadata or Look preset).
    NotADevelopPreset(String),
}

impl fmt::Display for ReadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(why) => write!(formatter, "not a readable preset: {why}"),
            Self::NotADevelopPreset(what) => write!(formatter, "not a develop preset ({what})"),
        }
    }
}

impl std::error::Error for ReadError {}

/// Reads a `.lrtemplate` develop preset: `s = { title = …, type =
/// "Develop", value = { settings = { … } } }`.
pub fn read_lrtemplate(text: &str) -> Result<LightroomSettings, ReadError> {
    let (_, value) =
        lua::parse_assignment(text).map_err(|error| ReadError::Malformed(error.to_string()))?;
    let table = value
        .as_table()
        .ok_or_else(|| ReadError::Malformed("not a table".to_owned()))?;
    if let Some(kind) = table.get("type").and_then(LuaValue::as_str)
        && kind != "Develop"
    {
        return Err(ReadError::NotADevelopPreset(format!("a {kind} template")));
    }
    let settings = table
        .get("value")
        .and_then(LuaValue::as_table)
        .and_then(|value| value.get("settings"))
        .and_then(LuaValue::as_table)
        .ok_or_else(|| ReadError::NotADevelopPreset("no develop settings".to_owned()))?;
    let mut read = settings_of(settings);
    read.name = table
        .get("title")
        .and_then(LuaValue::as_str)
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_owned);
    Ok(read)
}

/// Reads a catalog's develop settings text (`s = { Field = …, … }`, the
/// same Lua as a template's settings).
pub fn read_develop_text(text: &str) -> Result<LightroomSettings, ReadError> {
    let (_, value) =
        lua::parse_assignment(text).map_err(|error| ReadError::Malformed(error.to_string()))?;
    let table = value
        .as_table()
        .ok_or_else(|| ReadError::Malformed("not a table".to_owned()))?;
    Ok(settings_of(table))
}

fn settings_of(table: &LuaTable) -> LightroomSettings {
    let mut read = LightroomSettings::default();
    for (key, value) in &table.fields {
        let LuaKey::Name(name) = key else {
            continue;
        };
        let value = match value {
            LuaValue::Nil => continue,
            LuaValue::Bool(value) => FieldValue::Bool(*value),
            LuaValue::Number(value) => FieldValue::Number(*value),
            LuaValue::String(text) => FieldValue::Text(text.clone()),
            LuaValue::Table(table) if is_curve(name) => table
                .list()
                .and_then(|list| {
                    list.iter()
                        .map(|value| match value {
                            LuaValue::Number(number) => Some(*number as f32),
                            _ => None,
                        })
                        .collect::<Option<Vec<f32>>>()
                })
                .and_then(|numbers| pairs(&numbers))
                .map_or(FieldValue::Structure, FieldValue::Points),
            LuaValue::Table(table) => {
                if name == "Look"
                    && let Some(look) = look_name_in_lua(table)
                {
                    read.push("LookName", FieldValue::Text(look));
                }
                read.structures.push((name.clone(), value.clone()));
                FieldValue::Structure
            }
        };
        read.push(name, value);
    }
    read
}

/// A Lua `Look = { Name = "Adobe Color", … }`'s name.
fn look_name_in_lua(table: &LuaTable) -> Option<String> {
    table
        .fields
        .iter()
        .find_map(|(key, value)| match (key, value) {
            (LuaKey::Name(key), LuaValue::String(name))
                if key == "Name" && !name.trim().is_empty() =>
            {
                Some(name.trim().to_owned())
            }
            _ => None,
        })
}

/// A Camera Raw `.xmp`'s `crs:Look` structure's `crs:Name` (the XMP reader
/// does not open structures): an attribute or an element.
fn look_name_in_xmp(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    let start = text.find("<crs:Look")?;
    let rest = &text[start..];
    let end = rest.find("</crs:Look>").unwrap_or(rest.len());
    let look = &rest[..end];
    let name = if let Some(at) = look.find("crs:Name=\"") {
        let value = &look[at + "crs:Name=\"".len()..];
        value[..value.find('"')?].to_owned()
    } else {
        let at = look.find("<crs:Name>")?;
        let value = &look[at + "<crs:Name>".len()..];
        let value = &value[..value.find("</crs:Name>")?];
        // An rdf:Alt's default, or the text itself.
        match value.find("<rdf:li") {
            Some(li) => {
                let item = &value[li..];
                let open = item.find('>')? + 1;
                item[open..open + item[open..].find('<')?].to_owned()
            }
            None => value.to_owned(),
        }
    };
    let name = name.replace("&amp;", "&");
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

fn is_curve(field: &str) -> bool {
    field.starts_with("ToneCurve") && !field.starts_with("ToneCurveName")
}

/// A flat `x, y, x, y, …` list as points; `None` when odd.
fn pairs(numbers: &[f32]) -> Option<Vec<[f32; 2]>> {
    numbers.len().is_multiple_of(2).then(|| {
        numbers
            .chunks_exact(2)
            .map(|pair| [pair[0], pair[1]])
            .collect()
    })
}

/// Fields of a Camera Raw preset that describe the preset, not settings.
const XMP_PRESET_METADATA: &[&str] = &[
    "PresetType",
    "Cluster",
    "UUID",
    "SupportsAmount",
    "SupportsAmount2",
    "SupportsColor",
    "SupportsMonochrome",
    "SupportsHighDynamicRange",
    "SupportsNormalDynamicRange",
    "SupportsSceneReferred",
    "SupportsOutputReferred",
    "RequiresRGBTables",
    "CameraModelRestriction",
    "Copyright",
    "ContactInfo",
    "Name",
    "ShortName",
    "SortName",
    "Group",
    "Description",
    "HasSettings",
    "ShowInPresets",
    "ShowInQuickActions",
    "CompatibleVersion",
    "Version",
];

/// Reads a Camera Raw `.xmp` develop preset: its `crs:` fields, curves
/// as `rdf:Seq` lists of `"x, y"`.
pub fn read_xmp_preset(bytes: &[u8]) -> Result<LightroomSettings, ReadError> {
    let properties = read_xmp_properties(bytes)
        .ok_or_else(|| ReadError::Malformed("not XMP, or too large".to_owned()))?;
    let crs: Vec<_> = properties
        .into_iter()
        .filter(|property| property.namespace == CRS_NAMESPACE)
        .collect();
    let text = |name: &str| {
        crs.iter()
            .find(|property| property.name == name)
            .and_then(|property| match &property.value {
                XmpValue::Text(text) => Some(text.trim().to_owned()),
                XmpValue::Alternative(alternatives) => alternatives
                    .iter()
                    .find(|(language, _)| language == "x-default")
                    .or(alternatives.first())
                    .map(|(_, text)| text.trim().to_owned()),
                _ => None,
            })
            .filter(|text| !text.is_empty())
    };
    match text("PresetType").as_deref() {
        None | Some("Normal") => {}
        Some(kind) => {
            return Err(ReadError::NotADevelopPreset(format!(
                "a Camera Raw “{kind}” preset"
            )));
        }
    }
    if crs.is_empty() {
        return Err(ReadError::NotADevelopPreset(
            "no Camera Raw settings".to_owned(),
        ));
    }
    let mut read = LightroomSettings {
        name: text("Name"),
        group: text("Group"),
        fields: Vec::new(),
        structures: Vec::new(),
    };
    for property in &crs {
        if XMP_PRESET_METADATA.contains(&property.name.as_str()) {
            continue;
        }
        let value = match &property.value {
            XmpValue::Text(text) => xmp_scalar(text),
            XmpValue::List(items) if is_curve(&property.name) => items
                .iter()
                .map(|item| {
                    let (x, y) = item.split_once(',')?;
                    Some([x.trim().parse().ok()?, y.trim().parse().ok()?])
                })
                .collect::<Option<Vec<[f32; 2]>>>()
                .map_or(FieldValue::Structure, FieldValue::Points),
            _ => FieldValue::Structure,
        };
        read.push(&property.name, value);
    }
    if read.has("Look")
        && !read.has("LookName")
        && let Some(look) = look_name_in_xmp(bytes)
    {
        read.push("LookName", FieldValue::Text(look));
    }
    Ok(read)
}

/// An XMP attribute's text as a number (`"+25"`), a boolean (`"True"`)
/// or text.
fn xmp_scalar(text: &str) -> FieldValue {
    let trimmed = text.trim();
    match trimmed {
        "True" | "true" => return FieldValue::Bool(true),
        "False" | "false" => return FieldValue::Bool(false),
        _ => {}
    }
    let number = trimmed.strip_prefix('+').unwrap_or(trimmed);
    match number.parse::<f64>() {
        Ok(value) if value.is_finite() && !number.is_empty() => FieldValue::Number(value),
        _ => FieldValue::Text(text.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_template_and_its_xmp_read_the_same() {
        let template = r#"s = {
	id = "0D0B0A0E-0000-4000-8000-000000000001",
	internalName = "Synthetic Look",
	title = "Synthetic Look",
	type = "Develop",
	value = {
		settings = {
			Highlights2012 = -15,
			SharpenRadius = 1.4,
			ConvertToGrayscale = false,
			CameraProfile = "Adobe Standard",
			ToneCurvePV2012 = {
				0,
				10,
				128,
				120,
				255,
				250,
			},
			GradientBasedCorrections = { { What = "Correction" } },
		},
		uuid = "0D0B0A0E-0000-4000-8000-000000000002",
	},
	version = 0,
}
"#;
        let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
   crs:PresetType="Normal" crs:Version="16.0" crs:Highlights2012="-15" crs:SharpenRadius="+1.4"
   crs:ConvertToGrayscale="False" crs:CameraProfile="Adobe Standard">
   <crs:Name><rdf:Alt><rdf:li xml:lang="x-default">Synthetic Look</rdf:li></rdf:Alt></crs:Name>
   <crs:Group><rdf:Alt><rdf:li xml:lang="x-default">Synthetic Pack</rdf:li></rdf:Alt></crs:Group>
   <crs:ToneCurvePV2012><rdf:Seq><rdf:li>0, 10</rdf:li><rdf:li>128, 120</rdf:li><rdf:li>255, 250</rdf:li></rdf:Seq></crs:ToneCurvePV2012>
   <crs:GradientBasedCorrections><rdf:Seq><rdf:li><rdf:Description crs:What="Correction"/></rdf:li></rdf:Seq></crs:GradientBasedCorrections>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;
        let from_template = read_lrtemplate(template).expect("template");
        let from_xmp = read_xmp_preset(xmp.as_bytes()).expect("xmp");
        assert_eq!(from_template.name.as_deref(), Some("Synthetic Look"));
        assert_eq!(from_xmp.group.as_deref(), Some("Synthetic Pack"));
        assert_eq!(from_template.fields, from_xmp.fields);
        assert_eq!(
            from_xmp.get("ToneCurvePV2012"),
            Some(&FieldValue::Points(vec![
                [0.0, 10.0],
                [128.0, 120.0],
                [255.0, 250.0]
            ]))
        );
        assert_eq!(
            from_xmp.get("GradientBasedCorrections"),
            Some(&FieldValue::Structure)
        );
        assert!(!from_xmp.has("Version"), "preset metadata is not a field");
    }

    #[test]
    fn other_presets_are_refused() {
        let export = r#"s = { title = "Web", type = "Export", value = {} }"#;
        assert!(matches!(
            read_lrtemplate(export),
            Err(ReadError::NotADevelopPreset(_))
        ));
        let look = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:PresetType="Look"/></rdf:RDF></x:xmpmeta>"#;
        assert!(matches!(
            read_xmp_preset(look.as_bytes()),
            Err(ReadError::NotADevelopPreset(_))
        ));
        assert!(matches!(
            read_xmp_preset(b"not xml"),
            Err(ReadError::Malformed(_))
        ));
        assert!(matches!(
            read_lrtemplate("s = os.exit()"),
            Err(ReadError::Malformed(_))
        ));
    }

    #[test]
    fn numbers_read_as_lightroom_shows_them() {
        assert_eq!(format_number(25.0), "+25");
        assert_eq!(format_number(-0.35), "-0.35");
        assert_eq!(format_number(1.2), "+1.2");
        assert_eq!(format_number(0.0), "0");
        assert_eq!(xmp_scalar("+1.2"), FieldValue::Number(1.2));
        assert_eq!(xmp_scalar("As Shot"), FieldValue::Text("As Shot".into()));
        assert_eq!(xmp_scalar("+"), FieldValue::Text("+".into()));
    }
}
