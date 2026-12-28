//! Mask presets (#417): a mask's edits (Exposure, Contrast, Highlights,
//! Shadows, Temp, Tint, Saturation, Texture and Clarity) saved under a
//! name, and applied to any mask in one step. A preset holds no shape and
//! no Amount: applying one sets the mask's edits and keeps the rest, as a
//! Lightroom local adjustment preset does.
//!
//! Mask presets are app-wide like develop presets ([`crate::presets`]):
//! one JSON file each in one level of group folders in the per-user data
//! folder's `Mask Presets`, so every catalog has them. Names follow the
//! develop presets' rules (trimmed, at most
//! [`crate::presets::MAX_NAME_CHARS`], one of each name per group, case
//! aside); a file that cannot be read is listed with why and never
//! rewritten.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::presets::{
    PresetError, clean_name, file_stem_for, group_name, move_rewritten, same_file, same_name,
    unique_path,
};
use crate::{MASK_EDITS, Mask, MaskEdits, MaskShape};

/// The `format` of a mask preset file.
pub const FORMAT: &str = "lysarkiv-mask-preset";
const LEGACY_FORMAT: &str = "photo-workflow-lab-mask-preset";

/// The mask preset file format version written by this build.
///
/// - 1: the first format (#417): `name` and the mask's `edits` (each
///   omitted while 0), as a settings document stores a mask's.
pub const FORMAT_VERSION: u32 = 1;

/// The mask presets folder in the per-user data folder.
pub const MASK_PRESETS_DIR: &str = "Mask Presets";

/// The group a mask preset is saved in unless another is named.
pub const DEFAULT_GROUP: &str = "My Mask Presets";

/// A mask's edits under a name (#417).
#[derive(Clone, Debug, PartialEq)]
pub struct MaskPreset {
    name: String,
    edits: MaskEdits,
}

impl MaskPreset {
    /// A preset of `edits`, each clamped into its slider's range (a value
    /// that is not a number is 0).
    pub fn new(name: &str, edits: MaskEdits) -> Self {
        Self {
            name: clean_name(name),
            edits: sanitized(edits),
        }
    }

    /// The edits of `mask`.
    pub fn capture(name: &str, mask: &Mask) -> Self {
        Self::new(name, mask.edits)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn set_name(&mut self, name: &str) {
        self.name = clean_name(name);
    }

    pub fn edits(&self) -> MaskEdits {
        self.edits
    }

    /// Sets `mask`'s edits to the preset's, keeping its shape, Amount,
    /// inversion and visibility. Returns whether anything changed.
    pub fn apply_to(&self, mask: &mut Mask) -> bool {
        let changed = mask.edits != self.edits;
        mask.edits = self.edits;
        changed
    }

    pub fn encode(&self) -> String {
        let out = PresetOut {
            format: FORMAT,
            version: FORMAT_VERSION,
            name: &self.name,
            edits: (!self.edits.is_none()).then_some(&self.edits),
        };
        let mut text = serde_json::to_string_pretty(&out).expect("a mask preset serializes");
        text.push('\n');
        text
    }

    /// Reads a mask preset file's text. A newer format is refused.
    pub fn decode(text: &str) -> Result<Self, PresetError> {
        let value: Value = serde_json::from_str(text)
            .map_err(|error| PresetError::Malformed(error.to_string()))?;
        if !matches!(
            value.get("format").and_then(Value::as_str),
            Some(FORMAT | LEGACY_FORMAT)
        ) {
            return Err(PresetError::NotAPreset);
        }
        let version = value
            .get("version")
            .and_then(Value::as_u64)
            .ok_or_else(|| PresetError::Malformed("no version".to_owned()))?;
        if version > u64::from(FORMAT_VERSION) {
            return Err(PresetError::NewerFormat {
                found: version,
                supported: FORMAT_VERSION,
            });
        }
        let read: PresetIn = serde_json::from_value(value)
            .map_err(|error| PresetError::Malformed(error.to_string()))?;
        let preset = Self::new(&read.name, read.edits);
        if preset.name.is_empty() {
            return Err(PresetError::EmptyName);
        }
        Ok(preset)
    }
}

/// `edits` with each value in its slider's range.
fn sanitized(edits: MaskEdits) -> MaskEdits {
    let mut probe = Mask::new("", MaskShape::LINEAR);
    probe.edits = edits;
    for spec in MASK_EDITS {
        let value = spec.clamp(spec.get(&probe)).unwrap_or(0.0);
        spec.store(&mut probe, value);
    }
    probe.edits
}

#[derive(Serialize)]
struct PresetOut<'a> {
    format: &'static str,
    version: u32,
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    edits: Option<&'a MaskEdits>,
}

