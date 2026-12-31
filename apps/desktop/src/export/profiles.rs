//! Export profiles (#298): named sets of the Export dialog's choices,
//! app-wide, in one small JSON file in the per-user data folder next to
//! the develop presets:
//!
//! ```json
//! {
//!   "profiles": [
//!     {
//!       "folder": "/Users/someone/Pictures/Web",
//!       "keywords": "hierarchy",
//!       "metadata": "all-except-location",
//!       "name": "Web & sharing",
//!       "overwrite": "number",
//!       "quality": 90,
//!       "sharpen": {
//!         "for": "screen",
//!         "level": "standard"
//!       },
//!       "size": 2000,
//!       "template": "{date}-{original}"
//!     }
//!   ],
//!   "version": 1
//! }
//! ```
//!
//! `size` is a long edge in pixels or `"original"`; a missing key takes the
//! dialog's default, and `folder` may start with `~/`. `sharpen` is the
//! output sharpening (#300): `for` is `"off"` or `"screen"` and `level` is
//! `"low"`, `"standard"`, `"high"` or `"custom"`, which adds `amount`
//! (0–150 %), `radius` (0.3–2.0 output pixels) and `threshold` (0–20
//! levels); a profile without it does not sharpen, and one with another
//! key, level or value in it cannot be read. `colour_space` is `"srgb"`
//! (also when it is missing) or `"display-p3"`; it is written only for
//! Display P3, so an sRGB profile reads the same in an older build. Keys this version does not
//! know are kept when the file is written again, as are entries it cannot
//! read. A file from a newer version, or one that cannot be
//! read, is used as far as it can be but never rewritten.

use std::path::{Path, PathBuf};

use render_core::OutputSpace;
use render_core::export::{
    ExportSize, FilenameTemplate, KeywordExport, MetadataMode, OutputSharpening, OverwritePolicy,
    SharpenFor, SharpenLevel, SharpenParams,
};
use serde_json::{Map, Value, json};

use super::{ExportSettings, MAX_LONG_EDGE};

/// The file's name in the per-user data folder.
pub const FILE_NAME: &str = "Export Profiles.json";
/// The format this version reads and writes.
pub const VERSION: u64 = 1;
/// The longest profile name, in characters.
pub const MAX_NAME_CHARS: usize = 64;

/// One saved profile.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub name: String,
    pub settings: ExportSettings,
    /// The entry as read, so keys this version does not know survive.
    entry: Map<String, Value>,
}

/// The profiles file, as read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Profiles {
    profiles: Vec<Profile>,
    /// Entries that could not be read, written back as they were.
    unread: Vec<Value>,
    /// The file's other top-level keys.
    rest: Map<String, Value>,
    /// Why the file is not to be written, if it is not.
    read_only: Option<String>,
    /// What could not be read, for the dialog.
    warnings: Vec<String>,
}

impl Profiles {
    /// Where the profiles of the data folder `root` live.
    pub fn path_in(root: &Path) -> PathBuf {
        root.join(FILE_NAME)
    }

