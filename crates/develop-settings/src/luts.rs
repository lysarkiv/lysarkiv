//! The app-wide LUT store (#81, #368).
//!
//! LUTs live in one folder for the app, `<data>/LUTs` (beside `Presets`
//! and `Profiles`, see [`crate::presets::user_data_dir`]), as ordinary
//! `.cube` files: `LUTs/<name>.cube`, or `LUTs/<folder>/<name>.cube` for
//! one level of folders, which the LUTs panel shows as groups. Every
//! catalog on the Mac uses the same store.
//!
//! Photos and presets reference a LUT by its **fingerprint**, the SHA-256
//! of its file ([`crate::LutAdjustments::id`]), and keep its name for
//! display. Renaming or moving a file keeps its fingerprint, so nothing
//! that uses it changes; a different file with the same name is never
//! taken for it. The store caches each file's fingerprint by size and
//! modification time in a hidden `.index.json`, with the input encoding
//! each LUT was imported with.
//!
//! Before #368 each catalog had its own library, `<catalog>.luts/` with
//! `<sha256>.cube` files and a `luts.json` of names, and presets kept a
//! copy of their LUTs in `Preset LUTs`. [`LutStore::migrate_library`]
//! moves such a folder into the store: a file leaves the old folder only
//! once its copy is on the disk and hashes to the same fingerprint.
//!
//! Rendering resolves an id through the process-wide registry of stores
//! ([`register_store`]). A table is parsed once and interned for the life
//! of the process, because [`image_domain::EditParameters`] is `Copy` and
//! carries the table by `&'static` reference; the interned bytes are capped
//! ([`MAX_INTERNED_BYTES`]). A LUT that is missing (or fails its hash)
//! resolves to `None` and is looked for again at most every
//! [`MISSING_RECHECK`].

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, UNIX_EPOCH};

use image_domain::{Lut3d, LutError, LutInput, MAX_CUBE_BYTES};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::files::{self, Flush};
use crate::presets::{file_stem_for, same_name};

/// How long a LUT found missing stays missing before it is looked for again.
pub const MISSING_RECHECK: Duration = Duration::from_secs(2);

/// The most table memory interned in one process (about 75 LUTs of the
/// largest size, 65³).
pub const MAX_INTERNED_BYTES: usize = 256 * 1024 * 1024;

/// The LUT store's folder in the per-user data folder.
pub const STORE_DIR: &str = "LUTs";

/// How many names an add tries when other processes keep taking them.
const MAX_PLACE_ATTEMPTS: usize = 1000;

/// How deep a folder given to [`LutStore::import_folder`] is searched.
pub const MAX_IMPORT_DEPTH: usize = 4;

/// The most `.cube` files one folder import reads.
pub const MAX_IMPORT_FILES: usize = 2000;

const LEGACY_MANIFEST: &str = "luts.json";
const INDEX: &str = ".index.json";

/// The pre-#368 LUT library folder of the catalog at `catalog`:
/// `<catalog>.luts` next to it, which [`LutStore::migrate_library`] moves
/// into the store.
pub fn library_dir_for(catalog: &Path) -> PathBuf {
    let mut name = catalog.file_name().unwrap_or_default().to_os_string();
    name.push(".luts");
    catalog.with_file_name(name)
}

/// Whether `id` is the shape of a LUT id: 64 lower-case hex digits.
pub fn is_valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The id of a `.cube` file's bytes: their lower-case hex SHA-256.
pub fn id_of(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A LUT in the store.
#[derive(Clone, Debug, PartialEq)]
pub struct LutEntry {
    /// The fingerprint: the SHA-256 of the file.
    pub id: String,
    /// The file's name without `.cube`.
    pub name: String,
    /// The folder it is in; "" for the store's own folder.
    pub group: String,
    /// The input encoding it was imported with (guessed from its name,
    /// #81), which choosing it applies.
    pub input: LutInput,
    pub path: PathBuf,
}

/// A folder of the store and its LUTs, sorted by name.
#[derive(Clone, Debug, PartialEq)]
pub struct LutFolder {
    pub group: String,
    pub luts: Vec<LutEntry>,
}

#[derive(Debug)]
pub enum LutLibraryError {
    Io(io::Error),
    Lut(LutError),
    TooLarge,
    /// Another file in the folder has that name.
    Exists {
        name: String,
        group: String,
    },
    EmptyName,
}

impl std::fmt::Display for LutLibraryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Lut(error) => write!(formatter, "{error}"),
            Self::TooLarge => write!(
                formatter,
                "the file is larger than a .cube LUT can be ({} MiB)",
                MAX_CUBE_BYTES / (1024 * 1024)
            ),
            Self::Exists { name, group } if group.is_empty() => {
                write!(formatter, "a LUT named “{name}” is already there")
            }
            Self::Exists { name, group } => {
                write!(formatter, "a LUT named “{name}” is already in “{group}”")
            }
            Self::EmptyName => write!(formatter, "a LUT needs a name"),
        }
    }
}

impl std::error::Error for LutLibraryError {}

impl From<io::Error> for LutLibraryError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<LutError> for LutLibraryError {
    fn from(error: LutError) -> Self {
        Self::Lut(error)
    }
}

#[derive(Default)]
struct Registry {
    stores: Vec<PathBuf>,
    /// Pre-#368 libraries (`<id>.cube` files) whose LUTs could not all be
    /// moved into a store, looked in last so those LUTs still render.
    legacy: Vec<PathBuf>,
    interned: HashMap<String, &'static Lut3d>,
    interned_bytes: usize,
    missing: HashMap<String, Instant>,
}

#[cfg(not(test))]
static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

#[cfg(test)]
thread_local! {
    // Unit tests must not clear each other's missing cache or share LUT stores.
    static REGISTRY: std::cell::RefCell<Registry> = std::cell::RefCell::default();
}

