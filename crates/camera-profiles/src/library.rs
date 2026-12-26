//! The camera profile library (#254): the `.dcp` files PWL can find, read
//! where they are (never copied), and the process-wide registry that
//! resolves a photo's [`ProfileChoice`] for its camera.
//!
//! The folders searched are the app's profile store first (#368, set with
//! [`set_store`]), then the folders given with [`set_dirs`] or in
//! [`ENV_DIRS`] (the control demo and tests use a folder of synthetic
//! profiles), else, only while reading them in place is on
//! ([`set_adobe_folders`], off by default), Adobe's: on macOS the user's
//! and the system's Camera Raw profile folders and Lightroom Classic's
//! own. The index reads only each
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
use std::time::{Duration, Instant, SystemTime};

use image_domain::{CameraProfile, ProfileChoice, ProfileParts, ProfileRef, ProfileStage};
use sha2::{Digest, Sha256};

use crate::dcp::{self, DcpError, MAX_DCP_BYTES};

/// Folders to search instead of the default ones, separated by `:`.
pub const ENV_DIRS: &str = "LYSARKIV_CAMERA_PROFILE_DIRS";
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
    /// Every folder read, with its modification time (`None` for one that
    /// does not exist): adding, removing or replacing a profile changes
    /// its folder's, so [`refresh`] reads again only when one changed.
    folders: Vec<(PathBuf, Option<SystemTime>)>,
}

/// What says a file is the one loaded: its size and modification time.
type Stamp = (u64, Option<SystemTime>);

fn stamp_of(metadata: &fs::Metadata) -> Stamp {
    (metadata.len(), metadata.modified().ok())
}

