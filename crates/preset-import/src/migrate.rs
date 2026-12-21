//! "Import from Lightroom / Camera Raw…" (#368): finds the looks a person
//! made or bought for Lightroom or Camera Raw (camera profiles, develop
//! presets and curves) in Adobe's usual user folders or a folder they
//! choose, such as a backup, and brings them into the app's own stores so
//! they work without Lightroom or Camera Raw.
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
//! | Local adjustment preset | a `LocalizedAdjustmentPreset` template | skipped until mask presets (#417) |
//! | Anything else | | skipped, with why |

use std::fs;
use std::path::{Path, PathBuf};

use camera_profiles::{KnownFiles, ProfileStore, is_adobe_own};
use develop_settings::Section;
use develop_settings::presets::PresetStore;

use crate::plan::{
    Format, MAX_FILE_BYTES, MAX_FILES, MAX_FOLDER_DEPTH, Plan, Written, apply_with, plan, to_write,
};

/// The group curves go into.
pub const CURVES_GROUP: &str = "Curves";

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
        matches!(self, Self::Profile | Self::Preset | Self::Curves)
    }

    /// Why a kind that is not imported is skipped.
    pub const fn skip_reason(self) -> &'static str {
        match self {
            Self::AdobeProfileFormat => "Adobe profile format: not supported",
            Self::AdobeOwn => "Adobe's own profile: not copied",
            Self::LocalAdjustment => {
                "local adjustment preset: imported once mask presets exist (#417)"
            }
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

/// The scan: every file found, by kind, and the presets' and curves'
/// import plans.
#[derive(Clone, Debug, Default)]
pub struct Scan {
    pub sources: Vec<PathBuf>,
    pub found: Vec<Found>,
    pub presets: Plan,
    pub curves: Plan,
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
        let new = of_kind.filter(|found| !found.already).count();
        (total, new)
    }

    /// Whether there is anything new to import.
    pub fn has_new(&self) -> bool {
        [Kind::Profile, Kind::Preset, Kind::Curves]
            .into_iter()
            .any(|kind| self.count(kind).1 > 0)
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

/// Sorts one file by its content.
fn classify(path: &Path, profiles: &ProfileStore, known: &mut KnownFiles) -> (Kind, String, bool) {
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
            Err(why) if why.contains("LocalizedAdjustmentPreset") => (
                Kind::LocalAdjustment,
                Kind::LocalAdjustment.skip_reason().to_owned(),
                false,
            ),
            Err(why) => other(&why),
        },
        Some(Format::Pwl) => other("not a Lightroom or Camera Raw file"),
        None => other("not a profile or preset"),
    }
}

/// A develop preset, or curves when it sets only the tone curve.
fn preset_kind(path: &Path, settings: &crate::LightroomSettings) -> (Kind, String, bool) {
    let conversion = crate::convert("Preset", settings);
    if conversion.is_empty() {
        return (Kind::Other, "carries nothing PWL has".to_owned(), false);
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

/// The dry run: sorts every file under `sources` and plans the presets'
/// and curves' import against the stores. Nothing is written.
pub fn scan(sources: &[PathBuf], presets: &PresetStore, profiles: &ProfileStore) -> Scan {
    scan_with(sources, presets, profiles, &mut |_, _| true)
}

/// [`scan`], calling `progress(done, total)` as it sorts the files; the
/// scan stops early (and is incomplete) when it returns false.
pub fn scan_with(
    sources: &[PathBuf],
    presets: &PresetStore,
    profiles: &ProfileStore,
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
        let (kind, detail, already) = classify(&path, profiles, &mut result.known);
        match kind {
            Kind::Preset | Kind::Curves => {
                let target = if kind == Kind::Curves {
                    &mut result.curves
                } else {
                    &mut result.presets
                };
                if let Ok(planned) = plan(&path, presets, None) {
                    target.items.extend(planned.items);
                }
            }
            _ => {}
        }
        result.found.push(Found {
            path,
            kind,
            detail,
            already,
        });
    }
    result.presets.regroup(presets, None);
    result.curves.regroup(presets, Some(CURVES_GROUP));
    // A preset or curve is already there when its plan says so.
    for found in &mut result.found {
        let plan = match found.kind {
            Kind::Preset => &result.presets,
            Kind::Curves => &result.curves,
            _ => continue,
        };
        found.already = plan
            .items
            .iter()
            .find(|item| item.source == found.path)
            .is_none_or(|item| !item.action.imports());
    }
    result
}

/// Which kinds the review ticked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub profiles: bool,
    pub presets: bool,
    pub curves: bool,
}

impl Default for Selection {
    fn default() -> Self {
        Self {
            profiles: true,
            presets: true,
            curves: true,
        }
    }
}

/// What an import did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Imported {
    pub profiles: usize,
    pub presets: Vec<Written>,
    pub curves: Vec<Written>,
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
pub fn import(
    scan: &Scan,
    selection: Selection,
    presets: &PresetStore,
    profiles: &ProfileStore,
) -> Imported {
    import_with(scan, selection, presets, profiles, &mut |_, _| true)
}

