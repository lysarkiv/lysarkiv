//! The catalog's LUT library (#81).
//!
//! Importing a `.cube` file copies it into a folder the catalog owns,
//! `<catalog>.luts/`, as `<sha256>.cube`, and records the name it was
//! imported under in `luts.json` there. Photos reference a LUT by that
//! hash ([`crate::LutAdjustments::id`]), so moving, renaming or deleting
//! the original never changes a photo, and two catalogs (or two imports of
//! the same file) share nothing but the content.
//!
//! Rendering resolves an id through a process-wide registry of library
//! folders ([`register_library`]). A table is parsed once and interned for
//! the life of the process, because [`image_domain::EditParameters`] is
//! `Copy` and carries the table by `&'static` reference; the interned bytes
//! are capped ([`MAX_INTERNED_BYTES`]), so a session cannot grow without
//! bound. A file that is missing (or fails its hash) resolves to `None` and
//! is looked for again at most every [`MISSING_RECHECK`], so a photo whose
//! LUT comes back renders with it again without the cost of a file system
//! lookup on every render.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use image_domain::{Lut3d, LutError, LutInput, MAX_CUBE_BYTES};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// How long a LUT found missing stays missing before it is looked for again.
pub const MISSING_RECHECK: Duration = Duration::from_secs(2);

/// The most table memory interned in one process (about 75 LUTs of the
/// largest size, 65³).
pub const MAX_INTERNED_BYTES: usize = 256 * 1024 * 1024;

const MANIFEST: &str = "luts.json";

/// The LUT library folder of the catalog at `catalog`: `<catalog>.luts`
/// next to it.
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

/// A LUT in a library.
#[derive(Clone, Debug, PartialEq)]
pub struct LutEntry {
    pub id: String,
    /// The name it was imported under (the file stem).
    pub name: String,
    /// The input encoding guessed from its name at import (#81), which
    /// choosing it applies.
    pub input: LutInput,
    /// Whether its file is in the library.
    pub present: bool,
}

