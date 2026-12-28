//! "Import from Lightroom / Camera Raw…" (#368): finds the looks a person
//! made or bought for Lightroom or Camera Raw (camera profiles, develop
//! presets and curves) in Adobe's usual user folders or a folder they
//! choose, such as a backup, and brings them into the app's own stores so
//! they work without Lightroom or Camera Raw. Local adjustment presets
//! become mask presets (#417).
//!
//! [`scan`] sorts every file by what is inside it, not by its extension,
//! and writes nothing; [`import`] copies what the review ticked. A second
//! run finds everything already there and imports nothing.
//!
//! | Kind | Recognised by | Done |
//! |---|---|---|
//! | Camera profile | a `.dcp` file that parses | copied into the profile store, by camera |
//! | Develop preset | a Develop `.lrtemplate`, an `.xmp` of develop settings | through the preset import |
//! | Curves | an `.xmp` that sets only tone curves | a curves-only preset in "Curves" |
//! | Adobe profile format | an `.xmp` marked Profile or Look, or with colour tables | skipped |
//! | Adobe's own profile | copyright Adobe, or inside an app bundle | skipped |
//! | Local adjustment preset | a `LocalizedAdjustmentPreset` template | a mask preset, by its folder (#417) |
//! | Anything else | | skipped, with why |

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use camera_profiles::{KnownFiles, ProfileStore, is_adobe_own};
use develop_settings::Section;
use develop_settings::mask_presets::{MaskPreset, MaskPresetStore};
use develop_settings::presets::{PresetError, PresetStore, file_stem_for, same_name};

use crate::local::{LocalPreset, read_local_preset};

use crate::plan::{
    Existing, Format, MAX_FILE_BYTES, MAX_FILES, MAX_FOLDER_DEPTH, Plan, Written, apply_with,
    plan_found, to_write,
};
use crate::profiles::ProfileReview;

/// The group curves go into.
pub const CURVES_GROUP: &str = "Curves";

/// The mask preset group of a local adjustment preset straight in
/// Lightroom's own folder or the folder scanned (not in a pack's folder).
pub const LOCAL_GROUP: &str = "Lightroom";

/// Lightroom's folder of local adjustment presets.
const LOCAL_FOLDER: &str = "Local Adjustment Presets";

/// The app's stores a migration reads and fills.
#[derive(Clone, Debug)]
pub struct Stores {
    pub presets: PresetStore,
    pub profiles: ProfileStore,
    pub masks: MaskPresetStore,
}

/// What a file is, by its content.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Profile,
    Preset,
    Curves,
    AdobeProfileFormat,
    AdobeOwn,
    LocalAdjustment,
    Other,
}

impl Kind {
    pub const ALL: [Self; 7] = [
        Self::Profile,
        Self::Preset,
        Self::Curves,
        Self::AdobeProfileFormat,
        Self::AdobeOwn,
        Self::LocalAdjustment,
        Self::Other,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Profile => "profiles",
            Self::Preset => "presets",
            Self::Curves => "curves",
            Self::AdobeProfileFormat => "adobe_profile_format",
            Self::AdobeOwn => "adobe_own",
            Self::LocalAdjustment => "local_adjustments",
            Self::Other => "other",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.id() == id)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Profile => "Camera profiles",
            Self::Preset => "Develop presets",
            Self::Curves => "Curves",
            Self::AdobeProfileFormat => "Adobe .xmp profiles and Looks",
            Self::AdobeOwn => "Adobe's own profiles",
            Self::LocalAdjustment => "Local adjustment presets",
            Self::Other => "Other files",
        }
    }

    /// Whether the kind can be imported (the others are only listed).
    pub const fn importable(self) -> bool {
        matches!(
            self,
            Self::Profile | Self::Preset | Self::Curves | Self::LocalAdjustment
        )
    }

    /// Why a kind that is not imported is skipped.
    pub const fn skip_reason(self) -> &'static str {
        match self {
            Self::AdobeProfileFormat => "Adobe profile format: not supported",
            Self::AdobeOwn => "Adobe's own profile: not copied",
            _ => "",
        }
    }
}

/// One file found.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub path: PathBuf,
    pub kind: Kind,
    /// For a profile: "Name (Camera)"; for a skipped file: why.
    pub detail: String,
    /// Already in the app's stores, so importing it does nothing.
    pub already: bool,
}

/// A local adjustment preset the scan planned as a mask preset.
#[derive(Clone, Debug, PartialEq)]
pub struct PlannedMask {
    pub source: PathBuf,
    /// The group it is saved in; its name is `read.preset`'s, numbered
    /// when another preset of that name is in the group.
    pub group: String,
    pub read: LocalPreset,
    /// The group has it already, by name and edits.
    pub already: bool,
}