/// [`import`], calling `progress(done, total)` before each profile,
/// preset and curve it copies; when that returns false it stops there,
/// writing nothing more, and says so ([`Imported::stopped`]).
pub fn import_with(
    scan: &Scan,
    selection: Selection,
    presets: &PresetStore,
    profiles: &ProfileStore,
    progress: &mut dyn FnMut(usize, usize) -> bool,
) -> Imported {
    let mut imported = Imported::default();
    let new_profiles: Vec<_> = scan
        .found
        .iter()
        .filter(|found| selection.profiles && found.kind == Kind::Profile && !found.already)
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
            .sum::<usize>();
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
        match profiles.import_with(&found.path, &mut known) {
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
        let (written, error) = apply_with(plan, presets, &mut || {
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
    imported
}

#[cfg(test)]
mod tests {
    use super::*;
    use develop_settings::luts::LutStore;

    fn workspace(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("pwl368-migrate-{name}-{}", std::process::id()));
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
        let presets = PresetStore::new(user.join("Presets"), LutStore::in_dir(&user));
        let profiles = ProfileStore::in_dir(&user);

        let scanned = scan(std::slice::from_ref(&source), &presets, &profiles);
        let count = |kind| scanned.count(kind);
        assert_eq!(count(Kind::Profile), (3, 3));
        assert_eq!(count(Kind::Preset), (1, 1));
        assert_eq!(count(Kind::Curves), (1, 1));
        assert_eq!(count(Kind::AdobeOwn).0, 1);
        assert_eq!(count(Kind::AdobeProfileFormat).0, 1);
        assert_eq!(count(Kind::LocalAdjustment).0, 1);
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

        let imported = import(&scanned, Selection::default(), &presets, &profiles);
        assert!(imported.failed.is_empty(), "{:?}", imported.failed);
        assert_eq!(imported.profiles, 3);
        assert_eq!(imported.presets.len(), 1);
        assert_eq!(imported.curves.len(), 1);
        assert_eq!(imported.curves[0].group, CURVES_GROUP);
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
        let again = scan(&[source], &presets, &profiles);
        assert!(!again.has_new());
        assert_eq!(again.count(Kind::Profile), (3, 0));
        let nothing = import(&again, Selection::default(), &presets, &profiles);
        assert_eq!(nothing.summary(), "Nothing new to import");
        assert_eq!(profiles.profiles().len(), 3);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unticked_kinds_are_not_imported() {
        let dir = workspace("selection");
        let source = backup(&dir);
        let user = dir.join("user");
        let presets = PresetStore::new(user.join("Presets"), LutStore::in_dir(&user));
        let profiles = ProfileStore::in_dir(&user);
        let scanned = scan(&[source], &presets, &profiles);
        let imported = import(
            &scanned,
            Selection {
                profiles: true,
                presets: false,
                curves: false,
            },
            &presets,
            &profiles,
        );
        assert_eq!(imported.profiles, 3);
        assert!(imported.presets.is_empty() && imported.curves.is_empty());
        assert!(presets.list().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    /// Hundreds of profiles: the store's files are hashed once per scan,
    /// not once per profile looked at, and the import reuses that.
    #[test]
    fn a_large_profile_folder_reads_the_store_once() {
        let dir = workspace("many-profiles");
        let source = dir.join("Profiles");
        let user = dir.join("user");
        let presets = PresetStore::new(user.join("Presets"), LutStore::in_dir(&user));
        let profiles = ProfileStore::in_dir(&user);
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
        let scanned = scan_with(
            std::slice::from_ref(&source),
            &presets,
            &profiles,
            &mut |_, total| {
                calls += 1;
                assert_eq!(total, 300);
                true
            },
        );
        assert_eq!(calls, 300);
        assert_eq!(scanned.count(Kind::Profile), (300, 240));
        assert_eq!(scanned.known.hashed(), 60, "each stored file hashed once");

        let imported = import(&scanned, Selection::default(), &presets, &profiles);
        assert!(imported.failed.is_empty(), "{:?}", imported.failed);
        assert_eq!(imported.profiles, 240);

        let again = scan(std::slice::from_ref(&source), &presets, &profiles);
        assert_eq!(again.count(Kind::Profile), (300, 0));
        assert_eq!(again.known.hashed(), 300);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Cancel stops the import at the next file, in the presets and
    /// curves as in the profiles: nothing is written after that point.
    #[test]
    fn a_stopped_import_writes_nothing_more() {
        for (profiles_on, stop_at, written) in [
            // Profiles ticked: 3 profiles, then the preset, then the curve.
            (true, 4, (3, 1, 0)),
            (true, 3, (3, 0, 0)),
            // Profiles unticked: the preset, then the curve.
            (false, 1, (0, 1, 0)),
            (false, 0, (0, 0, 0)),
        ] {
            let dir = workspace(&format!("stop-{profiles_on}-{stop_at}"));
            let source = backup(&dir);
            let user = dir.join("user");
            let presets = PresetStore::new(user.join("Presets"), LutStore::in_dir(&user));
            let profiles = ProfileStore::in_dir(&user);
            let scanned = scan(std::slice::from_ref(&source), &presets, &profiles);
            let selection = Selection {
                profiles: profiles_on,
                ..Selection::default()
            };
            let mut asked = Vec::new();
            let imported = import_with(
                &scanned,
                selection,
                &presets,
                &profiles,
                &mut |done, total| {
                    asked.push((done, total));
                    done < stop_at
                },
            );
            let case = (profiles_on, stop_at);
            assert!(imported.stopped, "{case:?}");
            assert_eq!(asked.last().map(|ask| ask.0), Some(stop_at), "{case:?}");
            assert_eq!(asked[0].1, if profiles_on { 5 } else { 2 });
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
            assert!(
                presets
                    .find("Synthetic S Curve", Some(CURVES_GROUP))
                    .is_err(),
                "{case:?}"
            );
            assert_eq!(
                presets
                    .list()
                    .iter()
                    .map(|folder| folder.presets.len())
                    .sum::<usize>(),
                written.1,
                "{case:?}"
            );
            assert!(imported.summary().contains("stopped before the rest"));
            let _ = fs::remove_dir_all(&dir);
        }
    }
}