    /// Reads the file at `path`; a missing file has no profiles.
    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => Self {
                read_only: Some(format!("{FILE_NAME} cannot be read: {error}")),
                ..Self::default()
            },
        }
    }

    pub fn parse(text: &str) -> Self {
        let unreadable = |why: String| Self {
            read_only: Some(format!(
                "{FILE_NAME} cannot be read ({why}); it is left as it is"
            )),
            ..Self::default()
        };
        let mut rest = match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(object)) => object,
            Ok(_) => return unreadable("it is not a JSON object".to_owned()),
            Err(error) => return unreadable(error.to_string()),
        };
        let mut profiles = Self::default();
        match rest.get("version").and_then(Value::as_u64) {
            Some(version) if version <= VERSION => {}
            Some(version) => {
                profiles.read_only = Some(format!(
                    "{FILE_NAME} is from a newer version of Lysarkiv (format \
                     {version}): its profiles can be used but not changed here"
                ));
            }
            None => return unreadable("it has no format version".to_owned()),
        }
        let entries = match rest.remove("profiles") {
            Some(Value::Array(entries)) => entries,
            None => Vec::new(),
            Some(_) => return unreadable("`profiles` is not a list".to_owned()),
        };
        for entry in entries {
            match read_entry(&entry) {
                Ok(profile)
                    if profiles
                        .profiles
                        .iter()
                        .any(|other| same_name(&other.name, &profile.name)) =>
                {
                    profiles
                        .warnings
                        .push(format!("“{}” is in the file twice", profile.name));
                    profiles.unread.push(entry);
                }
                Ok(profile) => profiles.profiles.push(profile),
                Err(why) => {
                    profiles.warnings.push(why);
                    profiles.unread.push(entry);
                }
            }
        }
        profiles.rest = rest;
        profiles
    }

    pub fn to_text(&self) -> String {
        let mut object = self.rest.clone();
        object.insert("version".to_owned(), json!(VERSION));
        let entries: Vec<Value> = self
            .profiles
            .iter()
            .map(|profile| Value::Object(write_entry(profile)))
            .chain(self.unread.iter().cloned())
            .collect();
        object.insert("profiles".to_owned(), Value::Array(entries));
        let mut text = serde_json::to_string_pretty(&Value::Object(object)).expect("JSON");
        text.push('\n');
        text
    }

    /// Writes the file through a temporary one, so it is whole or as it
    /// was.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(why) = &self.read_only {
            return Err(why.clone());
        }
        let fail = |error: std::io::Error| format!("could not save {FILE_NAME}: {error}");
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(fail)?;
        }
        let temporary = path.with_file_name(format!(".{FILE_NAME}.{}.tmp", std::process::id()));
        std::fs::write(&temporary, self.to_text()).map_err(fail)?;
        std::fs::rename(&temporary, path).map_err(|error| {
            let _ = std::fs::remove_file(&temporary);
            fail(error)
        })
    }

    pub fn list(&self) -> &[Profile] {
        &self.profiles
    }

    pub fn names(&self) -> Vec<String> {
        self.profiles
            .iter()
            .map(|profile| profile.name.clone())
            .collect()
    }

    /// The profile called `name` (exactly, else ignoring case).
    pub fn find(&self, name: &str) -> Option<usize> {
        self.profiles
            .iter()
            .position(|profile| profile.name == name)
            .or_else(|| {
                self.profiles
                    .iter()
                    .position(|profile| same_name(&profile.name, name))
            })
    }

    pub fn read_only(&self) -> Option<&str> {
        self.read_only.as_deref()
    }

    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Adds a profile; returns its index.
    pub fn add(&mut self, name: &str, settings: ExportSettings) -> Result<usize, String> {
        self.writable()?;
        let name = self.check_name(name, None)?;
        self.profiles.push(Profile {
            name,
            settings,
            entry: Map::new(),
        });
        Ok(self.profiles.len() - 1)
    }

    pub fn update(&mut self, index: usize, settings: ExportSettings) -> Result<(), String> {
        self.writable()?;
        let profile = self.profiles.get_mut(index).ok_or("no such profile")?;
        profile.settings = settings;
        Ok(())
    }

    pub fn rename(&mut self, index: usize, name: &str) -> Result<(), String> {
        self.writable()?;
        let name = self.check_name(name, Some(index))?;
        let profile = self.profiles.get_mut(index).ok_or("no such profile")?;
        profile.name = name;
        Ok(())
    }

    pub fn remove(&mut self, index: usize) -> Result<Profile, String> {
        self.writable()?;
        if index >= self.profiles.len() {
            return Err("no such profile".to_owned());
        }
        Ok(self.profiles.remove(index))
    }

    fn writable(&self) -> Result<(), String> {
        self.read_only.clone().map_or(Ok(()), Err)
    }

    /// `name`, trimmed, if it can name a profile other than `except`.
    pub fn check_name(&self, name: &str, except: Option<usize>) -> Result<String, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Type a name for the profile.".to_owned());
        }
        if name.chars().any(char::is_control) {
            return Err("A profile name cannot hold control characters.".to_owned());
        }
        if name.chars().count() > MAX_NAME_CHARS {
            return Err(format!(
                "A profile name can be at most {MAX_NAME_CHARS} characters."
            ));
        }
        let taken = self
            .profiles
            .iter()
            .enumerate()
            .any(|(index, profile)| Some(index) != except && same_name(&profile.name, name));
        if taken {
            return Err(format!("There is already a profile called “{name}”."));
        }
        Ok(name.to_owned())
    }
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// One entry, or why it cannot be used.
fn read_entry(entry: &Value) -> Result<Profile, String> {
    let object = entry
        .as_object()
        .ok_or("a profile that is not a JSON object")?;
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty() && !name.chars().any(char::is_control))
        .ok_or("a profile without a name")?
        .to_owned();
    let bad = |key: &str| format!("“{name}”: its {key} cannot be read");
    let mut settings = ExportSettings::default();
    if let Some(folder) = object.get("folder") {
        let folder = folder.as_str().ok_or_else(|| bad("folder"))?;
        settings.folder = (!folder.is_empty()).then(|| expand_home(folder));
    }
    if let Some(size) = object.get("size") {
        settings.size = match size {
            Value::String(text) if text == "original" => ExportSize::Original,
            _ => size
                .as_u64()
                .and_then(|edge| u32::try_from(edge).ok())
                .filter(|edge| (1..=MAX_LONG_EDGE).contains(edge))
                .map(ExportSize::LongEdge)
                .ok_or_else(|| bad("size"))?,
        };
    }
    if let Some(quality) = object.get("quality") {
        settings.quality = quality
            .as_u64()
            .filter(|quality| (1..=100).contains(quality))
            .and_then(|quality| u8::try_from(quality).ok())
            .ok_or_else(|| bad("quality"))?;
    }
    if let Some(template) = object.get("template") {
        let template = template.as_str().ok_or_else(|| bad("template"))?;
        FilenameTemplate::new(template)
            .map_err(|error| format!("“{name}”: its template cannot be used: {error}"))?;
        template.clone_into(&mut settings.template);
    }
    if let Some(policy) = object.get("overwrite") {
        settings.policy = policy
            .as_str()
            .and_then(OverwritePolicy::parse)
            .ok_or_else(|| bad("overwrite"))?;
    }
    let strip_gps = object.get("strip_gps").map_or(Ok(false), |value| {
        value.as_bool().ok_or_else(|| bad("strip_gps"))
    })?;
    settings.metadata = match object.get("metadata") {
        Some(Value::String(value)) => MetadataMode::parse(value).ok_or_else(|| bad("metadata"))?,
        Some(Value::Bool(include)) => MetadataMode::from_legacy(*include, strip_gps),
        None => MetadataMode::from_legacy(true, strip_gps),
        Some(_) => return Err(bad("metadata")),
    };
    if let Some(keywords) = object.get("keywords") {
        settings.keywords = keywords
            .as_str()
            .and_then(KeywordExport::parse)
            .ok_or_else(|| bad("keywords"))?;
    }
    if let Some(sharpen) = object.get("sharpen") {
        settings.sharpening = read_sharpening(sharpen).ok_or_else(|| bad("sharpening"))?;
    }
    if let Some(space) = object.get("colour_space") {
        settings.colour_space = space
            .as_str()
            .and_then(OutputSpace::parse)
            .ok_or_else(|| bad("colour space"))?;
    }
    Ok(Profile {
        name,
        settings,
        entry: object.clone(),
    })
}