/// The scan: every file found, by kind, and the presets', curves' and
/// mask presets' import plans.
#[derive(Clone, Debug, Default)]
pub struct Scan {
    pub sources: Vec<PathBuf>,
    pub found: Vec<Found>,
    pub presets: Plan,
    pub curves: Plan,
    pub masks: Vec<PlannedMask>,
    /// A limit stopped the walk.
    pub truncated: bool,
    /// The profile store's files by hash, read once for the whole scan
    /// and reused by [`import`].
    pub known: KnownFiles,
}

impl Scan {
    /// How many files of `kind`, and how many of them are new.
    pub fn count(&self, kind: Kind) -> (usize, usize) {
        let of_kind = self.found.iter().filter(|found| found.kind == kind);
        let total = of_kind.clone().count();
        let new = match kind {
            Kind::Preset => self.presets.to_import(),
            Kind::Curves => self.curves.to_import(),
            _ => of_kind.filter(|found| !found.already).count(),
        };
        (total, new)
    }

    pub fn regroup_presets(&mut self, existing: &Existing, profiles: &ProfileReview) {
        self.presets.regroup_reviewed(existing, None, profiles);
        self.update_already();
    }

    fn update_already(&mut self) {
        let presets: HashMap<_, _> = self
            .presets
            .items
            .iter()
            .chain(&self.curves.items)
            .map(|item| {
                (
                    &item.source,
                    matches!(item.action, crate::Action::AlreadyImported),
                )
            })
            .collect();
        let masks: HashMap<_, _> = self
            .masks
            .iter()
            .map(|item| (&item.source, item.already))
            .collect();
        for found in &mut self.found {
            let already = match found.kind {
                Kind::Preset | Kind::Curves => presets.get(&found.path),
                Kind::LocalAdjustment => masks.get(&found.path),
                _ => continue,
            };
            found.already = already.copied().unwrap_or(false);
        }
    }

    /// Whether there is anything new to import.
    pub fn has_new(&self) -> bool {
        Kind::ALL
            .into_iter()
            .filter(|kind| kind.importable())
            .any(|kind| self.count(kind).1 > 0)
    }

