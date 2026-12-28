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

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::dcp::{self, DcpError, DcpHeader, MAX_DCP_BYTES};
use crate::library::hash_of;

/// The store's folder in the per-user data folder.
pub const PROFILES_DIR: &str = "Profiles";
/// How deep a folder import looks.
const MAX_DEPTH: usize = 6;
/// How many file names ("Name", "Name 2", …) an import tries.
const MAX_NAMES: usize = 1000;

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

/// Corrects the known "KAdobe Standard" typo in Lightroom presets.
pub fn canonical_profile_name(name: &str) -> &str {
    if name.trim() == "KAdobe Standard" {
        "Adobe Standard"
    } else {
        name
    }
}

/// Whether `name` is one of Adobe's own profiles (which Lysarkiv never copies
/// or remakes, #368): Adobe's (Adobe Color, Adobe Standard…), the Camera
/// Matching ones ("Camera Standard", "Camera PROVIA/Standard"…) and the
/// creative ones ("Artistic 01", "B&W 05", "Modern 02", "Vintage 07").
pub fn is_adobe_profile_name(name: &str) -> bool {
    let name = canonical_profile_name(name).trim();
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

/// The store's files by content hash, each camera folder read once: an
/// import or scan of many profiles hashes every stored file at most once,
/// not once per profile it looks at. Kept up to date by
/// [`ProfileStore::import_with`].
#[derive(Clone, Debug, Default)]
pub struct KnownFiles {
    folders: HashMap<PathBuf, HashMap<String, PathBuf>>,
    hashed: usize,
}

impl KnownFiles {
    /// How many stored files were read and hashed.
    pub fn hashed(&self) -> usize {
        self.hashed
    }

    fn folder(&mut self, folder: &Path) -> &mut HashMap<String, PathBuf> {
        if !self.folders.contains_key(folder) {
            let mut files = HashMap::new();
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                let path = entry.path();
                if !is_dcp_path(&path) || entry.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                if let Ok(bytes) = fs::read(&path) {
                    self.hashed += 1;
                    files.entry(hash_of(&bytes)).or_insert(path);
                }
            }
            self.folders.insert(folder.to_path_buf(), files);
        }
        self.folders.get_mut(folder).expect("just read")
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

    /// The folder of `camera`'s profiles.
    pub fn camera_folder(&self, camera: &str) -> PathBuf {
        self.dir.join(safe_name(camera))
    }

    /// Whether `camera`'s folder holds a file with content hash `hash`.
    pub fn holds(&self, known: &mut KnownFiles, camera: &str, hash: &str) -> bool {
        known
            .folder(&self.camera_folder(camera))
            .get(hash)
            .is_some_and(|path| path.is_file())
    }

    /// Copies the profile at `source` into its camera's folder, unless the
    /// same file is already there. A different file of the same file name
    /// is kept apart ("Name 2.dcp").
    pub fn import(&self, source: &Path) -> Result<ImportedProfile, StoreError> {
        self.import_with(source, &mut KnownFiles::default())
    }

    /// [`Self::import`], looking for the same file in `known` (and adding
    /// the copy to it). The copy is written and checked under a name of
    /// its own, then linked into a free name, which fails rather than
    /// replacing a file another app instance put there meanwhile.
    pub fn import_with(
        &self,
        source: &Path,
        known: &mut KnownFiles,
    ) -> Result<ImportedProfile, StoreError> {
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
        let folder = self.camera_folder(&header.camera_model);
        fs::create_dir_all(&folder)?;
        if let Some(existing) = known
            .folder(&folder)
            .get(&hash)
            .filter(|path| path.is_file())
            .cloned()
        {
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
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let temporary = folder.join(format!(
            ".{stem}.{}.{}.importing",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let placed = (|| {
            {
                use std::io::Write;
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&temporary)?;
                file.write_all(&bytes)?;
                file.sync_all()?;
            }
            if hash_of(&fs::read(&temporary)?) != hash {
                return Err(io::Error::other("the copy does not match the original"));
            }
            for number in 1..=MAX_NAMES {
                let target = if number == 1 {
                    folder.join(format!("{stem}.dcp"))
                } else {
                    folder.join(format!("{stem} {number}.dcp"))
                };
                match fs::hard_link(&temporary, &target) {
                    Ok(()) => {
                        if let Ok(dir) = fs::File::open(&folder) {
                            let _ = dir.sync_all();
                        }
                        return Ok(target);
                    }
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error),
                }
            }
            Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "no free name for the profile",
            ))
        })();
        // Only the temporary file is ever removed.
        let _ = fs::remove_file(&temporary);
        let target = placed?;
        known.folder(&folder).insert(hash, target.clone());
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
        let mut known = KnownFiles::default();
        files
            .into_iter()
            .map(|path| {
                let outcome = self.import_with(&path, &mut known);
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
        let dir = std::env::temp_dir().join(format!("lysarkiv368-{name}-{}", std::process::id()));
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
            "KAdobe Standard",
            " KAdobe Standard ",
            "Camera PROVIA/Standard",
            "Artistic 01",
            "B&W 05",
        ] {
            assert!(is_adobe_profile_name(name), "{name}");
        }
        for name in [
            "Kodak Max 800 - SO",
            "Vintage",
            "Modern Film",
            "Cameraman",
            "KAdobe Standard Film",
        ] {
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