fn write_entry(profile: &Profile) -> Map<String, Value> {
    let settings = &profile.settings;
    let mut entry = profile.entry.clone();
    entry.insert("name".to_owned(), json!(profile.name));
    match settings.folder.as_deref() {
        Some(folder) => entry.insert(
            "folder".to_owned(),
            json!(folder.to_string_lossy().into_owned()),
        ),
        None => entry.remove("folder"),
    };
    entry.insert(
        "size".to_owned(),
        match settings.size {
            ExportSize::Original => json!("original"),
            ExportSize::LongEdge(edge) => json!(edge),
        },
    );
    entry.insert("quality".to_owned(), json!(settings.quality));
    entry.insert("template".to_owned(), json!(settings.template));
    entry.insert("overwrite".to_owned(), json!(settings.policy.as_str()));
    entry.insert("metadata".to_owned(), json!(settings.metadata.as_str()));
    entry.remove("strip_gps");
    entry.insert("keywords".to_owned(), json!(settings.keywords.as_str()));
    entry.insert("sharpen".to_owned(), write_sharpening(settings.sharpening));
    match settings.colour_space {
        OutputSpace::Srgb => entry.remove("colour_space"),
        space => entry.insert("colour_space".to_owned(), json!(space.as_str())),
    };
    entry
}

/// The `sharpen` object's keys this version knows.
const SHARPEN_KEYS: [&str; 5] = ["for", "level", "amount", "radius", "threshold"];

