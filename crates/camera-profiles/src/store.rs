//! The app's profile store (#368): `Profiles` in the per-user data folder,
//! beside `Presets` and `LUTs`, one folder per camera. Imported `.dcp`
//! files are copied here, so every catalog on the Mac can use them and
//! they stay when Lightroom or Camera Raw goes. The library searches it
//! first ([`crate::set_store`]).
//!
//! A photo stores a profile's name and its file's hash, as before, so a
//! different file with the same name is never swapped in. Adobe's own
//! profiles are never copied: one whose ProfileCopyright names Adobe, or
//! that sits inside an application bundle, is refused.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::dcp::{self, DcpError, DcpHeader, MAX_DCP_BYTES};
use crate::library::hash_of;

/// The store's folder in the per-user data folder.
pub const PROFILES_DIR: &str = "Profiles";
/// How deep a folder import looks.
const MAX_DEPTH: usize = 6;

/// A profile in the store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredProfile {
    /// ProfileName (the file stem when the file has none).
    pub name: String,
    /// UniqueCameraModel.
    pub camera_model: String,
    pub path: PathBuf,
}

/// What an import did: the profile in the store, and whether it was copied
/// now (false: the same file was already there).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedProfile {
    pub profile: StoredProfile,
    pub added: bool,
}

/// Why a profile was not imported.
#[derive(Debug)]
pub enum StoreError {
    Io(io::Error),
    Dcp(DcpError),
    /// One of Adobe's own profiles: not copied.
    Adobe,
    /// The profile names no camera, so no photo could use it.
    NoCamera,
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Dcp(error) => write!(formatter, "not a camera profile: {error}"),
            Self::Adobe => write!(formatter, "Adobe's own profile: not copied"),
            Self::NoCamera => write!(formatter, "the profile names no camera"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<io::Error> for StoreError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<DcpError> for StoreError {
    fn from(error: DcpError) -> Self {
        Self::Dcp(error)
    }
}

/// Whether the profile at `path` with `header` is Adobe's own: its
/// copyright names Adobe, or it is inside an application bundle.
pub fn is_adobe_own(path: &Path, header: &DcpHeader) -> bool {
    header.copyright.to_ascii_lowercase().contains("adobe")
        || path.components().any(|part| {
            Path::new(part.as_os_str())
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("app"))
        })
}

/// Whether `name` is one of Adobe's own profiles (which PWL never copies
/// or remakes, #368): Adobe's (Adobe Color, Adobe Standard…), the Camera
/// Matching ones ("Camera Standard", "Camera PROVIA/Standard"…) and the
/// creative ones ("Artistic 01", "B&W 05", "Modern 02", "Vintage 07").
pub fn is_adobe_profile_name(name: &str) -> bool {
    let name = name.trim();
    if name.starts_with("Adobe ") || name.starts_with("Camera ") {
        return true;
    }
    ["Artistic ", "B&W ", "Modern ", "Vintage "]
        .iter()
        .any(|prefix| {
            name.strip_prefix(prefix).is_some_and(|number| {
                !number.is_empty() && number.chars().all(|c| c.is_ascii_digit())
            })
        })
}

/// Whether `path` names a `.dcp` file.
pub fn is_dcp_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("dcp"))
}

/// A name usable as a file or folder name: no path separators or leading
/// dots, and not empty.
fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '\0') {
                '-'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim_start_matches('.').trim().to_owned();
    if cleaned.is_empty() {
        "Profile".to_owned()
    } else {
        cleaned
    }
}

/// The app's profile store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileStore {
    dir: PathBuf,
}

impl ProfileStore {
    /// The store in the per-user data folder `root`.
    pub fn in_dir(root: &Path) -> Self {
        Self::new(root.join(PROFILES_DIR))
    }

    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Every profile in the store, by camera then name.
    pub fn profiles(&self) -> Vec<StoredProfile> {
        let mut profiles = Vec::new();
        let Ok(cameras) = fs::read_dir(&self.dir) else {
            return profiles;
        };
        for camera in cameras.flatten() {
            if !camera.file_type().is_ok_and(|kind| kind.is_dir())
                || camera.file_name().to_string_lossy().starts_with('.')
            {
                continue;
            }
            let Ok(files) = fs::read_dir(camera.path()) else {
                continue;
            };
            for file in files.flatten() {
                let path = file.path();
                if !is_dcp_path(&path) || file.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                if let Ok(header) = dcp::read_header(&path) {
                    profiles.push(stored(&path, header));
                }
            }
        }
        profiles.sort_by(|a, b| {
            (a.camera_model.to_lowercase(), a.name.to_lowercase())
                .cmp(&(b.camera_model.to_lowercase(), b.name.to_lowercase()))
        });
        profiles
    }