#[derive(Deserialize)]
struct PresetIn {
    name: String,
    #[serde(default)]
    edits: MaskEdits,
}

/// A mask preset file in the folder.
#[derive(Clone, Debug)]
pub struct MaskPresetEntry {
    /// Its group folder's name; empty for a file directly in the folder.
    pub group: String,
    pub path: PathBuf,
    /// The preset's name, or its file's stem when it cannot be read.
    pub name: String,
    /// The preset, or why it cannot be read.
    pub preset: Result<MaskPreset, String>,
}

/// A group folder and its presets, sorted by name.
#[derive(Clone, Debug)]
pub struct MaskPresetFolder {
    pub group: String,
    pub presets: Vec<MaskPresetEntry>,
}

/// The per-user mask presets folder (#417). The app passes its own
/// folder; tests and scripts pass a temporary one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaskPresetStore {
    dir: PathBuf,
}

impl MaskPresetStore {
    /// The folder in the per-user data folder `root`: `root/Mask Presets`.
    pub fn in_dir(root: &Path) -> Self {
        Self::new(root.join(MASK_PRESETS_DIR))
    }

    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Every mask preset, read again: the folder's own files (group "")
    /// then each group folder, groups and presets sorted by name.
    pub fn list(&self) -> Vec<MaskPresetFolder> {
        let mut root = MaskPresetFolder {
            group: String::new(),
            presets: Vec::new(),
        };
        let mut groups = Vec::new();
        for item in fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let path = item.path();
            let Some(name) = item.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            if path.is_dir() {
                groups.push(MaskPresetFolder {
                    presets: read_group(&path, &name),
                    group: name,
                });
            } else if is_preset_file(&path) {
                root.presets.push(read_entry(&path, ""));
            }
        }
        let mut folders = Vec::new();
        if !root.presets.is_empty() {
            sort_entries(&mut root.presets);
            folders.push(root);
        }
        groups.retain(|folder| !folder.presets.is_empty());
        groups.sort_by_key(|folder| folder.group.to_lowercase());
        folders.extend(groups);
        folders
    }

    /// The preset named `name` (in `group`, when given; else in whichever
    /// group has the only one).
    pub fn find(&self, name: &str, group: Option<&str>) -> Result<MaskPresetEntry, PresetError> {
        let matches: Vec<MaskPresetEntry> = self
            .list()
            .into_iter()
            .filter(|folder| group.is_none_or(|group| same_name(&folder.group, &group_name(group))))
            .flat_map(|folder| folder.presets)
            .filter(|entry| same_name(&entry.name, name))
            .collect();
        match matches.len() {
            0 => Err(PresetError::NotFound(name.to_owned())),
            1 => Ok(matches.into_iter().next().expect("one")),
            _ => Err(PresetError::Ambiguous(name.to_owned())),
        }
    }

    /// Saves `preset` in `group` (created if needed; "" for the folder
    /// itself), atomically. One of the same name in the group is replaced
    /// only with `replace`. Returns its file.
    pub fn save(
        &self,
        group: &str,
        preset: &MaskPreset,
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
            Some(entry) => entry.path,
            None => unique_path(&dir, &file_stem_for(preset.name()), None),
        };
        write(&path, &preset.encode())?;
        Ok(path)
    }

    /// Renames `entry` to `name` and moves it to `group` (when given) as
    /// one atomic write; the old file goes once the new one is written.
    pub fn rename(
        &self,
        entry: &MaskPresetEntry,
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
        let path = unique_path(&dir, &file_stem_for(preset.name()), Some(&entry.path));
        move_rewritten(&entry.path, &path, preset.encode().as_bytes())?;
        if path.parent() != entry.path.parent() {
            remove_if_empty(entry.path.parent(), &self.dir);
        }
        Ok(path)
    }

    /// Deletes `entry`'s file (readable or not), and its group folder when
    /// that leaves it empty.
    pub fn delete(&self, entry: &MaskPresetEntry) -> Result<(), PresetError> {
        fs::remove_file(&entry.path)?;
        remove_if_empty(entry.path.parent(), &self.dir);
        Ok(())
    }

    /// `name`, or "`name` N" for the first N from 2 not yet in `group`.
    pub fn unique_name(&self, group: &str, name: &str) -> String {
        let taken: Vec<String> = read_group(&self.group_dir(group), group)
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        let name = clean_name(name);
        let mut candidate = name.clone();
        let mut count = 1;
        while taken.iter().any(|taken| same_name(taken, &candidate)) {
            count += 1;
            candidate = format!("{name} {count}");
        }
        candidate
    }

    fn group_dir(&self, group: &str) -> PathBuf {
        let group = group_name(group);
        if group.is_empty() {
            self.dir.clone()
        } else {
            self.dir.join(group)
        }
    }
}