/// `{"for": "screen", "level": "custom", "amount": 80, "radius": 0.8,
/// "threshold": 3}`; a key, level or value this version does not know
/// makes it unreadable rather than sharpen differently.
fn read_sharpening(value: &Value) -> Option<OutputSharpening> {
    let object = value.as_object()?;
    if object
        .keys()
        .any(|key| !SHARPEN_KEYS.contains(&key.as_str()))
    {
        return None;
    }
    let target = match object.get("for") {
        Some(target) => SharpenFor::parse(target.as_str()?)?,
        None => SharpenFor::Off,
    };
    let level = match object.get("level").map(Value::as_str) {
        None => SharpenLevel::default(),
        Some(Some("custom")) => {
            let value = |key: &str| object.get(key).and_then(Value::as_f64);
            SharpenLevel::Custom(SharpenParams::from_values(
                value("amount")?,
                value("radius")?,
                value("threshold")?,
            )?)
        }
        Some(name) => SharpenLevel::preset(name?)?,
    };
    Some(OutputSharpening { target, level })
}

/// The entry's `sharpen` object. A profile read has only keys this
/// version knows there, so it is written whole.
fn write_sharpening(sharpening: OutputSharpening) -> Value {
    let mut object = Map::new();
    object.insert("for".to_owned(), json!(sharpening.target.as_str()));
    object.insert("level".to_owned(), json!(sharpening.level.as_str()));
    if let SharpenLevel::Custom(params) = sharpening.level {
        object.insert("amount".to_owned(), json!(params.amount()));
        object.insert("radius".to_owned(), json!(params.radius()));
        object.insert("threshold".to_owned(), json!(params.threshold()));
    }
    Value::Object(object)
}