/// Held while a store's files or index are read or written, so two
/// writers never race on a name or the index. Never taken while
/// [`REGISTRY`] is held.
static STORE: Mutex<()> = Mutex::new(());

fn store_lock() -> MutexGuard<'static, ()> {
    STORE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(not(test))]
fn with_registry<T>(f: impl FnOnce(&mut Registry) -> T) -> T {
    let mut guard = REGISTRY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    f(guard.get_or_insert_with(Registry::default))
}

#[cfg(test)]
fn with_registry<T>(f: impl FnOnce(&mut Registry) -> T) -> T {
    REGISTRY.with(|registry| f(&mut registry.borrow_mut()))
}

/// Adds the store folder `dir` to those LUT ids resolve in (idempotent).
/// Ids are content hashes, so several stores never disagree about an id.
pub fn register_store(dir: impl Into<PathBuf>) {
    let dir = dir.into();
    with_registry(|registry| {
        if !registry.stores.contains(&dir) {
            registry.stores.push(dir);
        }
        registry.missing.clear();
    });
}

/// Adds the pre-#368 library `dir` (its `<id>.cube` files) as a last
/// place LUT ids resolve in, for the LUTs a migration left behind.
pub fn register_legacy(dir: impl Into<PathBuf>) {
    let dir = dir.into();
    with_registry(|registry| {
        if !registry.legacy.contains(&dir) {
            registry.legacy.push(dir);
        }
        registry.missing.clear();
    });
}

/// Forgets every missing LUT, so the next [`resolve`] looks again.
pub fn recheck_missing() {
    with_registry(|registry| registry.missing.clear());
}

/// Forgets LUT `id`'s table (its last file was deleted), so it resolves
/// as missing from now on. The table itself stays in memory, since
/// renders may still hold it.
fn forget(id: &str) {
    with_registry(|registry| {
        registry.interned.remove(id);
        registry.missing.insert(id.to_owned(), Instant::now());
    });
}

/// The table of LUT `id`, from memory or the first registered store that
/// has it intact; `None` if none does (or the memory cap is reached).
pub fn resolve(id: &str) -> Option<&'static Lut3d> {
    resolve_with_elapsed(id, Instant::elapsed)
}

fn resolve_with_elapsed(
    id: &str,
    elapsed: impl FnOnce(&Instant) -> Duration,
) -> Option<&'static Lut3d> {
    if !is_valid_id(id) {
        return None;
    }
    let stores = with_registry(|registry| {
        if let Some(table) = registry.interned.get(id) {
            return Err(Some(*table));
        }
        if registry
            .missing
            .get(id)
            .is_some_and(|since| elapsed(since) < MISSING_RECHECK)
        {
            return Err(None);
        }
        Ok((registry.stores.clone(), registry.legacy.clone()))
    });
    let (stores, legacy) = match stores {
        Ok(stores) => stores,
        Err(known) => return known,
    };
    let found = stores
        .iter()
        .find_map(|dir| {
            let entry = LutStore::new(dir.clone()).find_id(id)?;
            load_verified(&entry.path, id)
        })
        .or_else(|| {
            legacy
                .iter()
                .find_map(|dir| load_verified(&dir.join(format!("{id}.cube")), id))
        });
    with_registry(|registry| match found {
        Some(lut) => registry.intern(id, lut),
        None => {
            registry.missing.insert(id.to_owned(), Instant::now());
            None
        }
    })
}

impl Registry {
    fn intern(&mut self, id: &str, lut: Lut3d) -> Option<&'static Lut3d> {
        if let Some(table) = self.interned.get(id) {
            return Some(*table);
        }
        let bytes = lut.bytes();
        if self.interned_bytes + bytes > MAX_INTERNED_BYTES {
            return None;
        }
        self.interned_bytes += bytes;
        self.missing.remove(id);
        let table: &'static Lut3d = Box::leak(Box::new(lut));
        self.interned.insert(id.to_owned(), table);
        Some(table)
    }
}

/// Reads at most [`MAX_CUBE_BYTES`] (+1 to detect more) of `path`.
fn read_bounded(path: &Path) -> Result<Vec<u8>, LutLibraryError> {
    let file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_CUBE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_CUBE_BYTES {
        return Err(LutLibraryError::TooLarge);
    }
    Ok(bytes)
}

fn load_verified(path: &Path, id: &str) -> Option<Lut3d> {
    let bytes = read_bounded(path).ok()?;
    if id_of(&bytes) != id {
        return None;
    }
    Lut3d::parse_cube(&bytes).ok()
}

/// Reads and parses a `.cube` file without importing it (as `pwl render
/// --lut` does), interning its table: its id and table.
pub fn load_file(path: &Path) -> Result<(String, &'static Lut3d), LutLibraryError> {
    let bytes = read_bounded(path)?;
    let lut = Lut3d::parse_cube(&bytes)?;
    let id = id_of(&bytes);
    let table =
        with_registry(|registry| registry.intern(&id, lut)).ok_or(LutLibraryError::TooLarge)?;
    Ok((id, table))
}

fn is_cube(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("cube"))
}

fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

/// What an import did with one file.
#[derive(Clone, Debug, PartialEq)]
pub struct Imported {
    /// The LUT in the store: the new file, or the one already there.
    pub entry: LutEntry,
    /// Whether a file was added (`false`: the store already had it).
    pub added: bool,
}

/// What [`LutStore::migrate_library`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Migration {
    /// LUTs copied into the store, by the name they got there.
    pub moved: Vec<String>,
    /// LUTs the store already had (by fingerprint), by their old name.
    pub already: Vec<String>,
    /// LUTs left in the old folder, by their old name, and why.
    pub failed: Vec<(String, String)>,
    /// Whether the old folder was removed (nothing was left in it).
    pub removed: bool,
}

