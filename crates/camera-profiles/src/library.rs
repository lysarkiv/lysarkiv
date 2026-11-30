//! The camera profile library (#254): the `.dcp` files PWL can find, read
//! where they are (never copied), and the process-wide registry that
//! resolves a photo's [`ProfileChoice`] for its camera.
//!
//! The folders searched are, on macOS, the user's and the system's Camera
//! Raw profile folders and Lightroom Classic's own; or, when set, the
//! folders in [`ENV_DIRS`] or given with [`set_dirs`] (the control demo and
//! tests use a folder of synthetic profiles). The index reads only each
//! file's header and IFD (its name and camera), once, on first use or
//! [`warm`]; a profile's tables are read when a photo uses it, hashed
//! (SHA-256 of the file) and interned for the life of the process, because
//! [`image_domain::EditParameters`] is `Copy`. Interned profiles are capped
//! ([`MAX_INTERNED_BYTES`]).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use image_domain::{CameraProfile, ProfileChoice, ProfileRef, ProfileStage};
use sha2::{Digest, Sha256};

use crate::dcp::{self, DcpError, MAX_DCP_BYTES};

/// Folders to search instead of the default ones, separated by `:`.
pub const ENV_DIRS: &str = "PWL_CAMERA_PROFILE_DIRS";
/// How long a choice found missing stays missing before it is looked for
/// again.
pub const MISSING_RECHECK: Duration = Duration::from_secs(2);
/// The most profile memory interned in one process.
pub const MAX_INTERNED_BYTES: usize = 256 * 1024 * 1024;
/// How deep the folders are searched.
const MAX_DEPTH: usize = 4;

/// A profile in the library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileEntry {
    /// ProfileName (the file stem when the file has none).
    pub name: String,
    /// UniqueCameraModel.
    pub camera_model: String,
    pub path: PathBuf,
}

/// A choice resolved for a camera: the profile and its file.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    pub profile: ProfileRef,
    /// The file's SHA-256 (lower-case hex).
    pub hash: String,
    pub path: PathBuf,
}

#[derive(Default)]
struct Index {
    by_model: HashMap<String, Vec<ProfileEntry>>,
    names: HashSet<String>,
    files: usize,
}

#[derive(Default)]
struct Library {
    dirs: Option<Vec<PathBuf>>,
    index: Option<Arc<Index>>,
    /// Loaded files: path to hash.
    loaded: HashMap<PathBuf, String>,
    by_hash: HashMap<String, (ProfileRef, PathBuf)>,
    interned_bytes: usize,
    resolved: HashMap<(ProfileChoice, String), (Instant, Option<Resolved>)>,
    /// Choices being resolved in the background for [`try_resolve`].
    resolving: HashSet<(ProfileChoice, String)>,
    generation: u64,
}

static LIBRARY: Mutex<Option<Library>> = Mutex::new(None);
/// Held while the index is built, so a resolve waits for [`warm`]'s scan
/// instead of scanning the folders again.
static BUILDING: Mutex<()> = Mutex::new(());
/// Counts what the background has settled (an index read, a choice
/// resolved), so a caller of [`try_resolve`] knows when to ask again.
static SETTLED: AtomicU64 = AtomicU64::new(0);
/// Whether a [`refresh`] is reading the folders.
static REFRESHING: AtomicBool = AtomicBool::new(false);

fn library() -> MutexGuard<'static, Option<Library>> {
    LIBRARY.lock().unwrap_or_else(PoisonError::into_inner)
}

fn with_library<T>(body: impl FnOnce(&mut Library) -> T) -> T {
    let mut guard = library();
    body(guard.get_or_insert_with(Library::default))
}