/// `~/Pictures/Web` in the home folder.
fn expand_home(folder: &str) -> PathBuf {
    match (folder.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(folder),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn web() -> ExportSettings {
        ExportSettings {
            folder: Some(PathBuf::from("/Users/someone/Pictures/Web")),
            size: ExportSize::LongEdge(2000),
            template: "{date}-{original}".to_owned(),
            metadata: MetadataMode::AllExceptLocation,
            sharpening: OutputSharpening::screen(SharpenLevel::Standard),
            ..ExportSettings::default()
        }
    }

    #[test]
    fn legacy_profile_metadata_flags_map_to_privacy_modes() {
        let profiles = Profiles::parse(
            r#"{"version":1,"profiles":[
            {"name":"Keep it","metadata":true},
            {"name":"Strip GPS","strip_gps":true},
            {"name":"Skip it","metadata":false,"strip_gps":true},
            {"name":"Only credit","metadata":"copyright-and-contact-only","strip_gps":true}
        ]}"#,
        );
        let modes = |profiles: &Profiles| {
            profiles
                .list()
                .iter()
                .map(|profile| profile.settings.metadata)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            modes(&profiles),
            [
                MetadataMode::All,
                MetadataMode::AllExceptLocation,
                MetadataMode::None,
                MetadataMode::CopyrightAndContactOnly,
            ]
        );
        let saved = profiles.to_text();
        assert!(!saved.contains("strip_gps"));
        assert_eq!(modes(&Profiles::parse(&saved)), modes(&profiles));
    }

    #[test]
    fn profiles_round_trip() {
        let mut profiles = Profiles::default();
        assert_eq!(profiles.add(" Web & sharing ", web()), Ok(0));
        let print = ExportSettings {
            folder: None,
            size: ExportSize::Original,
            quality: 100,
            policy: OverwritePolicy::Skip,
            metadata: MetadataMode::None,
            keywords: KeywordExport::LeavesOnly,
            colour_space: OutputSpace::DisplayP3,
            ..ExportSettings::default()
        };
        assert_eq!(profiles.add("Print", print.clone()), Ok(1));
        let text = profiles.to_text();
        assert!(text.contains("\"version\": 1"), "{text}");
        assert!(text.contains("\"size\": 2000"), "{text}");
        assert!(text.contains("\"size\": \"original\""), "{text}");
        let written: Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(
            written["profiles"][0]["sharpen"],
            json!({"for": "screen", "level": "standard"})
        );
        assert_eq!(
            written["profiles"][1]["sharpen"],
            json!({"for": "off", "level": "standard"})
        );
        assert_eq!(written["profiles"][0].get("colour_space"), None);
        assert_eq!(written["profiles"][1]["colour_space"], json!("display-p3"));
        let read = Profiles::parse(&text);
        assert_eq!(read.names(), ["Web & sharing", "Print"]);
        assert_eq!(read.list()[0].settings, web());
        assert_eq!(read.list()[1].settings, print);
        assert_eq!(read.read_only(), None);
        assert!(read.warnings().is_empty());
        assert_eq!(read.to_text(), text);
        assert_eq!(read.find("print"), Some(1));
        assert_eq!(read.find("Nope"), None);
    }

    #[test]
    fn an_unknown_colour_space_makes_the_profile_unreadable() {
        let profiles = Profiles::parse(
            r#"{"version":1,"profiles":[
            {"name":"Wide","colour_space":"rec2020"},
            {"name":"P3","colour_space":"display-p3"}
        ]}"#,
        );
        assert_eq!(profiles.names(), ["P3"]);
        assert_eq!(
            profiles.list()[0].settings.colour_space,
            OutputSpace::DisplayP3
        );
        assert_eq!(profiles.warnings().len(), 1);
    }

    #[test]
    fn names_are_checked() {
        let mut profiles = Profiles::default();
        profiles.add("Web & sharing", web()).expect("add");
        for (name, problem) in [
            ("  ", "Type a name"),
            ("web & SHARING", "already a profile"),
            ("a\tb", "control characters"),
            (&"x".repeat(65), "at most 64"),
        ] {
            let error = profiles.add(name, web()).expect_err(name);
            assert!(error.contains(problem), "{name}: {error}");
        }
        assert!(profiles.rename(0, "WEB & sharing").is_ok(), "its own name");
        assert_eq!(profiles.names(), ["WEB & sharing"]);
        profiles.add("Print", web()).expect("add");
        assert!(profiles.rename(1, "web & sharing").is_err());
        let removed = profiles.remove(0).expect("remove");
        assert_eq!(removed.name, "WEB & sharing");
        assert_eq!(profiles.names(), ["Print"]);
        assert!(profiles.remove(5).is_err());
    }

    #[test]
    fn unknown_keys_and_unreadable_entries_survive_a_rewrite() {
        let text = r#"{
            "version": 1,
            "note": "hand-edited",
            "profiles": [
                {"name": "Web", "template": "{YYYY}/{date}-{original}", "size": 2000,
                 "folder": "~/Pictures/Web", "watermark": "corner"},
                {"name": "Broken", "quality": 101},
                {"name": "Escapes", "template": "../{original}"},
                {"template": "{original}"},
                {"name": "web"},
                "nonsense"
            ]
        }"#;
        let mut profiles = Profiles::parse(text);
        assert_eq!(profiles.names(), ["Web"]);
        let web = &profiles.list()[0].settings;
        assert_eq!(web.template, "{YYYY}/{date}-{original}");
        assert_eq!(web.size, ExportSize::LongEdge(2000));
        assert_eq!(web.quality, ExportSettings::default().quality);
        if let Some(home) = std::env::var_os("HOME") {
            assert_eq!(
                web.folder.as_deref(),
                Some(PathBuf::from(home).join("Pictures/Web").as_path())
            );
        }
        let warnings = profiles.warnings().join("\n");
        for expected in [
            "“Broken”: its quality",
            "“Escapes”: its template cannot be used",
            "without a name",
            "“web” is in the file twice",
            "not a JSON object",
        ] {
            assert!(warnings.contains(expected), "{expected}: {warnings}");
        }
        profiles
            .add("Print", ExportSettings::default())
            .expect("add");
        let written: Value = serde_json::from_str(&profiles.to_text()).expect("JSON");
        assert_eq!(written["note"], "hand-edited");
        let entries = written["profiles"].as_array().expect("list");
        assert_eq!(entries.len(), 7, "{entries:?}");
        assert_eq!(entries[0]["watermark"], "corner");
        assert_eq!(
            entries[0]["sharpen"],
            json!({"for": "off", "level": "standard"}),
            "a profile from before #300 does not sharpen"
        );
        assert_eq!(entries[1]["name"], "Print");
        assert_eq!(entries[2]["quality"], 101);
        assert_eq!(entries[6], "nonsense");
    }

    #[test]
    fn sharpening_round_trips_with_custom_values_and_unknown_levels_or_keys() {
        let text = r#"{
            "version": 1,
            "profiles": [
                {"name": "Custom", "sharpen": {"for": "screen", "level": "custom",
                 "amount": 80, "radius": 0.8, "threshold": 3}},
                {"name": "High", "sharpen": {"for": "screen", "level": "high"}},
                {"name": "Future", "sharpen": {"for": "screen", "level": "ultra"}},
                {"name": "Print", "sharpen": {"for": "matte", "level": "low"}},
                {"name": "Wild", "sharpen": {"for": "screen", "level": "custom",
                 "amount": 400, "radius": 0.8, "threshold": 3}},
                {"name": "Masked", "sharpen": {"for": "screen", "level": "standard",
                 "mask": "edges"}}
            ]
        }"#;
        let mut profiles = Profiles::parse(text);
        assert_eq!(profiles.names(), ["Custom", "High"]);
        let custom = SharpenParams::new(80, 8, 3).expect("custom");
        assert_eq!(
            profiles.list()[0].settings.sharpening,
            OutputSharpening::screen(SharpenLevel::Custom(custom))
        );
        assert_eq!(
            profiles.list()[1].settings.sharpening,
            OutputSharpening::screen(SharpenLevel::High)
        );
        let warnings = profiles.warnings().join("\n");
        for name in ["Future", "Print", "Wild", "Masked"] {
            assert!(
                warnings.contains(&format!("“{name}”: its sharpening")),
                "{warnings}"
            );
        }

        let written = profiles.to_text();
        let reread = Profiles::parse(&written);
        let settings = |profiles: &Profiles| -> Vec<ExportSettings> {
            profiles
                .list()
                .iter()
                .map(|profile| profile.settings.clone())
                .collect()
        };
        assert_eq!(reread.names(), profiles.names());
        assert_eq!(settings(&reread), settings(&profiles));
        assert_eq!(reread.to_text(), written);
        let json: Value = serde_json::from_str(&written).expect("JSON");
        assert_eq!(
            json["profiles"][0]["sharpen"],
            json!({"for": "screen", "level": "custom", "amount": 80, "radius": 0.8,
                   "threshold": 3})
        );
        assert_eq!(
            json["profiles"][2]["sharpen"],
            json!({"for": "screen", "level": "ultra"}),
            "an unknown level is kept as it was"
        );
        assert_eq!(
            json["profiles"][5],
            json!({"name": "Masked", "sharpen": {"for": "screen", "level": "standard",
                   "mask": "edges"}}),
            "an unknown key in it too: it could change the output"
        );

        let mut high = profiles.list()[0].settings.clone();
        high.sharpening = OutputSharpening::screen(SharpenLevel::High);
        profiles.update(0, high).expect("update");
        let json: Value = serde_json::from_str(&profiles.to_text()).expect("JSON");
        assert_eq!(
            json["profiles"][0]["sharpen"],
            json!({"for": "screen", "level": "high"}),
            "Custom's values go with it"
        );
    }

    #[test]
    fn a_newer_or_unreadable_file_is_used_but_never_written() {
        let newer = Profiles::parse(
            r#"{"version": 2, "profiles": [{"name": "Web", "size": 2000, "format": "avif"}]}"#,
        );
        assert_eq!(newer.names(), ["Web"]);
        assert!(newer.read_only().expect("read-only").contains("newer"));
        let mut copy = newer.clone();
        assert!(copy.add("Print", web()).is_err());
        assert!(copy.update(0, web()).is_err());
        assert!(copy.rename(0, "Other").is_err());
        assert!(copy.remove(0).is_err());
        let folder = std::env::temp_dir().join(format!("lysarkiv-profiles-{}", std::process::id()));
        let path = Profiles::path_in(&folder);
        assert!(newer.save(&path).is_err());
        assert!(!path.exists());

        for text in [
            "{",
            "[]",
            r#"{"profiles": []}"#,
            r#"{"version": 1, "profiles": 3}"#,
        ] {
            let broken = Profiles::parse(text);
            assert!(broken.names().is_empty(), "{text}");
            assert!(broken.read_only().is_some(), "{text}");
        }

        let mut profiles = Profiles::load(&path);
        assert_eq!(profiles, Profiles::default(), "no file, no profiles");
        profiles.add("Web & sharing", web()).expect("add");
        profiles.save(&path).expect("save");
        let loaded = Profiles::load(&path);
        assert_eq!(loaded.names(), ["Web & sharing"]);
        assert_eq!(loaded.list()[0].settings, web());
        let leftovers: Vec<_> = std::fs::read_dir(&folder)
            .expect("folder")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name())
            .collect();
        assert_eq!(leftovers, [FILE_NAME]);
        std::fs::remove_dir_all(&folder).expect("cleanup");
    }
}