    /// Copies the profile at `source` into its camera's folder, unless the
    /// same file is already there. A different file of the same file name
    /// is kept apart ("Name 2.dcp"). The copy is written beside its place,
    /// checked by hash, then moved into place.
    pub fn import(&self, source: &Path) -> Result<ImportedProfile, StoreError> {
        let length = fs::metadata(source)?.len();
        if length > MAX_DCP_BYTES {
            return Err(DcpError::TooLarge.into());
        }
        let bytes = fs::read(source)?;
        dcp::parse(&bytes)?;
        let header = dcp::read_header(source)?;
        if is_adobe_own(source, &header) {
            return Err(StoreError::Adobe);
        }
        if header.camera_model.trim().is_empty() {
            return Err(StoreError::NoCamera);
        }
        let hash = hash_of(&bytes);
        let folder = self.dir.join(safe_name(&header.camera_model));
        fs::create_dir_all(&folder)?;
        if let Some(existing) = same_file_in(&folder, &hash) {
            let header = dcp::read_header(&existing)?;
            return Ok(ImportedProfile {
                profile: stored(&existing, header),
                added: false,
            });
        }
        let stem = source
            .file_stem()
            .map(|stem| safe_name(&stem.to_string_lossy()))
            .unwrap_or_else(|| safe_name(&header.name));
        let mut target = folder.join(format!("{stem}.dcp"));
        let mut number = 2;
        while target.exists() {
            target = folder.join(format!("{stem} {number}.dcp"));
            number += 1;
        }
        let temporary = folder.join(format!(".{stem}.importing"));
        fs::write(&temporary, &bytes)?;
        let written = fs::read(&temporary)?;
        if hash_of(&written) != hash {
            let _ = fs::remove_file(&temporary);
            return Err(StoreError::Io(io::Error::other(
                "the copy does not match the original",
            )));
        }
        fs::File::open(&temporary)?.sync_all()?;
        fs::rename(&temporary, &target)?;
        Ok(ImportedProfile {
            profile: stored(&target, header),
            added: true,
        })
    }

    /// Imports every `.dcp` file in `folder` and its folders.
    pub fn import_folder(
        &self,
        folder: &Path,
    ) -> Vec<(PathBuf, Result<ImportedProfile, StoreError>)> {
        let mut files = Vec::new();
        collect_dcps(folder, 0, &mut files);
        files
            .into_iter()
            .map(|path| {
                let outcome = self.import(&path);
                (path, outcome)
            })
            .collect()
    }

    /// Deletes `profile`'s file, and its camera's folder once empty.
    pub fn remove(&self, profile: &StoredProfile) -> io::Result<()> {
        if !profile.path.starts_with(&self.dir) {
            return Err(io::Error::other("not in the profile store"));
        }
        fs::remove_file(&profile.path)?;
        if let Some(folder) = profile.path.parent() {
            let _ = fs::remove_dir(folder);
        }
        Ok(())
    }
}

fn stored(path: &Path, header: DcpHeader) -> StoredProfile {
    let name = if header.name.is_empty() {
        path.file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default()
    } else {
        header.name
    };
    StoredProfile {
        name,
        camera_model: header.camera_model,
        path: path.to_path_buf(),
    }
}

/// The file in `folder` whose content hashes to `hash`.
fn same_file_in(folder: &Path, hash: &str) -> Option<PathBuf> {
    fs::read_dir(folder).ok()?.flatten().find_map(|entry| {
        let path = entry.path();
        (is_dcp_path(&path) && fs::read(&path).is_ok_and(|bytes| hash_of(&bytes) == hash))
            .then_some(path)
    })
}