/// A camera model as compared: lower case, letters and digits only, so
/// "Fujifilm GFX 50R" (a profile's UniqueCameraModel) and "FUJIFILM
/// GFX-50R" compare equal.
pub fn normalise_model(model: &str) -> String {
    model
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The camera model a profile is matched against: the make and model,
/// without the make repeated when the model already starts with it.
pub fn camera_model(make: &str, model: &str) -> String {
    let (make, model) = (make.trim(), model.trim());
    if make.is_empty() || normalise_model(model).starts_with(&normalise_model(make)) {
        model.to_owned()
    } else {
        format!("{make} {model}")
    }
}

/// The default folders: [`ENV_DIRS`] when set, else (macOS) the user's
/// and the system's Camera Raw profiles and Lightroom Classic's.
pub fn default_dirs() -> Vec<PathBuf> {
    if let Some(value) = std::env::var_os(ENV_DIRS) {
        return std::env::split_paths(&value)
            .filter(|path| !path.as_os_str().is_empty())
            .collect();
    }
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(
            PathBuf::from(home).join("Library/Application Support/Adobe/CameraRaw/CameraProfiles"),
        );
    }
    dirs.push(PathBuf::from(
        "/Library/Application Support/Adobe/CameraRaw/CameraProfiles",
    ));
    dirs.push(PathBuf::from(
        "/Applications/Adobe Lightroom Classic/Adobe Lightroom Classic.app/Contents/Resources/CameraProfiles",
    ));
    dirs
}

/// Searches `dirs` instead of the defaults (the `--camera-profiles`
/// option, tests); forgets the index and every resolution.
pub fn set_dirs(dirs: Vec<PathBuf>) {
    with_library(|library| {
        library.dirs = Some(dirs);
        library.index = None;
        library.resolved.clear();
        library.resolving.clear();
        library.generation += 1;
    });
    SETTLED.fetch_add(1, Ordering::Release);
}

/// The folders searched.
pub fn dirs() -> Vec<PathBuf> {
    with_library(|library| library.dirs.clone()).unwrap_or_else(default_dirs)
}

/// Reads the folders again on a background thread, so a profile
/// installed (or removed) since is seen: the index in use answers until
/// the new one is read, then every choice found missing is looked for
/// again. Does nothing while a refresh is already reading.
pub fn refresh() {
    if REFRESHING.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("camera-profiles-refresh".into())
        .spawn(|| {
            let _building = BUILDING.lock().unwrap_or_else(PoisonError::into_inner);
            let (generation, dirs) =
                with_library(|library| (library.generation, library.dirs.clone()));
            let index = Arc::new(build(&dirs.unwrap_or_else(default_dirs)));
            with_library(|library| {
                if library.generation == generation {
                    library.index = Some(index);
                    library.resolved.retain(|_, (_, found)| found.is_some());
                    library.generation += 1;
                }
            });
            REFRESHING.store(false, Ordering::Release);
            SETTLED.fetch_add(1, Ordering::Release);
        });
    if spawned.is_err() {
        REFRESHING.store(false, Ordering::Release);
    }
}

/// Builds the index on a background thread, so the first photo opened
/// does not wait for it.
pub fn warm() {
    std::thread::Builder::new()
        .name("camera-profiles".into())
        .spawn(|| {
            index();
            SETTLED.fetch_add(1, Ordering::Release);
        })
        .ok();
}

/// A counter that moves whenever the background settles something a
/// [`try_resolve`] may now answer differently (the folders read, a
/// choice resolved, the folders changed): the app re-binds its photos'
/// profiles when it moves.
pub fn settled() -> u64 {
    SETTLED.load(Ordering::Acquire)
}

fn index() -> Arc<Index> {
    // The index in use answers at once, also while a refresh reads.
    if let Some(index) = with_library(|library| library.index.clone()) {
        return index;
    }
    let _building = BUILDING.lock().unwrap_or_else(PoisonError::into_inner);
    let (cached, generation, dirs) = with_library(|library| {
        (
            library.index.clone(),
            library.generation,
            library.dirs.clone(),
        )
    });
    if let Some(index) = cached {
        return index;
    }
    let index = Arc::new(build(&dirs.unwrap_or_else(default_dirs)));
    with_library(|library| {
        if library.generation == generation {
            library.index = Some(Arc::clone(&index));
        }
    });
    index
}