    /// What the new mask presets lose: each adjustment Lysarkiv's masks lack,
    /// with how many presets set it ("Dehaze (3), Sharpness"), or "".
    pub fn masks_not_carried(&self) -> String {
        let mut counts: Vec<(String, usize)> = Vec::new();
        for planned in self.masks.iter().filter(|planned| !planned.already) {
            for name in &planned.read.missing {
                match counts.iter_mut().find(|(known, _)| known == name) {
                    Some((_, count)) => *count += 1,
                    None => counts.push((name.clone(), 1)),
                }
            }
        }
        counts.sort();
        counts
            .into_iter()
            .map(|(name, count)| format!("{name} ({count})"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Adobe's usual user folders for profiles, presets and curves (macOS),
/// those that exist under `home`.
pub fn default_sources(home: &Path) -> Vec<PathBuf> {
    [
        "Library/Application Support/Adobe/CameraRaw/CameraProfiles",
        "Library/Application Support/Adobe/CameraRaw/Settings",
        "Library/Application Support/Adobe/CameraRaw/Curves",
        "Library/Application Support/Adobe/Lightroom/Develop Presets",
        "Library/Application Support/Adobe/Lightroom/Local Adjustment Presets",
    ]
    .into_iter()
    .map(|path| home.join(path))
    .filter(|path| path.is_dir())
    .collect()
}

fn walk(dir: &Path, depth: usize, files: &mut Vec<PathBuf>, truncated: &mut bool) {
    if dir.is_file() {
        files.push(dir.to_path_buf());
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if depth < MAX_FOLDER_DEPTH {
                walk(&entry.path(), depth + 1, files, truncated);
            } else {
                *truncated = true;
            }
        } else if kind.is_file() {
            if files.len() >= MAX_FILES {
                *truncated = true;
                return;
            }
            files.push(entry.path());
        }
    }
}

/// Whether an `.xmp`'s text marks it as Adobe's profile or Look format, or
/// holds colour tables.
fn adobe_profile_format(text: &str) -> bool {
    let marked = |kind: &str| {
        text.contains(&format!("crs:PresetType=\"{kind}\""))
            || text.contains(&format!("<crs:PresetType>{kind}</crs:PresetType>"))
    };
    marked("Profile")
        || marked("Look")
        || text.contains("crs:RGBTable")
        || text.contains("crs:Table_")
        || text.contains("crs:LookTable")
}

/// Sorts one file by its content; a local adjustment preset comes back
/// read.
fn classify(
    path: &Path,
    profiles: &ProfileStore,
    known: &mut KnownFiles,
) -> (Kind, String, bool, Option<LocalPreset>) {
    let (kind, detail, already) = classify_file(path, profiles, known);
    if kind != Kind::LocalAdjustment {
        return (kind, detail, already, None);
    }
    let fallback = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let read = fs::read(path)
        .map_err(|error| error.to_string())
        .and_then(|bytes| read_local_preset(&String::from_utf8_lossy(&bytes), &fallback));
    match read {
        Ok(read) => {
            let note = read.note();
            let detail = if note.is_empty() {
                read.preset.name().to_owned()
            } else {
                format!("{} ({note})", read.preset.name())
            };
            (kind, detail, false, Some(read))
        }
        Err(why) => (Kind::Other, why, false, None),
    }
}

/// [`classify`] by kind alone.
fn classify_file(
    path: &Path,
    profiles: &ProfileStore,
    known: &mut KnownFiles,
) -> (Kind, String, bool) {
    let other = |why: &str| (Kind::Other, why.to_owned(), false);
    let is_dcp = camera_profiles::store::is_dcp_path(path);
    if is_dcp {
        return match camera_profiles::read_header(path) {
            Ok(header) if is_adobe_own(path, &header) => (
                Kind::AdobeOwn,
                Kind::AdobeOwn.skip_reason().to_owned(),
                false,
            ),
            Ok(header) => {
                let already = fs::read(path).is_ok_and(|bytes| {
                    profiles.holds(
                        known,
                        &header.camera_model,
                        &camera_profiles::hash_of(&bytes),
                    )
                });
                let name = if header.name.is_empty() {
                    path.file_stem()
                        .map(|stem| stem.to_string_lossy().into_owned())
                        .unwrap_or_default()
                } else {
                    header.name
                };
                (
                    Kind::Profile,
                    format!("{name} ({})", header.camera_model),
                    already,
                )
            }
            Err(error) => other(&format!("not a readable camera profile: {error}")),
        };
    }
    let Ok(size) = fs::metadata(path).map(|metadata| metadata.len()) else {
        return other("cannot be read");
    };
    if size > MAX_FILE_BYTES {
        return other("too large for a preset");
    }
    let Ok(bytes) = fs::read(path) else {
        return other("cannot be read");
    };
    match Format::sniff(&bytes) {
        Some(Format::Xmp) => {
            let text = String::from_utf8_lossy(&bytes);
            if adobe_profile_format(&text) {
                return (
                    Kind::AdobeProfileFormat,
                    Kind::AdobeProfileFormat.skip_reason().to_owned(),
                    false,
                );
            }
            match crate::read_xmp_preset(&bytes) {
                Ok(settings) => preset_kind(path, &settings),
                Err(error) => other(&error.to_string()),
            }
        }
        Some(Format::Lrtemplate) => match crate::read_file(path) {
            Ok(settings) => preset_kind(path, &settings),
            Err(why) if why.contains(crate::local::LOCAL_TYPE) => {
                (Kind::LocalAdjustment, String::new(), false)
            }
            Err(why) => other(&why),
        },
        Some(Format::Lysarkiv) => other("not a Lightroom or Camera Raw file"),
        None => other("not a profile or preset"),
    }
}

/// A develop preset, or curves when it sets only the tone curve.
fn preset_kind(path: &Path, settings: &crate::LightroomSettings) -> (Kind, String, bool) {
    let conversion = crate::convert("Preset", settings);
    if conversion.is_empty() {
        return (
            Kind::Other,
            "carries nothing Lysarkiv has".to_owned(),
            false,
        );
    }
    let curves_only = conversion.preset.parts() == [Section::ToneCurve];
    let name = conversion.preset.name().to_owned();
    let name = if name.is_empty() {
        path.file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default()
    } else {
        name
    };
    let kind = if curves_only {
        Kind::Curves
    } else {
        Kind::Preset
    };
    (kind, name, false)
}

/// The dry run: sorts every file under `sources` and plans the presets',
/// curves' and mask presets' import against the stores. Nothing is
/// written.
pub fn scan(sources: &[PathBuf], stores: &Stores) -> Scan {
    scan_with(sources, stores, &mut |_, _| true)
}

/// [`scan`], calling `progress(done, total)` as it sorts the files; the
/// scan stops early (and is incomplete) when it returns false.
pub fn scan_with(
    sources: &[PathBuf],
    stores: &Stores,
    progress: &mut dyn FnMut(usize, usize) -> bool,
) -> Scan {
    scan_review(sources, stores, &Existing::read(&stores.presets), progress)
}

/// Scans against presets already read, for callers that will regroup the review.
pub fn scan_review(
    sources: &[PathBuf],
    stores: &Stores,
    existing: &Existing,
    progress: &mut dyn FnMut(usize, usize) -> bool,
) -> Scan {
    let mut files = Vec::new();
    let mut truncated = false;
    for source in sources {
        walk(source, 0, &mut files, &mut truncated);
    }
    let mut result = Scan {
        sources: sources.to_vec(),
        truncated,
        ..Scan::default()
    };
    let total = files.len();
    for (done, path) in files.into_iter().enumerate() {
        if !progress(done, total) {
            break;
        }
        let (kind, detail, already, local) = classify(&path, &stores.profiles, &mut result.known);
        match kind {
            Kind::Preset | Kind::Curves => {
                let target = if kind == Kind::Curves {
                    &mut result.curves
                } else {
                    &mut result.presets
                };
                let planned = plan_found(
                    &path,
                    vec![path.clone()],
                    false,
                    &Existing::default(),
                    None,
                    &mut |_, _| true,
                );
                target.items.extend(planned.items);
            }
            _ => {}
        }
        if let Some(read) = local {
            result.masks.push(PlannedMask {
                group: local_group(&path, sources),
                source: path.clone(),
                read,
                already: false,
            });
        }
        result.found.push(Found {
            path,
            kind,
            detail,
            already,
        });
    }
    result.presets.regroup_with(existing, None);
    result.curves.regroup_with(existing, Some(CURVES_GROUP));
    settle_masks(&mut result.masks, &stores.masks);
    result.update_already();
    result
}

/// A local adjustment preset's group: its pack's folder, or
/// [`LOCAL_GROUP`] straight in Lightroom's own folder or in a scanned
/// folder (never that folder's name).
fn local_group(path: &Path, sources: &[PathBuf]) -> String {
    // A file straight in a chosen folder ("Backup", "Downloads") is not
    // in a group of that name; one in a folder inside it is.
    let parent = path.parent();
    let inside = |source: &PathBuf| {
        parent.is_some_and(|parent| parent != source.as_path() && parent.starts_with(source))
    };
    if !sources.iter().any(inside) {
        return LOCAL_GROUP.to_owned();
    }
    parent
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .map(str::trim)
        .filter(|name| !name.is_empty() && !same_name(name, LOCAL_FOLDER))
        .map_or_else(|| LOCAL_GROUP.to_owned(), str::to_owned)
}

/// Names each planned mask preset as it will be saved: one with the same
/// name and edits already in its group (or planned before it) is
/// already there; another of that name numbers it on ("Burn 2").
fn settle_masks(masks: &mut [PlannedMask], store: &MaskPresetStore) {
    let mut taken: Vec<(String, MaskPreset)> = store
        .list()
        .into_iter()
        .flat_map(|folder| {
            let group = file_stem_for(&folder.group);
            folder
                .presets
                .into_iter()
                .filter_map(move |entry| Some((group.clone(), entry.preset.ok()?)))
        })
        .collect();
    for planned in masks {
        let group = file_stem_for(&planned.group);
        let own = planned.read.preset.name().to_owned();
        let mut count = 1;
        loop {
            let mut candidate = planned.read.preset.clone();
            if count > 1 {
                candidate.set_name(&format!("{own} {count}"));
            }
            let same = taken.iter().find(|(known_group, known)| {
                same_name(known_group, &group) && same_name(known.name(), candidate.name())
            });
            match same {
                None => {
                    planned.read.preset = candidate.clone();
                    taken.push((group.clone(), candidate));
                    break;
                }
                Some((_, known)) if known.edits() == candidate.edits() => {
                    planned.read.preset = candidate;
                    planned.already = true;
                    break;
                }
                Some(_) => count += 1,
            }
        }
    }
}

/// Which kinds the review ticked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub profiles: bool,
    pub presets: bool,
    pub curves: bool,
    pub masks: bool,
}

impl Selection {
    /// Whether `kind` is ticked.
    pub const fn ticks(self, kind: Kind) -> bool {
        match kind {
            Kind::Profile => self.profiles,
            Kind::Preset => self.presets,
            Kind::Curves => self.curves,
            Kind::LocalAdjustment => self.masks,
            _ => false,
        }
    }

    /// Ticks or unticks `kind`; false for a kind that is not imported.
    pub fn set(&mut self, kind: Kind, on: bool) -> bool {
        match kind {
            Kind::Profile => self.profiles = on,
            Kind::Preset => self.presets = on,
            Kind::Curves => self.curves = on,
            Kind::LocalAdjustment => self.masks = on,
            _ => return false,
        }
        true
    }
}

impl Default for Selection {
    fn default() -> Self {
        Self {
            profiles: true,
            presets: true,
            curves: true,
            masks: true,
        }
    }
}

/// A mask preset an import wrote.
#[derive(Clone, Debug, PartialEq)]
pub struct WrittenMask {
    pub group: String,
    pub name: String,
    pub path: PathBuf,
}

/// What an import did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Imported {
    pub profiles: usize,
    pub presets: Vec<Written>,
    pub curves: Vec<Written>,
    pub masks: Vec<WrittenMask>,
    /// Files that failed, and why.
    pub failed: Vec<(PathBuf, String)>,
    /// Cancel stopped it before the rest.
    pub stopped: bool,
}

impl Imported {
    pub fn summary(&self) -> String {
        let mut parts = vec![
            counted(self.profiles, "profile", "profiles"),
            counted(self.presets.len(), "preset", "presets"),
            counted(self.curves.len(), "curve", "curves"),
            counted(self.masks.len(), "mask preset", "mask presets"),
        ];
        parts.retain(|part| !part.starts_with("0 "));
        let mut text = if parts.is_empty() {
            "Nothing new to import".to_owned()
        } else {
            format!("Imported {}", parts.join(", "))
        };
        if self.stopped {
            text.push_str("; stopped before the rest");
        }
        if !self.failed.is_empty() {
            text.push_str(&format!("; {} failed", self.failed.len()));
        }
        text
    }
}

fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// Copies what `selection` ticks of `scan` into the stores. Profiles
/// already in the store and presets already imported are skipped.
pub fn import(scan: &Scan, selection: Selection, stores: &Stores) -> Imported {
    import_with(scan, selection, stores, &mut |_, _| true)
}

/// [`import`], calling `progress(done, total)` before each profile,
/// preset, curve and mask preset it copies; when that returns false it
/// stops there, writing nothing more, and says so
/// ([`Imported::stopped`]).
pub fn import_with(
    scan: &Scan,
    selection: Selection,
    stores: &Stores,
    progress: &mut dyn FnMut(usize, usize) -> bool,
) -> Imported {
    let mut imported = Imported::default();
    let new_profiles: Vec<_> = scan
        .found
        .iter()
        .filter(|found| selection.profiles && found.kind == Kind::Profile && !found.already)
        .collect();
    let new_masks: Vec<_> = scan
        .masks
        .iter()
        .filter(|planned| selection.masks && !planned.already)
        .collect();
    let plans = [
        (selection.presets, &scan.presets),
        (selection.curves, &scan.curves),
    ];
    let total = new_profiles.len()
        + plans
            .iter()
            .filter(|(on, _)| *on)
            .map(|(_, plan)| to_write(plan))
            .sum::<usize>()
        + new_masks.len();
    let mut done = 0;
    let mut go_on = || {
        let more = progress(done, total);
        done += 1;
        more
    };
    let mut known = scan.known.clone();
    for found in new_profiles {
        if !go_on() {
            imported.stopped = true;
            return imported;
        }
        match stores.profiles.import_with(&found.path, &mut known) {
            Ok(done) => imported.profiles += usize::from(done.added),
            Err(error) => imported
                .failed
                .push((found.path.clone(), error.to_string())),
        }
    }
    for (index, (on, plan)) in plans.into_iter().enumerate() {
        if !on {
            continue;
        }
        let (written, error) = apply_with(plan, &stores.presets, &mut || {
            let more = go_on();
            imported.stopped |= !more;
            more
        });
        if index == 0 {
            imported.presets.extend(written);
        } else {
            imported.curves.extend(written);
        }
        if let Some(error) = error {
            imported.failed.push((PathBuf::new(), error));
        }
        if imported.stopped {
            return imported;
        }
    }
    for planned in new_masks {
        if !go_on() {
            imported.stopped = true;
            return imported;
        }
        match save_mask(&stores.masks, planned) {
            Ok(written) => imported.masks.push(written),
            Err(error) => imported
                .failed
                .push((planned.source.clone(), error.to_string())),
        }
    }
    imported
}

/// Saves a planned mask preset, numbering it on when its name was taken
/// since the scan.
fn save_mask(store: &MaskPresetStore, planned: &PlannedMask) -> Result<WrittenMask, PresetError> {
    let mut preset = planned.read.preset.clone();
    let own = preset.name().to_owned();
    let mut count = 1;
    loop {
        match store.save(&planned.group, &preset, false) {
            Err(PresetError::Exists { .. }) if count < 1_000 => {
                count += 1;
                preset.set_name(&format!("{own} {count}"));
            }
            saved => {
                return saved.map(|path| WrittenMask {
                    group: planned.group.clone(),
                    name: preset.name().to_owned(),
                    path,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use develop_settings::luts::LutStore;

    fn stores(user: &Path) -> Stores {
        Stores {
            presets: PresetStore::new(user.join("Presets"), LutStore::in_dir(user)),
            profiles: ProfileStore::in_dir(user),
            masks: MaskPresetStore::in_dir(user),
        }
    }

    fn workspace(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("lysarkiv368-migrate-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        dir
    }

    fn write(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(path, bytes).expect("write");
    }

    fn template(kind: &str, settings: &str) -> String {
        format!(
            "s = {{ title = \"Synthetic {kind}\", type = \"{kind}\", value = {{ settings = {{ {settings} }} }} }}"
        )
    }

    const CURVE_XMP: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:PresetType="Normal">
  <crs:Name><rdf:Alt><rdf:li xml:lang="x-default">Synthetic S Curve</rdf:li></rdf:Alt></crs:Name>
  <crs:ToneCurvePV2012><rdf:Seq><rdf:li>0, 0</rdf:li><rdf:li>64, 50</rdf:li><rdf:li>192, 205</rdf:li><rdf:li>255, 255</rdf:li></rdf:Seq></crs:ToneCurvePV2012>
 </rdf:Description></rdf:RDF></x:xmpmeta>"#;

    const LOOK_XMP: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:PresetType="Look" crs:Exposure2012="+0.10"/>
 </rdf:RDF></x:xmpmeta>"#;

    /// A made-up backup like a film pack's: profiles for three cameras, a
    /// preset naming one, a curve, Adobe's own profile, an `.xmp` Look, a
    /// local adjustment preset and an index file.
    fn backup(dir: &Path) -> PathBuf {
        let root = dir.join("Backup");
        for (camera, file) in [
            ("Fujifilm X-T5", "Fuji/Synthetic Film - F.dcp"),
            ("Canon EOS R5", "Canon/Synthetic Film - C.dcp"),
            ("Nikon Z 6", "Nikon/Synthetic Film - N.dcp"),
        ] {
            write(
                &root.join("Profiles").join(file),
                &camera_profiles::write(&camera_profiles::synthetic_parts(
                    "Synthetic Film",
                    camera,
                    1.0,
                )),
            );
        }
        let mut adobe = camera_profiles::synthetic_parts("Adobe Standard", "Nikon Z 6", 1.0);
        adobe.copyright = Some("Copyright Adobe Systems".to_owned());
        write(
            &root.join("Profiles/Adobe Standard.dcp"),
            &camera_profiles::write(&adobe),
        );
        write(
            &root.join("Presets/Film Pack/Synthetic Film.lrtemplate"),
            template(
                "Develop",
                "CameraProfile = \"Synthetic Film\", Exposure2012 = 0.2, Contrast2012 = 10",
            )
            .as_bytes(),
        );
        write(&root.join("Curves/S Curve.xmp"), CURVE_XMP.as_bytes());
        write(&root.join("Settings/Look.xmp"), LOOK_XMP.as_bytes());
        write(
            &root.join("Local/Brush.lrtemplate"),
            template("LocalizedAdjustmentPreset", "Exposure = 0.5").as_bytes(),
        );
        write(&root.join("Presets/Index.dat"), b"binary index");
        root
    }

    #[test]
    fn a_backup_is_sorted_by_content_imported_once_and_skipped_with_reasons() {
        let dir = workspace("backup");
        let source = backup(&dir);
        let user = dir.join("user");
        let stores = stores(&user);
        let (presets, profiles) = (&stores.presets, &stores.profiles);

        let scanned = scan(std::slice::from_ref(&source), &stores);
        let count = |kind| scanned.count(kind);
        assert_eq!(count(Kind::Profile), (3, 3));
        assert_eq!(count(Kind::Preset), (1, 1));
        assert_eq!(count(Kind::Curves), (1, 1));
        assert_eq!(count(Kind::AdobeOwn).0, 1);
        assert_eq!(count(Kind::AdobeProfileFormat).0, 1);
        assert_eq!(count(Kind::LocalAdjustment), (1, 1));
        assert_eq!(count(Kind::Other).0, 1);
        let reason = |kind: Kind| {
            scanned
                .found
                .iter()
                .find(|found| found.kind == kind)
                .map(|found| found.detail.clone())
                .unwrap_or_default()
        };
        assert_eq!(
            reason(Kind::AdobeProfileFormat),
            "Adobe profile format: not supported"
        );
        assert!(reason(Kind::Other).contains("not a profile or preset"));
        assert!(scanned.has_new());
        // The scan wrote nothing.
        assert!(!user.exists());

        let imported = import(&scanned, Selection::default(), &stores);
        assert!(imported.failed.is_empty(), "{:?}", imported.failed);
        assert_eq!(imported.profiles, 3);
        assert_eq!(imported.presets.len(), 1);
        assert_eq!(imported.curves.len(), 1);
        assert_eq!(imported.curves[0].group, CURVES_GROUP);
        // The local adjustment preset is a mask preset in its folder's
        // group, its 2010 Exposure (0.5 of the ±4 EV slider) at +2 EV.
        assert_eq!(imported.masks.len(), 1);
        let brush = stores
            .masks
            .find("Synthetic LocalizedAdjustmentPreset", Some("Local"))
            .expect("mask preset")
            .preset
            .expect("readable");
        assert_eq!(brush.edits().exposure, 2.0);
        assert!(imported.summary().contains("1 mask preset"));
        let curve = presets
            .find("Synthetic S Curve", Some(CURVES_GROUP))
            .expect("curve")
            .preset
            .expect("curve preset");
        assert_eq!(curve.parts(), [Section::ToneCurve]);
        let film = presets
            .find("Synthetic Develop", Some("Film Pack"))
            .expect("film")
            .preset
            .expect("preset");
        let applied = film.apply_to(&develop_settings::Adjustments::default());
        assert_eq!(applied.profile.name, "Synthetic Film");
        assert_eq!(profiles.profiles().len(), 3);

        // A second run imports nothing new.
        let again = scan(&[source], &stores);
        assert!(!again.has_new());
        assert_eq!(again.count(Kind::LocalAdjustment), (1, 0));
        assert_eq!(again.count(Kind::Profile), (3, 0));
        let nothing = import(&again, Selection::default(), &stores);
        assert_eq!(nothing.summary(), "Nothing new to import");
        assert_eq!(profiles.profiles().len(), 3);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unticked_kinds_are_not_imported() {
        let dir = workspace("selection");
        let source = backup(&dir);
        let user = dir.join("user");
        let stores = stores(&user);
        let presets = &stores.presets;
        let scanned = scan(&[source], &stores);
        let imported = import(
            &scanned,
            Selection {
                profiles: true,
                presets: false,
                curves: false,
                masks: false,
            },
            &stores,
        );
        assert_eq!(imported.profiles, 3);
        assert!(imported.presets.is_empty() && imported.curves.is_empty());
        assert!(presets.list().is_empty());
        assert!(imported.masks.is_empty() && stores.masks.list().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    /// A local adjustment preset whose name is taken in its group by
    /// other edits is numbered on; once imported, it is there.
    #[test]
    fn a_local_preset_named_like_another_is_numbered() {
        let dir = workspace("mask-names");
        let source = dir.join("Local Adjustment Presets");
        write(
            &source.join("Dodge.lrtemplate"),
            b"s = { title = \"Dodge\", type = \"LocalizedAdjustmentPreset\", value = { exposure2012 = 0.1, dehaze = 0.2 } }",
        );
        let user = dir.join("user");
        let stores = stores(&user);
        let mine = MaskPreset::new("Dodge", develop_settings::MaskEdits::default());
        stores.masks.save(LOCAL_GROUP, &mine, false).expect("save");

        let scanned = scan(std::slice::from_ref(&source), &stores);
        assert_eq!(scanned.masks.len(), 1);
        assert_eq!(
            scanned.masks[0].group, LOCAL_GROUP,
            "straight in Lightroom's folder"
        );
        assert_eq!(scanned.masks[0].read.preset.name(), "Dodge 2");
        assert_eq!(scanned.masks_not_carried(), "Dehaze (1)");
        let imported = import(&scanned, Selection::default(), &stores);
        assert_eq!(imported.masks[0].name, "Dodge 2");
        let again = scan(&[source], &stores);
        assert!(again.masks[0].already);
        assert!(!again.has_new());
        assert_eq!(again.masks_not_carried(), "");
        let _ = fs::remove_dir_all(&dir);
    }

    /// A chosen folder ("Downloads") is not a group: a template straight
    /// in it goes to "Lightroom", one in a pack's folder to that pack.
    #[test]
    fn a_scanned_folder_never_names_a_group() {
        let dir = workspace("mask-groups");
        let source = dir.join("Downloads");
        let template = |title: &str| {
            format!(
                "s = {{ title = \"{title}\", type = \"LocalizedAdjustmentPreset\", \
                 value = {{ local_Sharpness = 0.2, local_Exposure2012 = 0.1 }} }}"
            )
        };
        write(
            &source.join("Loose.lrtemplate"),
            template("Loose").as_bytes(),
        );
        write(
            &source.join("Soft Pack/Glow.lrtemplate"),
            template("Glow").as_bytes(),
        );
        write(
            &source.join("Soft Pack/Haze.lrtemplate"),
            template("Haze").as_bytes(),
        );
        let stores = stores(&dir.join("user"));
        let scanned = scan(std::slice::from_ref(&source), &stores);
        let groups: Vec<(&str, &str)> = scanned
            .masks
            .iter()
            .map(|planned| (planned.group.as_str(), planned.read.preset.name()))
            .collect();
        assert_eq!(
            groups,
            [
                (LOCAL_GROUP, "Loose"),
                ("Soft Pack", "Glow"),
                ("Soft Pack", "Haze")
            ]
        );
        assert_eq!(scanned.masks_not_carried(), "Sharpness (3)");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Hundreds of profiles: the store's files are hashed once per scan,
    /// not once per profile looked at, and the import reuses that.
    #[test]
    fn a_large_profile_folder_reads_the_store_once() {
        let dir = workspace("many-profiles");
        let source = dir.join("Profiles");
        let user = dir.join("user");
        let stores = stores(&user);
        let profiles = &stores.profiles;
        let cameras = ["Test Camera A", "Test Camera B", "Test Camera C"];
        for number in 0..300_u16 {
            let camera = cameras[usize::from(number) % cameras.len()];
            let parts = camera_profiles::synthetic_parts(
                &format!("Synthetic {number}"),
                camera,
                1.0 + f32::from(number) / 1000.0,
            );
            let path = source.join(format!("Synthetic {number}.dcp"));
            write(&path, &camera_profiles::write(&parts));
            if number < 60 {
                profiles.import(&path).expect("stored first");
            }
        }

        let mut calls = 0;
        let scanned = scan_with(std::slice::from_ref(&source), &stores, &mut |_, total| {
            calls += 1;
            assert_eq!(total, 300);
            true
        });
        assert_eq!(calls, 300);
        assert_eq!(scanned.count(Kind::Profile), (300, 240));
        assert_eq!(scanned.known.hashed(), 60, "each stored file hashed once");

        let imported = import(&scanned, Selection::default(), &stores);
        assert!(imported.failed.is_empty(), "{:?}", imported.failed);
        assert_eq!(imported.profiles, 240);

        let again = scan(std::slice::from_ref(&source), &stores);
        assert_eq!(again.count(Kind::Profile), (300, 0));
        assert_eq!(again.known.hashed(), 300);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Cancel stops the import at the next file, in the presets and
    /// curves as in the profiles: nothing is written after that point.
    #[test]
    fn a_stopped_import_writes_nothing_more() {
        for (profiles_on, stop_at, written) in [
            // Profiles ticked: 3 profiles, then the preset, the curve and
            // the mask preset.
            (true, 5, (3, 1, 1)),
            (true, 4, (3, 1, 0)),
            (true, 3, (3, 0, 0)),
            // Profiles unticked: the preset, the curve, the mask preset.
            (false, 1, (0, 1, 0)),
            (false, 0, (0, 0, 0)),
        ] {
            let dir = workspace(&format!("stop-{profiles_on}-{stop_at}"));
            let source = backup(&dir);
            let user = dir.join("user");
            let stores = stores(&user);
            let (presets, profiles) = (&stores.presets, &stores.profiles);
            let scanned = scan(std::slice::from_ref(&source), &stores);
            let selection = Selection {
                profiles: profiles_on,
                ..Selection::default()
            };
            let mut asked = Vec::new();
            let imported = import_with(&scanned, selection, &stores, &mut |done, total| {
                asked.push((done, total));
                done < stop_at
            });
            let case = (profiles_on, stop_at);
            assert!(imported.stopped, "{case:?}");
            assert_eq!(asked.last().map(|ask| ask.0), Some(stop_at), "{case:?}");
            assert_eq!(asked[0].1, if profiles_on { 6 } else { 3 });
            assert!(imported.masks.is_empty(), "{case:?}");
            assert!(stores.masks.list().is_empty(), "{case:?}");
            assert_eq!(
                (
                    imported.profiles,
                    imported.presets.len(),
                    imported.curves.len()
                ),
                written,
                "{case:?}"
            );
            assert_eq!(profiles.profiles().len(), written.0, "{case:?}");
            assert_eq!(
                presets
                    .find("Synthetic S Curve", Some(CURVES_GROUP))
                    .is_ok(),
                written.2 == 1,
                "{case:?}"
            );
            assert_eq!(
                presets
                    .list()
                    .iter()
                    .map(|folder| folder.presets.len())
                    .sum::<usize>(),
                written.1 + written.2,
                "{case:?}"
            );
            assert!(imported.summary().contains("stopped before the rest"));
            let _ = fs::remove_dir_all(&dir);
        }
    }
}