#[derive(Debug)]
pub enum LutLibraryError {
    Io(io::Error),
    Lut(LutError),
    TooLarge,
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

#[derive(Default, Serialize, Deserialize)]
struct Manifest {
    #[serde(default)]
    luts: Vec<ManifestEntry>,
}

#[derive(Clone, Serialize, Deserialize)]
struct ManifestEntry {
    id: String,
    name: String,
    #[serde(default)]
    input: LutInput,
}

#[derive(Default)]
struct Registry {
    libraries: Vec<PathBuf>,
    interned: HashMap<String, &'static Lut3d>,
    interned_bytes: usize,
    missing: HashMap<String, Instant>,
}

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

fn registry() -> MutexGuard<'static, Option<Registry>> {
    REGISTRY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn with_registry<T>(f: impl FnOnce(&mut Registry) -> T) -> T {
    let mut guard = registry();
    f(guard.get_or_insert_with(Registry::default))
}

/// Adds `dir` to the folders LUT ids resolve in (idempotent). Ids are
/// content hashes, so several libraries never disagree about an id.
pub fn register_library(dir: impl Into<PathBuf>) {
    let dir = dir.into();
    with_registry(|registry| {
        if !registry.libraries.contains(&dir) {
            registry.libraries.push(dir);
        }
        registry.missing.clear();
    });
}

/// Forgets every missing LUT, so the next [`resolve`] looks again.
pub fn recheck_missing() {
    with_registry(|registry| registry.missing.clear());
}

/// The table of LUT `id`, from memory or the first registered library that
/// has it intact; `None` if no library does (or the memory cap is reached).
pub fn resolve(id: &str) -> Option<&'static Lut3d> {
    if !is_valid_id(id) {
        return None;
    }
    with_registry(|registry| {
        if let Some(table) = registry.interned.get(id) {
            return Some(*table);
        }
        if registry
            .missing
            .get(id)
            .is_some_and(|since| since.elapsed() < MISSING_RECHECK)
        {
            return None;
        }
        let found = registry
            .libraries
            .iter()
            .find_map(|dir| load_verified(&dir.join(format!("{id}.cube")), id));
        match found {
            Some(lut) => registry.intern(id, lut),
            None => {
                registry.missing.insert(id.to_owned(), Instant::now());
                None
            }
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

/// Imports the `.cube` file at `source` into the library `dir`: validates
/// it, copies it in as `<id>.cube` and records its name. Importing a LUT
/// the library already has keeps the name it has. Returns its entry.
pub fn import(dir: &Path, source: &Path) -> Result<LutEntry, LutLibraryError> {
    let bytes = read_bounded(source)?;
    let lut = Lut3d::parse_cube(&bytes)?;
    let id = id_of(&bytes);
    let name = source
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| id[..12].to_owned());
    let name: String = name
        .chars()
        .take(crate::LutAdjustments::MAX_NAME_CHARS)
        .collect();
    // One import at a time, so the manifest is never written concurrently.
    let mut guard = registry();
    let registry = guard.get_or_insert_with(Registry::default);
    fs::create_dir_all(dir)?;
    let target = dir.join(format!("{id}.cube"));
    if load_verified(&target, &id).is_none() {
        let partial = dir.join(format!(".{id}.cube.partial"));
        fs::write(&partial, &bytes)?;
        fs::rename(&partial, &target)?;
    }
    let mut manifest = read_manifest(dir);
    let entry = match manifest.luts.iter().find(|entry| entry.id == id) {
        Some(entry) => entry.clone(),
        None => {
            let entry = ManifestEntry {
                id: id.clone(),
                input: LutInput::guess(&name),
                name,
            };
            manifest.luts.push(entry.clone());
            write_manifest(dir, &manifest)?;
            entry
        }
    };
    if !registry.libraries.iter().any(|known| known == dir) {
        registry.libraries.push(dir.to_owned());
    }
    registry.intern(&id, lut);
    Ok(LutEntry {
        id: entry.id,
        name: entry.name,
        input: entry.input,
        present: true,
    })
}

/// Copies LUT `id` from library `from` into library `to` under `name` and
/// `input` (#188: a preset's LUT onto the presets' LUT shelf when it is
/// saved, and from the shelf into a catalog's library when it is applied).
/// The file must hash to `id`. A LUT `to` already has keeps its name and
/// input there, so the copy is idempotent. Unlike [`import`] it does not
/// register `to` for rendering: [`register_library`] does that for a
/// catalog's library.
pub fn copy_lut(
    from: &Path,
    to: &Path,
    id: &str,
    name: &str,
    input: LutInput,
) -> Result<LutEntry, LutLibraryError> {
    if !is_valid_id(id) {
        return Err(LutLibraryError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{id} is not a LUT id"),
        )));
    }
    let bytes = read_bounded(&from.join(format!("{id}.cube")))?;
    if id_of(&bytes) != id {
        return Err(LutLibraryError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: the file does not match its id", from.display()),
        )));
    }
    Lut3d::parse_cube(&bytes)?;
    let name: String = name
        .chars()
        .take(crate::LutAdjustments::MAX_NAME_CHARS)
        .collect();
    // One write at a time, so the manifest is never written concurrently.
    let _guard = registry();
    fs::create_dir_all(to)?;
    let target = to.join(format!("{id}.cube"));
    if load_verified(&target, id).is_none() {
        let partial = to.join(format!(".{id}.cube.partial"));
        fs::write(&partial, &bytes)?;
        fs::rename(&partial, &target)?;
    }
    let mut manifest = read_manifest(to);
    let entry = match manifest.luts.iter().find(|entry| entry.id == id) {
        Some(entry) => entry.clone(),
        None => {
            let entry = ManifestEntry {
                id: id.to_owned(),
                name,
                input,
            };
            manifest.luts.push(entry.clone());
            write_manifest(to, &manifest)?;
            entry
        }
    };
    Ok(LutEntry {
        id: entry.id,
        name: entry.name,
        input: entry.input,
        present: true,
    })
}

/// Whether library `dir` holds LUT `id`'s file (by name, not by hash).
pub fn has_lut(dir: &Path, id: &str) -> bool {
    is_valid_id(id) && dir.join(format!("{id}.cube")).is_file()
}