fn build(dirs: &[PathBuf]) -> Index {
    let mut index = Index::default();
    for dir in dirs {
        scan(dir, 0, &mut index);
    }
    for entries in index.by_model.values_mut() {
        // Keep the first of a name per camera (the folders' order).
        let mut seen = HashSet::new();
        entries.retain(|entry| seen.insert(entry.name.clone()));
        entries.sort_by_key(|entry| sort_key(&entry.name));
    }
    index
}

/// Adobe Standard first, then the camera-matching profiles, then the rest
/// by name.
fn sort_key(name: &str) -> (u8, String) {
    let rank = if name == "Adobe Standard" {
        0
    } else if name.starts_with("Camera ") {
        1
    } else {
        2
    };
    (rank, name.to_lowercase())
}

fn scan(dir: &Path, depth: usize, index: &mut Index) {
    let Ok(read) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<(PathBuf, bool)> = read
        .flatten()
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|entry| {
            let kind = entry.file_type().ok()?;
            Some((entry.path(), kind.is_dir()))
        })
        .collect();
    paths.sort();
    for (path, is_dir) in paths {
        if is_dir {
            if depth < MAX_DEPTH {
                scan(&path, depth + 1, index);
            }
            continue;
        }
        let is_dcp = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("dcp"));
        if !is_dcp {
            continue;
        }
        let Ok(header) = dcp::read_header(&path) else {
            continue;
        };
        if header.camera_model.is_empty() {
            continue;
        }
        let name = if header.name.is_empty() {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default()
        } else {
            header.name
        };
        index.files += 1;
        index.names.insert(name.clone());
        index
            .by_model
            .entry(normalise_model(&header.camera_model))
            .or_default()
            .push(ProfileEntry {
                name,
                camera_model: header.camera_model,
                path,
            });
    }
}

/// The profiles for a camera (see [`camera_model`]), Adobe Standard first.
pub fn profiles_for(camera_model: &str) -> Vec<ProfileEntry> {
    index()
        .by_model
        .get(&normalise_model(camera_model))
        .cloned()
        .unwrap_or_default()
}

/// Whether a profile named `name` is in the folders for any camera, or
/// was loaded from a file ([`load`]).
pub fn has_profile_named(name: &str) -> bool {
    let loaded = with_library(|library| {
        library
            .by_hash
            .values()
            .any(|(profile, _)| profile.0.name() == name)
    });
    loaded || index().names.contains(name)
}

/// Whether the folders have been indexed, so [`profiles_for`] and
/// [`resolve`] answer without scanning (the app's panel asks before it
/// lists, and waits for [`warm`] otherwise).
pub fn index_ready() -> bool {
    with_library(|library| library.index.is_some())
}

/// How many profile files the index found.
pub fn indexed_files() -> usize {
    index().files
}

/// Why a profile file could not be loaded.
#[derive(Debug)]
pub enum LoadError {
    Dcp(DcpError),
    /// Interning it would pass [`MAX_INTERNED_BYTES`].
    TooMuchInterned,
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Dcp(error) => write!(formatter, "{error}"),
            Self::TooMuchInterned => formatter.write_str("too many camera profiles are in use"),
        }
    }
}

impl std::error::Error for LoadError {}

impl From<DcpError> for LoadError {
    fn from(error: DcpError) -> Self {
        Self::Dcp(error)
    }
}