fn folder_stamp(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

#[derive(Default)]
struct Library {
    /// The app's profile store, searched first.
    store: Option<PathBuf>,
    /// Whether Adobe's folders are read in place when no folders are set.
    adobe_folders: bool,
    dirs: Option<Vec<PathBuf>>,
    index: Option<Arc<Index>>,
    /// Loaded files: path to hash, and the file's stamp when it was read.
    loaded: HashMap<PathBuf, (String, Stamp)>,
    by_hash: HashMap<String, (ProfileRef, PathBuf)>,
    /// Profiles embedded in photos (#284), by the hash of their parts.
    embedded: HashMap<String, ProfileRef>,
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

/// The default folders: [`ENV_DIRS`] when set, else Adobe's
/// ([`adobe_dirs`]) while reading them in place is on, else none.
pub fn default_dirs() -> Vec<PathBuf> {
    if let Some(value) =
        std::env::var_os(ENV_DIRS).or_else(|| std::env::var_os("PWL_CAMERA_PROFILE_DIRS"))
    {
        return std::env::split_paths(&value)
            .filter(|path| !path.as_os_str().is_empty())
            .collect();
    }
    if with_library(|library| library.adobe_folders) {
        adobe_dirs()
    } else {
        Vec::new()
    }
}

/// Adobe's profile folders (macOS): the user's and the system's Camera Raw
/// profiles and Lightroom Classic's.
pub fn adobe_dirs() -> Vec<PathBuf> {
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
    reset(|library| library.dirs = Some(dirs));
}

/// Searches the app's profile store `dir` (#368) before every other
/// folder (`None`: no store); forgets the index and every resolution.
pub fn set_store(dir: Option<PathBuf>) {
    if with_library(|library| library.store == dir) {
        return;
    }
    reset(|library| library.store = dir);
}

/// Whether Adobe's folders are read in place (#368; off by default) when
/// no folders are set; forgets the index and every resolution on a change.
pub fn set_adobe_folders(on: bool) {
    if with_library(|library| library.adobe_folders == on) {
        return;
    }
    reset(|library| library.adobe_folders = on);
}

/// Reads the folders again from scratch, as after a profile was imported
/// into or removed from the store: forgets the index and every resolution.
pub fn rescan() {
    reset(|_| {});
}

/// Whether Adobe's folders are read in place.
pub fn adobe_folders() -> bool {
    with_library(|library| library.adobe_folders)
}

fn reset(change: impl FnOnce(&mut Library)) {
    with_library(|library| {
        change(library);
        library.index = None;
        library.resolved.clear();
        library.resolving.clear();
        library.generation += 1;
    });
    SETTLED.fetch_add(1, Ordering::Release);
}

/// The folders searched, the store first.
pub fn dirs() -> Vec<PathBuf> {
    let (store, dirs) = with_library(|library| (library.store.clone(), library.dirs.clone()));
    store
        .into_iter()
        .chain(dirs.unwrap_or_else(default_dirs))
        .collect()
}

/// Reads the folders again on a background thread, so a profile
/// installed, removed or replaced since is seen, when any folder or any
/// profile file in use changed (a few hundred `stat`s otherwise, so it is
/// cheap to call every few seconds). The index in use answers until the new one is read; then
/// every choice resolved so far is resolved again in place, without
/// passing through "pending", and [`settled`] moves. Does nothing while a
/// refresh is already reading, or before the first index.
pub fn refresh() {
    if !index_ready() || REFRESHING.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("camera-profiles-refresh".into())
        .spawn(|| {
            refresh_now();
            REFRESHING.store(false, Ordering::Release);
        });
    if spawned.is_err() {
        REFRESHING.store(false, Ordering::Release);
    }
}

fn refresh_now() {
    // Held only while the new index is read and installed: resolving
    // takes it again (`index()`) if `set_dirs` dropped the index meanwhile.
    let building = BUILDING.lock().unwrap_or_else(PoisonError::into_inner);
    let (generation, current) = with_library(|library| (library.generation, library.index.clone()));
    let dirs = dirs();
    let Some(current) = current else {
        return;
    };
    let in_use = with_library(|library| {
        library
            .resolved
            .values()
            .filter_map(|(_, found)| found.as_ref())
            .map(|found| (found.path.clone(), found.hash.clone()))
            .collect::<Vec<_>>()
    });
    let changed = current
        .folders
        .iter()
        .any(|(folder, stamp)| folder_stamp(folder) != *stamp)
        || in_use.iter().any(|(path, hash)| !still_on_disk(path, hash));
    if !changed {
        return;
    }
    let index = Arc::new(build(&dirs));
    let keys = with_library(|library| {
        if library.generation != generation {
            return None;
        }
        library.index = Some(Arc::clone(&index));
        Some(library.resolved.keys().cloned().collect::<Vec<_>>())
    });
    drop(building);
    for (choice, model) in keys.into_iter().flatten() {
        let found = known_by_hash(choice, &model).or_else(|| resolve_in(&index, choice, &model));
        with_library(|library| {
            if library.generation == generation {
                library
                    .resolved
                    .insert((choice, model), (Instant::now(), found));
            }
        });
    }
    SETTLED.fetch_add(1, Ordering::Release);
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
    let (cached, generation) = with_library(|library| (library.index.clone(), library.generation));
    if let Some(index) = cached {
        return index;
    }
    let index = Arc::new(build(&dirs()));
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
    index.folders.push((dir.to_owned(), folder_stamp(dir)));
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

/// All profiles discoverable by name, using the same index as Develop.
/// Call from a worker: the first lookup may scan the configured folders.
pub fn indexed_profiles() -> Vec<ProfileEntry> {
    index().by_model.values().flatten().cloned().collect()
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
    let metadata = fs::metadata(path).map_err(DcpError::Io)?;
    let stamp = stamp_of(&metadata);
    if let Some(found) = with_library(|library| {
        let (hash, loaded) = library.loaded.get(path)?;
        if *loaded != stamp {
            return None;
        }
        library
            .by_hash
            .get(hash)
            .map(|(profile, _)| (hash.clone(), *profile))
    }) {
        return Ok(found);
    }
    if metadata.len() > MAX_DCP_BYTES {
        return Err(LoadError::Dcp(DcpError::TooLarge));
    }
    let bytes = fs::read(path).map_err(DcpError::Io)?;
    let hash = hash_of(&bytes);
    let remember = |library: &mut Library, hash: &str| {
        library
            .loaded
            .insert(path.to_owned(), (hash.to_owned(), stamp));
    };
    if let Some(profile) = with_library(|library| {
        let profile = library.by_hash.get(&hash).map(|found| found.0)?;
        remember(library, &hash);
        Some(profile)
    }) {
        return Ok((hash, profile));
    }
    let profile = dcp::parse(&bytes)?;
    let size = interned_size(&profile);
    with_library(|library| {
        if let Some((known, _)) = library.by_hash.get(&hash) {
            let known = *known;
            remember(library, &hash);
            return Ok((hash.clone(), known));
        }
        if library.interned_bytes + size > MAX_INTERNED_BYTES {
            return Err(LoadError::TooMuchInterned);
        }
        library.interned_bytes += size;
        let interned = ProfileRef(Box::leak(Box::new(profile)));
        library
            .by_hash
            .insert(hash.clone(), (interned, path.to_owned()));
        remember(library, &hash);
        Ok((hash.clone(), interned))
    })
}

/// Validates and interns a profile a photo embeds (#284), such as a DNG's
/// (see [`crate::parse_dng`]): equal parts give the same [`ProfileRef`],
/// so every decode of a photo binds the same profile. Embedded profiles
/// share [`MAX_INTERNED_BYTES`] with the library's.
pub fn intern_embedded(parts: ProfileParts) -> Result<ProfileRef, LoadError> {
    let hash = hash_of(&dcp::write(&parts));
    if let Some(known) = with_library(|library| library.embedded.get(&hash).copied()) {
        return Ok(known);
    }
    let profile = CameraProfile::new(parts).map_err(DcpError::Profile)?;
    let size = interned_size(&profile);
    with_library(|library| {
        if let Some(known) = library.embedded.get(&hash) {
            return Ok(*known);
        }
        if library.interned_bytes + size > MAX_INTERNED_BYTES {
            return Err(LoadError::TooMuchInterned);
        }
        library.interned_bytes += size;
        let interned = ProfileRef(Box::leak(Box::new(profile)));
        library.embedded.insert(hash, interned);
        Ok(interned)
    })
}

/// Whether the file at `path` is still the one loaded with `hash`.
fn still_on_disk(path: &Path, hash: &str) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    let stamp = stamp_of(&metadata);
    with_library(|library| {
        library
            .loaded
            .get(path)
            .is_some_and(|(loaded, at)| loaded == hash && *at == stamp)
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
    known_by_hash(choice, model).or_else(|| resolve_in(&index(), choice, model))
}

/// The file `choice`'s hash names, when it is loaded already, is for
/// `model` and is still on disk as loaded.
fn known_by_hash(choice: ProfileChoice, model: &str) -> Option<Resolved> {
    if !choice.hash().is_empty() {
        let known = with_library(|library| library.by_hash.get(choice.hash()).cloned());
        if let Some((profile, path)) = known
            && normalise_model(profile.0.camera_model()) == model
            && still_on_disk(&path, choice.hash())
        {
            return Some(Resolved {
                profile,
                hash: choice.hash().to_owned(),
                path,
            });
        }
    }
    None
}

/// The rest of [`resolve_uncached`] against `index`, without reading the
/// folders.
fn resolve_in(index: &Index, choice: ProfileChoice, model: &str) -> Option<Resolved> {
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