/// Every `.dcp` file in `dir` and its folders (not hidden ones), sorted.
pub fn collect_dcps(dir: &Path, depth: usize, files: &mut Vec<PathBuf>) {
    if dir.is_file() {
        if is_dcp_path(dir) {
            files.push(dir.to_path_buf());
        }
        return;
    }
    let Ok(read) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = read
        .flatten()
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .map(|entry| entry.path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            if depth < MAX_DEPTH {
                collect_dcps(&path, depth + 1, files);
            }
        } else if is_dcp_path(&path) {
            files.push(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{synthetic_parts, write};

    fn workspace(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pwl368-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        dir
    }

    fn profile(dir: &Path, file: &str, name: &str, camera: &str, strength: f32) -> PathBuf {
        let path = dir.join(file);
        fs::write(&path, write(&synthetic_parts(name, camera, strength))).expect("profile");
        path
    }

    #[test]
    fn imports_by_camera_once_and_keeps_a_same_named_file_apart() {
        let dir = workspace("profile-store");
        let store = ProfileStore::in_dir(&dir.join("user"));
        let film = profile(&dir, "Film.dcp", "Film", "Test Camera X1", 1.0);
        let first = store.import(&film).expect("import");
        assert!(first.added);
        assert_eq!(first.profile.name, "Film");
        assert_eq!(first.profile.camera_model, "Test Camera X1");
        assert!(dir.join("user/Profiles/Test Camera X1/Film.dcp").is_file());
        // Again: nothing copied.
        let again = store.import(&film).expect("again");
        assert!(!again.added);
        assert_eq!(again.profile.path, first.profile.path);
        // Another file of the same file name is kept apart.
        let other = dir.join("other");
        fs::create_dir_all(&other).expect("other");
        let different = profile(&other, "Film.dcp", "Film", "Test Camera X1", 2.0);
        let apart = store.import(&different).expect("apart");
        assert!(apart.added);
        assert!(apart.profile.path.ends_with("Film 2.dcp"));
        assert_eq!(store.profiles().len(), 2);
        store.remove(&apart.profile).expect("remove");
        store.remove(&first.profile).expect("remove");
        assert!(store.profiles().is_empty());
        assert!(!dir.join("user/Profiles/Test Camera X1").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adobe_profiles_and_non_profiles_are_refused() {
        let dir = workspace("profile-store-refused");
        let store = ProfileStore::in_dir(&dir.join("user"));
        let mut parts = synthetic_parts("Adobe Standard", "Test Camera X1", 1.0);
        parts.copyright = Some("Copyright 2024 Adobe Systems, Inc.".to_owned());
        let adobe = dir.join("Adobe Standard.dcp");
        fs::write(&adobe, write(&parts)).expect("profile");
        assert!(matches!(store.import(&adobe), Err(StoreError::Adobe)));
        let bundle = dir.join("Lightroom.app/Contents/Resources");
        fs::create_dir_all(&bundle).expect("bundle");
        let inside = profile(
            &bundle,
            "Camera.dcp",
            "Camera Standard",
            "Test Camera X1",
            1.0,
        );
        assert!(matches!(store.import(&inside), Err(StoreError::Adobe)));
        let text = dir.join("notes.dcp");
        fs::write(&text, b"not a profile").expect("text");
        assert!(matches!(store.import(&text), Err(StoreError::Dcp(_))));
        assert!(store.profiles().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adobe_profile_names_are_recognised() {
        for name in [
            "Adobe Color",
            "Camera PROVIA/Standard",
            "Artistic 01",
            "B&W 05",
        ] {
            assert!(is_adobe_profile_name(name), "{name}");
        }
        for name in ["Kodak Max 800 - SO", "Vintage", "Modern Film", "Cameraman"] {
            assert!(!is_adobe_profile_name(name), "{name}");
        }
    }

    #[test]
    fn a_folder_import_finds_profiles_in_its_folders() {
        let dir = workspace("profile-store-folder");
        let pack = dir.join("Pack/Fuji");
        fs::create_dir_all(&pack).expect("pack");
        profile(&pack, "A.dcp", "Film A", "Fujifilm X-T5", 1.0);
        profile(&dir.join("Pack"), "B.DCP", "Film A", "Canon EOS R5", 1.0);
        fs::write(dir.join("Pack/readme.txt"), b"hi").expect("readme");
        let store = ProfileStore::in_dir(&dir.join("user"));
        let outcomes = store.import_folder(&dir.join("Pack"));
        assert_eq!(outcomes.len(), 2);
        assert!(outcomes.iter().all(|(_, outcome)| outcome.is_ok()));
        let cameras: Vec<String> = store
            .profiles()
            .into_iter()
            .map(|profile| profile.camera_model)
            .collect();
        assert_eq!(cameras, ["Canon EOS R5", "Fujifilm X-T5"]);
        let _ = fs::remove_dir_all(&dir);
    }
}