fn write(path: &Path, text: &str) -> std::io::Result<()> {
    crate::files::write_atomically(path, text.as_bytes(), crate::files::Flush::Durable)
}

/// Removes a group folder left empty (never the store's own folder).
fn remove_if_empty(dir: Option<&Path>, store: &Path) {
    if let Some(dir) = dir.filter(|dir| *dir != store) {
        let _ = fs::remove_dir(dir);
    }
}

fn is_preset_file(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
}

fn read_group(dir: &Path, group: &str) -> Vec<MaskPresetEntry> {
    let mut entries: Vec<MaskPresetEntry> = fs::read_dir(dir)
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

fn read_entry(path: &Path, group: &str) -> MaskPresetEntry {
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let loaded = fs::read_to_string(path)
        .map_err(PresetError::from)
        .and_then(|text| MaskPreset::decode(&text));
    let (name, preset) = match loaded {
        Ok(preset) => (preset.name().to_owned(), Ok(preset)),
        Err(error) => (stem, Err(error.to_string())),
    };
    MaskPresetEntry {
        group: group.to_owned(),
        path: path.to_path_buf(),
        name,
        preset,
    }
}

fn sort_entries(entries: &mut [MaskPresetEntry]) {
    entries.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(name: &str) -> (PathBuf, MaskPresetStore) {
        let dir = std::env::temp_dir().join(format!(
            "lysarkiv417-mask-presets-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        (dir.clone(), MaskPresetStore::in_dir(&dir))
    }

    fn burn() -> MaskPreset {
        MaskPreset::new(
            "Burn",
            MaskEdits {
                exposure: -0.32,
                highlights: -20.0,
                ..MaskEdits::default()
            },
        )
    }

    #[test]
    fn a_preset_round_trips_and_is_clamped() {
        let preset = burn();
        let text = preset.encode();
        assert!(text.contains("\"format\": \"lysarkiv-mask-preset\""));
        assert!(
            !text.contains("contrast"),
            "zero edits are left out: {text}"
        );
        assert_eq!(MaskPreset::decode(&text).expect("decode"), preset);
        let legacy = text.replace("lysarkiv-mask-preset", "photo-workflow-lab-mask-preset");
        assert_eq!(MaskPreset::decode(&legacy).expect("old format"), preset);

        let wild = MaskPreset::new(
            "  Wild  ",
            MaskEdits {
                exposure: 9.0,
                clarity: -400.0,
                tint: f32::NAN,
                ..MaskEdits::default()
            },
        );
        assert_eq!(wild.name(), "Wild");
        assert_eq!(wild.edits().exposure, 4.0);
        assert_eq!(wild.edits().clarity, -100.0);
        assert_eq!(wild.edits().tint, 0.0);

        let newer = text.replace("\"version\": 1", "\"version\": 2");
        assert!(matches!(
            MaskPreset::decode(&newer),
            Err(PresetError::NewerFormat { found: 2, .. })
        ));
        assert!(matches!(
            MaskPreset::decode("{\"format\": \"lysarkiv-preset\"}"),
            Err(PresetError::NotAPreset)
        ));
    }

    #[test]
    fn applying_sets_the_edits_and_keeps_the_shape_and_amount() {
        let mut mask = Mask::new("Sky", MaskShape::RADIAL);
        mask.amount = 60.0;
        mask.invert = true;
        mask.edits.saturation = 30.0;
        assert!(burn().apply_to(&mut mask));
        assert_eq!(mask.edits, burn().edits());
        assert_eq!((mask.amount, mask.invert), (60.0, true));
        assert_eq!(mask.shape, MaskShape::RADIAL);
        assert!(!burn().apply_to(&mut mask), "the same edits change nothing");
    }

    #[test]
    fn presets_are_saved_renamed_moved_and_deleted_in_groups() {
        let (dir, store) = store("store");
        assert!(store.list().is_empty(), "a missing folder has none");
        store.save(DEFAULT_GROUP, &burn(), false).expect("save");
        assert!(matches!(
            store.save(DEFAULT_GROUP, &burn(), false),
            Err(PresetError::Exists { .. })
        ));
        store
            .save(
                "VSCO",
                &MaskPreset::new(
                    "Dodge",
                    MaskEdits {
                        exposure: 0.3,
                        ..MaskEdits::default()
                    },
                ),
                false,
            )
            .expect("save");
        let listed = store.list();
        let groups: Vec<_> = listed.iter().map(|folder| folder.group.as_str()).collect();
        assert_eq!(groups, [DEFAULT_GROUP, "VSCO"]);
        assert_eq!(store.unique_name(DEFAULT_GROUP, "burn"), "burn 2");

        let entry = store.find("burn", None).expect("found without case");
        store
            .rename(&entry, "Burn Soft", Some("VSCO"))
            .expect("rename");
        let moved = store.find("Burn Soft", Some("VSCO")).expect("moved");
        assert_eq!(
            moved.preset.as_ref().expect("readable").edits(),
            burn().edits()
        );
        assert!(
            !dir.join(MASK_PRESETS_DIR).join(DEFAULT_GROUP).exists(),
            "the empty group goes"
        );
        assert!(matches!(
            store.rename(&moved, "Dodge", None),
            Err(PresetError::Exists { .. })
        ));

        // A broken file is listed with why and cannot be renamed.
        fs::write(dir.join(MASK_PRESETS_DIR).join("VSCO/Broken.json"), "{").expect("write");
        let broken = store.find("Broken", Some("VSCO")).expect("listed");
        assert!(broken.preset.is_err());
        assert!(matches!(
            store.rename(&broken, "Fixed", None),
            Err(PresetError::Unreadable(_))
        ));
        store.delete(&broken).expect("delete");
        store.delete(&moved).expect("delete");
        assert_eq!(store.list().len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    /// "Café" in NFD and in NFC is one name (and one file on APFS): a save
    /// or rename to the other spelling is refused, never written over it.
    #[test]
    fn a_name_differing_only_in_unicode_form_is_the_same_name() {
        let (dir, store) = store("nfd");
        let nfd = "Cafe\u{301}";
        let nfc = "Caf\u{e9}";
        let first = store
            .save(DEFAULT_GROUP, &MaskPreset::new(nfd, burn().edits()), false)
            .expect("first");
        assert!(matches!(
            store.save(
                DEFAULT_GROUP,
                &MaskPreset::new(nfc, MaskEdits::default()),
                false
            ),
            Err(PresetError::Exists { .. })
        ));
        assert_eq!(store.find(nfc, None).expect("either spelling").path, first);
        store
            .save(
                DEFAULT_GROUP,
                &MaskPreset::new("Other", MaskEdits::default()),
                false,
            )
            .expect("other");
        let entry = store.find("Other", None).expect("found");
        assert!(matches!(
            store.rename(&entry, nfc, None),
            Err(PresetError::Exists { .. })
        ));
        let read =
            MaskPreset::decode(&fs::read_to_string(&first).expect("kept")).expect("readable");
        assert_eq!((read.name(), read.edits()), (nfd, burn().edits()));
        assert_eq!(store.unique_name(DEFAULT_GROUP, nfc), format!("{nfc} 2"));
        let count: usize = store.list().iter().map(|folder| folder.presets.len()).sum();
        assert_eq!(count, 2);
        let _ = fs::remove_dir_all(&dir);
    }

    /// On a case-insensitive disk "dodge" and "Dodge" are one file; a
    /// rename that only changes case must keep it.
    #[test]
    fn a_case_only_rename_keeps_the_preset() {
        let (dir, store) = store("case-rename");
        let dodge = MaskPreset::new("dodge", burn().edits());
        store.save("vsco", &dodge, false).expect("save");
        let entry = store.find("dodge", Some("vsco")).expect("found");
        let path = store.rename(&entry, "Dodge", None).expect("rename");
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("Dodge.json")
        );
        let entry = store.find("Dodge", Some("vsco")).expect("kept");
        assert_eq!(entry.name, "Dodge");
        assert_eq!(
            entry.preset.as_ref().expect("readable").edits(),
            burn().edits()
        );
        store
            .rename(&entry, "Dodge", Some("VSCO"))
            .expect("regroup");
        let names: Vec<String> = store
            .list()
            .into_iter()
            .flat_map(|folder| folder.presets)
            .map(|entry| entry.name)
            .collect();
        assert_eq!(names, ["Dodge"]);
        let _ = fs::remove_dir_all(&dir);
    }
}