#[derive(Default, Serialize, Deserialize, PartialEq)]
struct StoreIndex {
    #[serde(default)]
    files: BTreeMap<String, IndexedFile>,
    #[serde(default)]
    inputs: BTreeMap<String, LutInput>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct IndexedFile {
    size: u64,
    seconds: u64,
    nanos: u32,
    id: String,
}

/// A store's folder (see the module documentation).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LutStore {
    dir: PathBuf,
}

impl LutStore {
    /// The store in the per-user data folder `root`: `root/LUTs`.
    pub fn in_dir(root: &Path) -> Self {
        Self::new(root.join(STORE_DIR))
    }

    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Registers the store for rendering ([`register_store`]).
    pub fn register(&self) {
        register_store(self.dir.clone());
    }

    /// Every folder and its LUTs: the store's own files (group "") first,
    /// then each folder, folders and LUTs sorted by name. Empty folders are
    /// listed, so a LUT can be moved into one.
    pub fn folders(&self) -> Vec<LutFolder> {
        let _lock = store_lock();
        self.scan()
    }

    /// Every LUT, in [`Self::folders`] order.
    pub fn entries(&self) -> Vec<LutEntry> {
        self.folders()
            .into_iter()
            .flat_map(|folder| folder.luts)
            .collect()
    }

    /// The first LUT whose file has fingerprint `id`.
    pub fn find_id(&self, id: &str) -> Option<LutEntry> {
        self.entries().into_iter().find(|entry| entry.id == id)
    }

    /// The folder a group's LUTs are in.
    pub fn group_dir(&self, group: &str) -> PathBuf {
        let group = group.trim();
        if group.is_empty() {
            self.dir.clone()
        } else {
            self.dir.join(file_stem_for(group))
        }
    }