/// The LUTs of library `dir`, in import order: those in its manifest, then
/// any other `<id>.cube` file in it (named by a short id).
pub fn list(dir: &Path) -> Vec<LutEntry> {
    let manifest = read_manifest(dir);
    let mut entries: Vec<LutEntry> = manifest
        .luts
        .into_iter()
        .filter(|entry| is_valid_id(&entry.id))
        .map(|entry| LutEntry {
            present: dir.join(format!("{}.cube", entry.id)).is_file(),
            id: entry.id,
            name: entry.name,
            input: entry.input,
        })
        .collect();
    let mut strays: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|file| {
            let name = file.file_name().into_string().ok()?;
            let id = name.strip_suffix(".cube")?;
            is_valid_id(id).then(|| id.to_owned())
        })
        .filter(|id| !entries.iter().any(|entry| &entry.id == id))
        .collect();
    strays.sort();
    entries.extend(strays.into_iter().map(|id| LutEntry {
        name: id[..12].to_owned(),
        input: LutInput::Display,
        present: true,
        id,
    }));
    entries
}

fn read_manifest(dir: &Path) -> Manifest {
    fs::read(dir.join(MANIFEST))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write_manifest(dir: &Path, manifest: &Manifest) -> io::Result<()> {
    let partial = dir.join(format!(".{MANIFEST}.partial"));
    fs::write(&partial, serde_json::to_vec_pretty(manifest)?)?;
    fs::rename(partial, dir.join(MANIFEST))
}

#[cfg(test)]
mod tests {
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

    fn swap_lut(size: usize) -> String {
        Lut3d::from_fn(size, |[r, g, b]| [b, g, r])
            .expect("lut")
            .with_title("swap")
            .to_cube()
    }

    #[test]
    fn library_dir_sits_next_to_the_catalog() {
        assert_eq!(
            library_dir_for(Path::new("/photos/main.pwlcat")),
            Path::new("/photos/main.pwlcat.luts")
        );
    }

    #[test]
    fn import_copies_by_content_and_survives_the_original() {
        let root = temp_dir("import");
        let library = root.join("cat.luts");
        let source = root.join("Teal F-Log2 Look.cube");
        let cube = swap_lut(5);
        fs::write(&source, &cube).expect("write");

        let entry = import(&library, &source).expect("import");
        assert_eq!(entry.id, id_of(cube.as_bytes()));
        assert_eq!(entry.name, "Teal F-Log2 Look");
        assert_eq!(entry.input, LutInput::FLog2);
        assert!(library.join(format!("{}.cube", entry.id)).is_file());

        fs::remove_file(&source).expect("remove original");
        let table = resolve(&entry.id).expect("resolves without the original");
        assert_eq!(table.size(), 5);

        // A second import of the same content keeps the first name.
        let again = root.join("renamed.cube");
        fs::write(&again, &cube).expect("write");
        assert_eq!(import(&library, &again).expect("reimport").name, entry.name);
        assert_eq!(list(&library), vec![entry]);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn invalid_files_are_not_imported() {
        let root = temp_dir("invalid");
        let library = root.join("cat.luts");
        let source = root.join("one-d.cube");
        fs::write(&source, "LUT_1D_SIZE 2\n0 0 0\n1 1 1\n").expect("write");
        assert!(matches!(
            import(&library, &source),
            Err(LutLibraryError::Lut(LutError::OneDimensional))
        ));
        assert!(list(&library).is_empty());
        assert!(import(&library, &root.join("absent.cube")).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_missing_lut_resolves_again_when_its_file_returns() {
        let root = temp_dir("missing");
        let library = root.join("cat.luts");
        fs::create_dir_all(&library).expect("dir");
        register_library(&library);
        // A content no other test interns.
        let cube = Lut3d::from_fn(3, |[r, g, b]| [r * 0.5, g, b])
            .expect("lut")
            .with_title("missing-test")
            .to_cube();
        let id = id_of(cube.as_bytes());
        assert!(resolve(&id).is_none());
        // Within the recheck interval it stays missing without a lookup.
        let target = library.join(format!("{id}.cube"));
        fs::write(&target, &cube).expect("write");
        assert!(resolve(&id).is_none());
        recheck_missing();
        assert_eq!(resolve(&id).expect("back").size(), 3);

        // A file that does not hash to its name is not that LUT.
        let corrupt = swap_lut(2).replace("swap", "corrupt");
        let wrong = id_of(b"something else");
        fs::write(library.join(format!("{wrong}.cube")), corrupt).expect("write");
        recheck_missing();
        assert!(resolve(&wrong).is_none());
        assert!(resolve("not-an-id").is_none());
        let _ = fs::remove_dir_all(root);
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