/// The SHA-256 of a file's bytes, as lower-case hex.
pub fn hash_of(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Reads, validates and interns the profile at `path` (where it is): its
/// hash and the interned profile.
pub fn load(path: &Path) -> Result<(String, ProfileRef), LoadError> {
    if let Some(found) = with_library(|library| {
        let hash = library.loaded.get(path)?;
        library
            .by_hash
            .get(hash)
            .map(|(profile, _)| (hash.clone(), *profile))
    }) {
        return Ok(found);
    }
    let metadata = fs::metadata(path).map_err(DcpError::Io)?;
    if metadata.len() > MAX_DCP_BYTES {
        return Err(LoadError::Dcp(DcpError::TooLarge));
    }
    let bytes = fs::read(path).map_err(DcpError::Io)?;
    let hash = hash_of(&bytes);
    if let Some(profile) = with_library(|library| library.by_hash.get(&hash).map(|found| found.0)) {
        with_library(|library| library.loaded.insert(path.to_owned(), hash.clone()));
        return Ok((hash, profile));
    }
    let profile = dcp::parse(&bytes)?;
    let size = interned_size(&profile);
    with_library(|library| {
        if let Some((known, _)) = library.by_hash.get(&hash) {
            library.loaded.insert(path.to_owned(), hash.clone());
            return Ok((hash.clone(), *known));
        }
        if library.interned_bytes + size > MAX_INTERNED_BYTES {
            return Err(LoadError::TooMuchInterned);
        }
        library.interned_bytes += size;
        let interned = ProfileRef(Box::leak(Box::new(profile)));
        library
            .by_hash
            .insert(hash.clone(), (interned, path.to_owned()));
        library.loaded.insert(path.to_owned(), hash.clone());
        Ok((hash.clone(), interned))
    })
}

fn interned_size(profile: &CameraProfile) -> usize {
    let parts = profile.parts();
    let tables: usize = parts
        .hue_sat_maps
        .iter()
        .chain(parts.look_table.iter())
        .map(|table| table.entries().len() * 12)
        .sum();
    tables
        + profile
            .tone_samples()
            .map_or(0, |samples| samples.len() * 4)
        + 1024
}

/// Resolves `choice` for a camera: the file with the choice's hash if it
/// is for this camera (or, for a hash chosen from a file outside the
/// library with `--profile PATH`, loaded already), else the camera's
/// profile of the choice's name. `None` when the camera has no such
/// profile (the photo then renders without one, and shows it missing).
pub fn resolve(choice: ProfileChoice, camera_model: &str) -> Option<Resolved> {
    let model = normalise_model(camera_model);
    let key = (choice, model.clone());
    let now = Instant::now();
    let cached = with_library(|library| library.resolved.get(&key).cloned());
    if let Some((at, found)) = cached
        && (found.is_some() || now.duration_since(at) < MISSING_RECHECK)
    {
        return found;
    }
    let generation = with_library(|library| library.generation);
    let found = resolve_uncached(choice, &model);
    with_library(|library| {
        if library.generation == generation {
            library.resolved.insert(key, (now, found.clone()));
        }
    });
    found
}

/// What [`try_resolve`] knows of a choice for a camera.
#[derive(Clone, Debug, PartialEq)]
pub enum Lookup {
    Resolved(Resolved),
    /// The camera has no such profile.
    Missing,
    /// Not known yet: the folders are being read, or the file loaded, in
    /// the background. Ask again when [`settled`] moves.
    Pending,
}

/// [`resolve`] without waiting: what is known of `choice` for a camera
/// now, never reading the folders or a file on the calling thread (the
/// app's UI thread asks). What is not known is resolved in the
/// background, and [`settled`] moves when it is. A choice found missing
/// is looked for again in the background after [`MISSING_RECHECK`], and
/// stays missing meanwhile.
pub fn try_resolve(choice: ProfileChoice, camera_model: &str) -> Lookup {
    let model = normalise_model(camera_model);
    let key = (choice, model);
    let now = Instant::now();
    let (cached, ready) =
        with_library(|library| (library.resolved.get(&key).cloned(), library.index.is_some()));
    let answer = match cached {
        Some((_, Some(found))) => return Lookup::Resolved(found),
        Some((at, None)) if now.duration_since(at) < MISSING_RECHECK => return Lookup::Missing,
        Some((_, None)) => Lookup::Missing,
        None if ready && !choice.hash().is_empty() => {
            // A file already loaded answers at once.
            let known = with_library(|library| library.by_hash.get(choice.hash()).cloned());
            match known {
                Some((profile, path)) if normalise_model(profile.0.camera_model()) == key.1 => {
                    let found = Resolved {
                        profile,
                        hash: choice.hash().to_owned(),
                        path,
                    };
                    with_library(|library| {
                        library.resolved.insert(key, (now, Some(found.clone())));
                    });
                    return Lookup::Resolved(found);
                }
                _ => Lookup::Pending,
            }
        }
        None => Lookup::Pending,
    };
    resolve_in_background(key);
    answer
}

fn resolve_in_background(key: (ProfileChoice, String)) {
    let started = with_library(|library| library.resolving.insert(key.clone()));
    if !started {
        return;
    }
    let (choice, model) = key.clone();
    let spawned = std::thread::Builder::new()
        .name("camera-profile-resolve".into())
        .spawn(move || {
            resolve(choice, &model);
            with_library(|library| library.resolving.remove(&(choice, model)));
            SETTLED.fetch_add(1, Ordering::Release);
        });
    if spawned.is_err() {
        with_library(|library| library.resolving.remove(&key));
    }
}

fn resolve_uncached(choice: ProfileChoice, model: &str) -> Option<Resolved> {
    if !choice.hash().is_empty() {
        let known = with_library(|library| library.by_hash.get(choice.hash()).cloned());
        if let Some((profile, path)) = known
            && normalise_model(profile.0.camera_model()) == model
        {
            return Some(Resolved {
                profile,
                hash: choice.hash().to_owned(),
                path,
            });
        }
    }
    let index = index();
    let candidates: Vec<&ProfileEntry> = index
        .by_model
        .get(model)?
        .iter()
        .filter(|entry| entry.name == choice.name())
        .collect();
    let mut first = None;
    for entry in candidates {
        let Ok((hash, profile)) = load(&entry.path) else {
            continue;
        };
        let resolved = Resolved {
            profile,
            hash,
            path: entry.path.clone(),
        };
        if resolved.hash == choice.hash() {
            return Some(resolved);
        }
        first.get_or_insert(resolved);
    }
    first
}

/// The Profile stage for a photo: `choice` resolved for its camera and
/// bound to its camera matrix and white balance multipliers (see
/// [`ProfileStage::bind`]). `None` without a choice, or when it does not
/// resolve.
pub fn stage_for(
    choice: Option<ProfileChoice>,
    camera_model: &str,
    camera_to_working: [[f64; 3]; 3],
    multipliers: [f32; 3],
) -> Option<ProfileStage> {
    let resolved = resolve(choice?, camera_model)?;
    ProfileStage::bind(resolved.profile, camera_to_working, multipliers)
}

/// [`stage_for`] without waiting ([`try_resolve`]): `None` also while the
/// choice is being resolved in the background.
pub fn try_stage_for(
    choice: Option<ProfileChoice>,
    camera_model: &str,
    camera_to_working: [[f64; 3]; 3],
    multipliers: [f32; 3],
) -> Option<ProfileStage> {
    match try_resolve(choice?, camera_model) {
        Lookup::Resolved(resolved) => {
            ProfileStage::bind(resolved.profile, camera_to_working, multipliers)
        }
        Lookup::Missing | Lookup::Pending => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_compare_without_case_or_punctuation() {
        assert_eq!(
            normalise_model("Fujifilm GFX 50R"),
            normalise_model("FUJIFILM GFX-50R")
        );
        assert_eq!(camera_model("Fujifilm", "GFX 50R"), "Fujifilm GFX 50R");
        assert_eq!(camera_model("Canon", "Canon EOS R5"), "Canon EOS R5");
        assert_eq!(camera_model("", "X100V"), "X100V");
    }
}