    /// Lists the store, hashing only files the index does not know at
    /// their size and modification time. Call with [`STORE`] held.
    fn scan(&self) -> Vec<LutFolder> {
        let mut index = self.read_index();
        let mut seen = BTreeMap::new();
        let mut root = LutFolder {
            group: String::new(),
            luts: Vec::new(),
        };
        let mut groups = Vec::new();
        for item in fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let Some(name) = item.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if is_hidden(&name) {
                continue;
            }
            let path = item.path();
            if path.is_dir() {
                let mut folder = LutFolder {
                    group: name.clone(),
                    luts: Vec::new(),
                };
                for inner in fs::read_dir(&path).into_iter().flatten().flatten() {
                    let Some(file) = inner.file_name().to_str().map(str::to_owned) else {
                        continue;
                    };
                    let inner_path = inner.path();
                    if is_hidden(&file) || !is_cube(&inner_path) || !inner_path.is_file() {
                        continue;
                    }
                    let key = format!("{name}/{file}");
                    if let Some(entry) = self.entry_for(&inner_path, &name, &key, &index, &mut seen)
                    {
                        folder.luts.push(entry);
                    }
                }
                groups.push(folder);
            } else if is_cube(&path)
                && let Some(entry) = self.entry_for(&path, "", &name, &index, &mut seen)
            {
                root.luts.push(entry);
            }
        }
        if seen != index.files {
            index.files = seen;
            self.write_index(&index);
        }
        let mut folders = Vec::new();
        for folder in std::iter::once(root).chain({
            groups.sort_by_key(|folder| folder.group.to_lowercase());
            groups
        }) {
            let mut folder = folder;
            folder
                .luts
                .sort_by_key(|entry| (entry.name.to_lowercase(), entry.name.clone()));
            if !folder.group.is_empty() || !folder.luts.is_empty() {
                folders.push(folder);
            }
        }
        for folder in &mut folders {
            for entry in &mut folder.luts {
                if let Some(input) = index.inputs.get(&entry.id) {
                    entry.input = *input;
                }
            }
        }
        folders
    }

    fn entry_for(
        &self,
        path: &Path,
        group: &str,
        key: &str,
        index: &StoreIndex,
        seen: &mut BTreeMap<String, IndexedFile>,
    ) -> Option<LutEntry> {
        let metadata = fs::metadata(path).ok()?;
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .unwrap_or_default();
        let stamp = |id: String| IndexedFile {
            size: metadata.len(),
            seconds: modified.as_secs(),
            nanos: modified.subsec_nanos(),
            id,
        };
        let id = match index.files.get(key) {
            Some(known) if *known == stamp(known.id.clone()) => known.id.clone(),
            _ => id_of(&read_bounded(path).ok()?),
        };
        seen.insert(key.to_owned(), stamp(id.clone()));
        let name = path.file_stem()?.to_string_lossy().into_owned();
        Some(LutEntry {
            input: LutInput::guess(&name),
            id,
            name,
            group: group.to_owned(),
            path: path.to_owned(),
        })
    }

    fn read_index(&self) -> StoreIndex {
        fs::read(self.dir.join(INDEX))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// The index is a cache: a failed write only costs a hash next time.
    fn write_index(&self, index: &StoreIndex) {
        if let Ok(bytes) = serde_json::to_vec_pretty(index) {
            let _ = files::write_atomically(&self.dir.join(INDEX), &bytes, Flush::Cache);
        }
    }

    fn set_input(&self, id: &str, input: LutInput) {
        let mut index = self.read_index();
        if index.inputs.get(id) != Some(&input) {
            index.inputs.insert(id.to_owned(), input);
            self.write_index(&index);
        }
    }

    /// `dir/<stem>.cube`, or `dir/<stem> N.cube` for the first N from 2
    /// that no file in `dir` uses (case aside, as on macOS).
    fn free_path(dir: &Path, stem: &str, own: Option<&Path>, tried: &[String]) -> PathBuf {
        let mut taken: Vec<String> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|item| own.is_none_or(|own| item.path() != own))
            .filter_map(|item| item.file_name().to_str().map(str::to_lowercase))
            .collect();
        taken.extend(tried.iter().cloned());
        let mut count = 1;
        loop {
            let file = if count == 1 {
                format!("{stem}.cube")
            } else {
                format!("{stem} {count}.cube")
            };
            if !taken.contains(&file.to_lowercase()) {
                return dir.join(file);
            }
            count += 1;
        }
    }

    /// Writes `bytes` (fingerprint `id`) into `group` under `name` (or the
    /// next free "name N"), on the disk before it returns, and checks the
    /// copy's fingerprint. Call with [`STORE`] held.
    fn add(
        &self,
        bytes: &[u8],
        id: &str,
        name: &str,
        group: &str,
        input: LutInput,
    ) -> Result<LutEntry, LutLibraryError> {
        self.add_with(bytes, id, name, group, input, |_| {})
    }

    /// [`Self::add`], calling `before_place` with each name chosen just
    /// before the copy is placed there (tests use it to race another
    /// process).
    fn add_with(
        &self,
        bytes: &[u8],
        id: &str,
        name: &str,
        group: &str,
        input: LutInput,
        mut before_place: impl FnMut(&Path),
    ) -> Result<LutEntry, LutLibraryError> {
        let dir = self.group_dir(group);
        fs::create_dir_all(&dir)?;
        // The store lock is per process: another app instance may add to
        // the same folder at once. So the copy is written and checked under
        // a name of this call's own, then linked into a free name, which
        // fails rather than replacing a file that appeared meanwhile. Only
        // that temporary file is ever removed.
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let temp = dir.join(format!(
            ".{}.{}.{}.tmp",
            &id[..id.len().min(16)],
            std::process::id(),
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let placed = (|| {
            {
                use std::io::Write;
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&temp)?;
                file.write_all(bytes)?;
                file.sync_all()?;
            }
            if id_of(&read_bounded(&temp)?) != id {
                return Err(LutLibraryError::Io(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the copy does not match the original's fingerprint",
                )));
            }
            let stem = file_stem_for(name);
            // A name the disk refuses counts as taken even when the listing
            // does not show it: APFS treats a name's NFC and NFD forms as one.
            let mut tried = Vec::new();
            for _ in 0..MAX_PLACE_ATTEMPTS {
                let path = Self::free_path(&dir, &stem, Some(&temp), &tried);
                before_place(&path);
                match fs::hard_link(&temp, &path) {
                    Ok(()) => {
                        if let Ok(folder) = fs::File::open(&dir) {
                            let _ = folder.sync_all();
                        }
                        return Ok(path);
                    }
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        if let Some(file) = path.file_name().and_then(|file| file.to_str()) {
                            tried.push(file.to_lowercase());
                        }
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            Err(LutLibraryError::Io(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "no free name for the LUT",
            )))
        })();
        let _ = fs::remove_file(&temp);
        let path = placed?;
        self.set_input(id, input);
        let name = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok(LutEntry {
            id: id.to_owned(),
            name,
            group: if dir == self.dir {
                String::new()
            } else {
                file_stem_for(group)
            },
            input,
            path,
        })
    }

    /// Imports the `.cube` file at `source` into `group` ("" for the store's
    /// own folder): validates it and copies it in under its file name (the
    /// next free "Name 2" if another file has that name). A LUT the store
    /// already has (by fingerprint) is not copied again.
    pub fn import(&self, source: &Path, group: &str) -> Result<Imported, LutLibraryError> {
        let bytes = read_bounded(source)?;
        let lut = Lut3d::parse_cube(&bytes)?;
        let id = id_of(&bytes);
        let name = source
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| id[..12].to_owned());
        let imported = {
            let _lock = store_lock();
            let known = self
                .scan()
                .into_iter()
                .flat_map(|folder| folder.luts)
                .find(|entry| entry.id == id);
            match known {
                Some(entry) => Imported {
                    entry,
                    added: false,
                },
                None => Imported {
                    entry: self.add(&bytes, &id, &name, group, LutInput::guess(&name))?,
                    added: true,
                },
            }
        };
        with_registry(|registry| {
            if !registry.stores.contains(&self.dir) {
                registry.stores.push(self.dir.clone());
            }
            registry.intern(&id, lut);
        });
        Ok(imported)
    }

    /// Imports every `.cube` file in `folder` (to [`MAX_IMPORT_DEPTH`],
    /// symlinks not followed), each into a group named after the folder it
    /// is in. Each file's outcome, in path order.
    pub fn import_folder(
        &self,
        folder: &Path,
    ) -> Vec<(PathBuf, Result<Imported, LutLibraryError>)> {
        let mut found = Vec::new();
        collect_cubes(folder, 0, &mut found);
        found.sort();
        found.truncate(MAX_IMPORT_FILES);
        found
            .into_iter()
            .map(|path| {
                let group = path
                    .parent()
                    .and_then(Path::file_name)
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let outcome = self.import(&path, &group);
                (path, outcome)
            })
            .collect()
    }

    /// Renames `entry` to `name` and moves it to `group` (when given). Its
    /// fingerprint is unchanged, so photos and presets that use it still
    /// do. Refuses a name another file in that folder has.
    pub fn rename(
        &self,
        entry: &LutEntry,
        name: &str,
        group: Option<&str>,
    ) -> Result<LutEntry, LutLibraryError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(LutLibraryError::EmptyName);
        }
        let _lock = store_lock();
        let group = group.unwrap_or(&entry.group);
        let dir = self.group_dir(group);
        let stem = file_stem_for(name);
        let target = dir.join(format!("{stem}.cube"));
        let taken = fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|item| item.path() != entry.path)
            .filter_map(|item| item.file_name().to_str().map(str::to_owned))
            .any(|file| same_name(&file, &format!("{stem}.cube")));
        if taken {
            return Err(LutLibraryError::Exists {
                name: stem,
                group: if dir == self.dir {
                    String::new()
                } else {
                    file_stem_for(group)
                },
            });
        }
        fs::create_dir_all(&dir)?;
        if same_name(&entry.path.to_string_lossy(), &target.to_string_lossy()) {
            // A change of case only: the same file.
            fs::rename(&entry.path, &target)?;
        } else {
            // Linked first, so a file another app instance put there
            // meanwhile is never replaced.
            match fs::hard_link(&entry.path, &target) {
                Ok(()) => fs::remove_file(&entry.path)?,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    return Err(LutLibraryError::Exists {
                        name: stem,
                        group: if dir == self.dir {
                            String::new()
                        } else {
                            file_stem_for(group)
                        },
                    });
                }
                Err(error) => return Err(error.into()),
            }
        }
        let renamed = self
            .scan()
            .into_iter()
            .flat_map(|folder| folder.luts)
            .find(|other| other.path == target);
        renamed.ok_or_else(|| {
            LutLibraryError::Io(io::Error::new(
                io::ErrorKind::NotFound,
                "the renamed LUT is not in the store",
            ))
        })
    }

    /// Copies `entry` in its folder under the next free name ("Name 2").
    pub fn duplicate(&self, entry: &LutEntry) -> Result<LutEntry, LutLibraryError> {
        let bytes = read_bounded(&entry.path)?;
        let id = id_of(&bytes);
        let _lock = store_lock();
        self.add(&bytes, &id, &entry.name, &entry.group, entry.input)
    }

    /// Deletes `entry`'s file. When no other file has its fingerprint, the
    /// LUT is missing from then on for the photos and presets using it.
    pub fn delete(&self, entry: &LutEntry) -> Result<(), LutLibraryError> {
        let last = {
            let _lock = store_lock();
            fs::remove_file(&entry.path)?;
            !self
                .scan()
                .into_iter()
                .flat_map(|folder| folder.luts)
                .any(|other| other.id == entry.id)
        };
        if last {
            forget(&entry.id);
        }
        Ok(())
    }

    /// Makes an empty folder (a group) for LUTs to be moved into.
    pub fn create_group(&self, group: &str) -> Result<String, LutLibraryError> {
        if group.trim().is_empty() {
            return Err(LutLibraryError::EmptyName);
        }
        let dir = self.group_dir(group);
        fs::create_dir_all(&dir)?;
        Ok(file_stem_for(group))
    }

    /// Each LUT's names by fingerprint (several when it was duplicated).
    pub fn names_by_id(&self) -> HashMap<String, Vec<String>> {
        let mut names: HashMap<String, Vec<String>> = HashMap::new();
        for entry in self.entries() {
            names.entry(entry.id).or_default().push(entry.name);
        }
        names
    }

    /// Moves a pre-#368 LUT library (`<catalog>.luts`, or the presets'
    /// `Preset LUTs`) into the store's own folder. Each LUT is copied under
    /// its name (the next free "Name 2" when another file has it), on the
    /// disk and checked against its fingerprint, and only then removed from
    /// the old folder; a LUT the store already has is removed from the old
    /// folder at once. A LUT that cannot be read, does not match its
    /// fingerprint or cannot be copied stays where it is and is reported,
    /// so running it again retries it. The old folder goes once nothing of
    /// it is left.
    pub fn migrate_library(&self, legacy: &Path) -> Migration {
        let mut migration = Migration::default();
        if !legacy.is_dir() {
            return migration;
        }
        let manifest = read_legacy_manifest(legacy);
        let mut ids: Vec<String> = fs::read_dir(legacy)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|item| {
                let name = item.file_name().into_string().ok()?;
                let id = name.strip_suffix(".cube")?;
                is_valid_id(id).then(|| id.to_owned())
            })
            .collect();
        ids.sort();
        let _lock = store_lock();
        let mut known: std::collections::HashSet<String> = self
            .scan()
            .into_iter()
            .flat_map(|folder| folder.luts)
            .map(|entry| entry.id)
            .collect();
        for id in ids {
            let source = legacy.join(format!("{id}.cube"));
            let (name, input) = manifest
                .luts
                .iter()
                .find(|entry| entry.id == id)
                .map(|entry| (entry.name.clone(), entry.input))
                .unwrap_or_else(|| (id[..12].to_owned(), LutInput::Display));
            let bytes = match read_bounded(&source) {
                Ok(bytes) => bytes,
                Err(error) => {
                    migration.failed.push((name, error.to_string()));
                    continue;
                }
            };
            if id_of(&bytes) != id {
                migration
                    .failed
                    .push((name, "the file does not match its fingerprint".to_owned()));
                continue;
            }
            if known.contains(&id) {
                if let Err(error) = fs::remove_file(&source) {
                    migration.failed.push((name, error.to_string()));
                } else {
                    migration.already.push(name);
                }
                continue;
            }
            match self.add(&bytes, &id, &name, "", input) {
                Ok(entry) => {
                    known.insert(id.clone());
                    match fs::remove_file(&source) {
                        Ok(()) => migration.moved.push(entry.name),
                        Err(error) => migration.failed.push((name, error.to_string())),
                    }
                }
                Err(error) => migration.failed.push((name, error.to_string())),
            }
        }
        if !migration.failed.is_empty() {
            // What is left there still renders until a later run moves it.
            register_legacy(legacy);
        } else {
            let left = fs::read_dir(legacy)
                .into_iter()
                .flatten()
                .flatten()
                .any(|item| {
                    let name = item.file_name();
                    name != LEGACY_MANIFEST && !name.to_string_lossy().starts_with('.')
                });
            if !left {
                let _ = fs::remove_dir_all(legacy);
                migration.removed = !legacy.exists();
            }
        }
        migration
    }
}

/// A LUT just renamed or moved in the store: its fingerprint, its old
/// name and its new one.
#[derive(Clone, Copy, Debug)]
pub struct Renamed<'a> {
    pub id: &'a str,
    pub from: &'a str,
    pub to: &'a str,
}

/// The name a stored reference to LUT `id` named `current` (in a photo or
/// a preset) should have now: the new name if it named the LUT just
/// renamed; else, when no file in the store has its name any more (it was
/// renamed while this catalog was closed), the first name the store has
/// for that fingerprint (`names`, from [`LutStore::names_by_id`]); else
/// `None`, to keep it. A reference to a LUT the store lacks keeps its name.
pub fn pick_name(
    names: &HashMap<String, Vec<String>>,
    renamed: Option<Renamed<'_>>,
    id: &str,
    current: &str,
) -> Option<String> {
    if let Some(renamed) = renamed
        && renamed.id == id
        && renamed.from == current
    {
        return Some(renamed.to.to_owned());
    }
    let known = names.get(id)?;
    if known.iter().any(|name| name == current) {
        None
    } else {
        known.first().cloned()
    }
}

fn collect_cubes(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    if found.len() >= MAX_IMPORT_FILES {
        return;
    }
    for item in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = item.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(kind) = item.file_type() else {
            continue;
        };
        let path = item.path();
        if kind.is_dir() && depth < MAX_IMPORT_DEPTH {
            collect_cubes(&path, depth + 1, found);
        } else if kind.is_file() && is_cube(&path) {
            found.push(path);
        }
    }
}

#[derive(Default, Deserialize)]
struct LegacyManifest {
    #[serde(default)]
    luts: Vec<LegacyEntry>,
}

#[derive(Clone, Deserialize)]
struct LegacyEntry {
    id: String,
    name: String,
    #[serde(default)]
    input: LutInput,
}

fn read_legacy_manifest(dir: &Path) -> LegacyManifest {
    fs::read(dir.join(LEGACY_MANIFEST))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Writes a pre-#368 library (`<id>.cube` files and `luts.json`), as
/// older builds did: for tests and the control demo of the migration.
pub fn write_legacy_library(
    dir: &Path,
    luts: &[(&str, &[u8], LutInput)],
) -> io::Result<Vec<String>> {
    fs::create_dir_all(dir)?;
    let mut entries = Vec::new();
    let mut ids = Vec::new();
    for (name, bytes, input) in luts {
        let id = id_of(bytes);
        fs::write(dir.join(format!("{id}.cube")), bytes)?;
        entries.push(serde_json::json!({"id": id, "name": name, "input": input}));
        ids.push(id);
    }
    fs::write(
        dir.join(LEGACY_MANIFEST),
        serde_json::to_vec_pretty(&serde_json::json!({ "luts": entries }))?,
    )?;
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "pwl-luts-{name}-{}-{:?}",
            std::process::id(),
            Instant::now()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn cube(title: &str, scale: f32) -> String {
        Lut3d::from_fn(3, |[r, g, b]| [b * scale, g, r])
            .expect("lut")
            .with_title(title)
            .to_cube()
    }

    fn names(store: &LutStore) -> Vec<(String, String)> {
        store
            .entries()
            .into_iter()
            .map(|entry| (entry.group, entry.name))
            .collect()
    }

    #[test]
    fn the_legacy_library_sits_next_to_the_catalog() {
        assert_eq!(
            library_dir_for(Path::new("/photos/main.pwlcat")),
            Path::new("/photos/main.pwlcat.luts")
        );
    }

    #[test]
    fn import_copies_by_content_and_survives_the_original() {
        let root = temp_dir("import");
        let store = LutStore::in_dir(&root);
        let source = root.join("Teal F-Log2 Look.cube");
        let text = cube("import-test", 0.9);
        fs::write(&source, &text).expect("write");

        let imported = store.import(&source, "").expect("import");
        assert!(imported.added);
        let entry = imported.entry;
        assert_eq!(entry.id, id_of(text.as_bytes()));
        assert_eq!(entry.name, "Teal F-Log2 Look");
        assert_eq!(entry.input, LutInput::FLog2);
        assert_eq!(entry.path, root.join("LUTs/Teal F-Log2 Look.cube"));

        fs::remove_file(&source).expect("remove original");
        assert_eq!(resolve(&entry.id).expect("resolves").size(), 3);

        // The same content again is the same LUT, under its first name.
        let again = root.join("renamed.cube");
        fs::write(&again, &text).expect("write");
        let second = store.import(&again, "Other").expect("reimport");
        assert!(!second.added);
        assert_eq!(second.entry, entry);
        assert_eq!(store.entries(), vec![entry]);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_different_file_with_the_same_name_is_kept_apart() {
        let root = temp_dir("same-name");
        let store = LutStore::in_dir(&root);
        let first = root.join("a/Look.cube");
        let second = root.join("b/Look.cube");
        fs::create_dir_all(first.parent().unwrap()).unwrap();
        fs::create_dir_all(second.parent().unwrap()).unwrap();
        fs::write(&first, cube("same-name-1", 0.8)).unwrap();
        fs::write(&second, cube("same-name-2", 0.7)).unwrap();
        let one = store.import(&first, "").unwrap().entry;
        let two = store.import(&second, "").unwrap().entry;
        assert_eq!((one.name.as_str(), two.name.as_str()), ("Look", "Look 2"));
        assert_ne!(one.id, two.id);
        assert_eq!(store.find_id(&one.id).unwrap().name, "Look");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_file_another_instance_places_meanwhile_is_never_replaced() {
        let root = temp_dir("race");
        let store = LutStore::in_dir(&root);
        let mine = cube("race-mine", 0.8);
        let theirs = cube("race-theirs", 0.6);
        let id = id_of(mine.as_bytes());
        let _lock = store_lock();
        // Another app instance writes its "Look.cube" between this add
        // choosing the name and placing the copy there.
        let mut raced = false;
        let entry = store
            .add_with(
                mine.as_bytes(),
                &id,
                "Look",
                "",
                LutInput::Display,
                |path| {
                    if !raced {
                        raced = true;
                        fs::write(path, &theirs).unwrap();
                    }
                },
            )
            .unwrap();
        assert_eq!(entry.name, "Look 2");
        assert_eq!(
            fs::read_to_string(root.join(STORE_DIR).join("Look.cube")).unwrap(),
            theirs
        );
        assert_eq!(fs::read_to_string(&entry.path).unwrap(), mine);
        // No temporary file is left behind.
        let hidden = fs::read_dir(root.join(STORE_DIR))
            .unwrap()
            .flatten()
            .filter(|item| item.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(hidden, 0);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_name_the_disk_treats_as_taken_gets_the_next_number() {
        let root = temp_dir("nfd");
        let store = LutStore::in_dir(&root);
        let dir = root.join(STORE_DIR);
        fs::create_dir_all(&dir).unwrap();
        // "Café" decomposed (NFD) on the disk; the add asks for it composed
        // (NFC). APFS treats the two as one name, the listing does not.
        let theirs = cube("nfd-theirs", 0.6);
        let decomposed = dir.join("Cafe\u{301}.cube");
        fs::write(&decomposed, &theirs).unwrap();
        let mine = cube("nfc-mine", 0.8);
        let id = id_of(mine.as_bytes());
        let _lock = store_lock();
        let entry = store
            .add(mine.as_bytes(), &id, "Caf\u{e9}", "", LutInput::Display)
            .unwrap();
        assert_eq!(fs::read_to_string(&decomposed).unwrap(), theirs);
        assert_eq!(fs::read_to_string(&entry.path).unwrap(), mine);
        if cfg!(target_os = "macos") {
            assert_eq!(entry.name, "Caf\u{e9} 2");
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn invalid_files_are_not_imported() {
        let root = temp_dir("invalid");
        let store = LutStore::in_dir(&root);
        let source = root.join("one-d.cube");
        fs::write(&source, "LUT_1D_SIZE 2\n0 0 0\n1 1 1\n").expect("write");
        assert!(matches!(
            store.import(&source, ""),
            Err(LutLibraryError::Lut(LutError::OneDimensional))
        ));
        assert!(store.entries().is_empty());
        assert!(store.import(&root.join("absent.cube"), "").is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_missing_lut_resolves_again_when_its_file_returns() {
        let root = temp_dir("missing");
        let store = LutStore::in_dir(&root);
        fs::create_dir_all(store.dir()).expect("dir");
        store.register();
        let text = cube("missing-test", 0.5);
        let id = id_of(text.as_bytes());
        assert!(resolve(&id).is_none());
        fs::write(store.dir().join("Any Name.cube"), &text).expect("write");
        assert!(resolve_with_elapsed(&id, |_| MISSING_RECHECK - Duration::from_nanos(1)).is_none());
        assert_eq!(
            resolve_with_elapsed(&id, |_| MISSING_RECHECK)
                .expect("back")
                .size(),
            3
        );
        assert!(resolve("not-an-id").is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn an_explicit_recheck_looks_for_a_missing_lut_immediately() {
        let root = temp_dir("recheck");
        let store = LutStore::in_dir(&root);
        fs::create_dir_all(store.dir()).expect("dir");
        store.register();
        let text = cube("recheck-test", 0.5);
        let id = id_of(text.as_bytes());
        assert!(resolve(&id).is_none());
        fs::write(store.dir().join("Look.cube"), &text).expect("write");
        assert!(resolve_with_elapsed(&id, |_| Duration::ZERO).is_none());
        recheck_missing();
        assert!(resolve_with_elapsed(&id, |_| Duration::ZERO).is_some());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn renaming_and_moving_keep_the_fingerprint() {
        let root = temp_dir("rename");
        let store = LutStore::in_dir(&root);
        let source = root.join("Warm.cube");
        fs::write(&source, cube("rename-test", 0.6)).unwrap();
        fs::write(root.join("Cold.cube"), cube("rename-other", 0.4)).unwrap();
        let warm = store.import(&source, "").unwrap().entry;
        store.import(&root.join("Cold.cube"), "").unwrap();

        let moved = store.rename(&warm, "Sunny", Some("Film")).unwrap();
        assert_eq!(
            (moved.group.as_str(), moved.name.as_str()),
            ("Film", "Sunny")
        );
        assert_eq!(moved.id, warm.id);
        assert!(!warm.path.exists());
        assert!(matches!(
            store.rename(&moved, "cold", Some("")),
            Err(LutLibraryError::Exists { .. })
        ));
        assert!(matches!(
            store.rename(&moved, "  ", None),
            Err(LutLibraryError::EmptyName)
        ));
        // A case-only rename is allowed.
        let sunny = store.rename(&moved, "SUNNY", None).unwrap();
        assert_eq!(sunny.name, "SUNNY");

        let copy = store.duplicate(&sunny).unwrap();
        assert_eq!(
            (copy.name.as_str(), copy.id.as_str()),
            ("SUNNY 2", sunny.id.as_str())
        );
        assert_eq!(
            names(&store),
            vec![
                (String::new(), "Cold".to_owned()),
                ("Film".to_owned(), "SUNNY".to_owned()),
                ("Film".to_owned(), "SUNNY 2".to_owned()),
            ]
        );
        assert_eq!(store.names_by_id()[&sunny.id].len(), 2);

        // Deleting one copy keeps the LUT; deleting the last makes it missing.
        store.delete(&copy).unwrap();
        recheck_missing();
        assert!(resolve(&sunny.id).is_some());
        store.delete(&sunny).unwrap();
        assert!(resolve(&sunny.id).is_none());
        assert!(store.folders().iter().any(|folder| folder.group == "Film"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_folder_imports_into_groups_named_after_its_folders() {
        let root = temp_dir("folder");
        let store = LutStore::in_dir(&root);
        let pack = root.join("Pack");
        fs::create_dir_all(pack.join("Warm")).unwrap();
        fs::write(pack.join("Base.cube"), cube("folder-1", 0.3)).unwrap();
        fs::write(pack.join("Warm/Gold.cube"), cube("folder-2", 0.2)).unwrap();
        fs::write(pack.join("notes.txt"), "not a LUT").unwrap();
        let outcomes = store.import_folder(&pack);
        assert_eq!(outcomes.len(), 2);
        assert!(outcomes.iter().all(|(_, outcome)| outcome.is_ok()));
        assert_eq!(
            names(&store),
            vec![
                ("Pack".to_owned(), "Base".to_owned()),
                ("Warm".to_owned(), "Gold".to_owned()),
            ]
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn the_index_caches_fingerprints_and_notices_a_changed_file() {
        let root = temp_dir("index");
        let store = LutStore::in_dir(&root);
        fs::create_dir_all(store.dir()).unwrap();
        let path = store.dir().join("Look.cube");
        let first = cube("index-1", 0.1);
        fs::write(&path, &first).unwrap();
        assert_eq!(store.entries()[0].id, id_of(first.as_bytes()));
        assert!(store.dir().join(INDEX).is_file());
        let second = cube("index-2-longer", 0.2);
        fs::write(&path, &second).unwrap();
        assert_eq!(store.entries()[0].id, id_of(second.as_bytes()));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_legacy_library_moves_in_only_once_each_copy_is_verified() {
        let root = temp_dir("migrate");
        let store = LutStore::in_dir(&root);
        // The store already has a different file named "Teal" and the same
        // content as the legacy "Known".
        fs::create_dir_all(store.dir()).unwrap();
        fs::write(store.dir().join("Teal.cube"), cube("migrate-other", 0.9)).unwrap();
        let known = cube("migrate-known", 0.8);
        fs::write(store.dir().join("Known Here.cube"), &known).unwrap();

        let legacy = root.join("cat.pwlcat.luts");
        let teal = cube("migrate-teal", 0.7);
        let broken = cube("migrate-broken", 0.6);
        let ids = write_legacy_library(
            &legacy,
            &[
                ("Teal", teal.as_bytes(), LutInput::FLog),
                ("Known", known.as_bytes(), LutInput::Display),
                ("Broken", broken.as_bytes(), LutInput::Display),
            ],
        )
        .unwrap();
        // A file that no longer matches its fingerprint stays and is reported.
        fs::write(legacy.join(format!("{}.cube", ids[2])), "corrupted").unwrap();

        let migration = store.migrate_library(&legacy);
        assert_eq!(migration.moved, vec!["Teal 2".to_owned()]);
        assert_eq!(migration.already, vec!["Known".to_owned()]);
        assert_eq!(migration.failed.len(), 1);
        assert_eq!(migration.failed[0].0, "Broken");
        assert!(!migration.removed);
        assert!(legacy.join(format!("{}.cube", ids[2])).is_file(), "kept");
        assert!(!legacy.join(format!("{}.cube", ids[0])).exists(), "moved");
        let moved = store.find_id(&ids[0]).unwrap();
        assert_eq!(
            (moved.name.as_str(), moved.input),
            ("Teal 2", LutInput::FLog)
        );
        assert_eq!(
            store.find_id(&id_of("corrupted".as_bytes())),
            None,
            "a corrupt file is never copied"
        );

        // Mended, a second run moves the rest and removes the folder; a
        // third finds nothing to do.
        fs::write(legacy.join(format!("{}.cube", ids[2])), &broken).unwrap();
        let again = store.migrate_library(&legacy);
        assert_eq!(again.moved, vec!["Broken".to_owned()]);
        assert!(again.failed.is_empty());
        assert!(again.removed && !legacy.exists());
        assert_eq!(store.migrate_library(&legacy), Migration::default());
        let ids_in_store: HashSet<String> =
            store.entries().into_iter().map(|entry| entry.id).collect();
        assert!(ids.iter().all(|id| ids_in_store.contains(id)));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    #[cfg(unix)]
    fn a_lut_whose_copy_failed_still_renders_from_its_old_folder() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_dir("migrate-fails");
        let store = LutStore::in_dir(&root);
        let legacy = root.join("cat.pwlcat.luts");
        let look = cube("migrate-fails-look", 0.75);
        let ids =
            write_legacy_library(&legacy, &[("Look", look.as_bytes(), LutInput::Display)]).unwrap();
        // The store's folder cannot be written to, so the copy fails.
        fs::create_dir_all(store.dir()).unwrap();
        fs::set_permissions(store.dir(), fs::Permissions::from_mode(0o555)).unwrap();
        store.register();
        let migration = store.migrate_library(&legacy);
        fs::set_permissions(store.dir(), fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(migration.failed.len(), 1, "{migration:?}");
        assert!(legacy.join(format!("{}.cube", ids[0])).is_file(), "kept");
        let resolved = resolve(&ids[0]).expect("still resolves");
        assert!(*resolved == Lut3d::parse_cube(look.as_bytes()).unwrap());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_reference_takes_the_new_name_or_the_store_s_when_its_own_is_gone() {
        let id = "ab".repeat(32);
        let names = HashMap::from([(id.clone(), vec!["Sunny".to_owned(), "Sunny 2".to_owned()])]);
        let renamed = Renamed {
            id: &id,
            from: "Warm",
            to: "Sunny",
        };
        assert_eq!(
            pick_name(&names, Some(renamed), &id, "Warm").as_deref(),
            Some("Sunny")
        );
        assert_eq!(
            pick_name(&names, None, &id, "Sunny 2"),
            None,
            "a duplicate's name"
        );
        assert_eq!(
            pick_name(&names, None, &id, "Gone").as_deref(),
            Some("Sunny")
        );
        assert_eq!(pick_name(&names, None, &"cd".repeat(32), "Elsewhere"), None);
    }

    #[test]
    fn oversized_files_are_refused_before_parsing() {
        let root = temp_dir("oversized");
        let source = root.join("huge.cube");
        let file = fs::File::create(&source).expect("create");
        file.set_len(MAX_CUBE_BYTES as u64 + 1).expect("size");
        assert!(matches!(load_file(&source), Err(LutLibraryError::TooLarge)));
        let _ = fs::remove_dir_all(root);
    }
}
