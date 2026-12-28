//! Import's Copy mode (#305): where each copy goes, and the failure-safe
//! copy itself (docs/library-and-catalog.md#failure-safe-transfers).
//!
//! A copy is written to a hidden temporary file in its destination folder
//! while the source is read once and hashed (SHA-256), flushed to disk,
//! then read back and hashed again; only a copy that reads back the same is
//! renamed into place, and never over a file: a byte-identical file already
//! there is kept (and catalogued) instead, and a different one makes the
//! copy `NAME-1.EXT`, `NAME-2.EXT`… Sidecars (`NAME.xmp`, `NAME.RAF.xmp`)
//! go along under the copy's name. The copy keeps the source's
//! modification time. A cancelled or failed copy removes its temporary
//! file; ones a crash left behind are removed by the next import into that
//! folder ([`remove_leftovers`]).
//!
//! The source is only ever opened for reading.

use std::ffi::OsString;
use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use render_core::export::{FilenameTemplate, NamingFacts, sanitise};
use sha2::{Digest, Sha256};

/// How a temporary copy's name starts: `.lysarkiv-import-<pid>-<n>.part`.
pub const TEMP_PREFIX: &str = ".lysarkiv-import-";
const LEGACY_TEMP_PREFIX: &str = ".pwl-import-";
/// How a temporary copy's name ends.
pub const TEMP_SUFFIX: &str = ".part";
/// How a reservation's marker ends (`.lysarkiv-import-<pid>-<n>.reserve`): it
/// names the empty file holding a copy's name on a file system without an
/// exclusive rename, so an interrupted copy's reservation can be removed.
pub const RESERVE_SUFFIX: &str = ".reserve";
/// Sidecar extensions (lower case) copied along with a photo.
pub const SIDECAR_EXTENSIONS: &[&str] = &["xmp"];
/// The organise template By date uses.
pub const BY_DATE: &str = "{YYYY}/{YYYY}-{MM}-{DD}";

/// Bytes read and written at a time.
const CHUNK: usize = 1 << 20;
/// The highest `-n` tried before a copy gives up for want of a name.
const MAX_NUMBER: u32 = 9999;
/// How many of a photo's reserved names may be taken by someone else
/// before its copy gives up.
const MAX_TAKEN: u32 = 3;

/// How long a dead process's temporary copy is left before it is removed.
pub const LEFTOVER_AGE: Duration = Duration::from_secs(60 * 60);

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Where Copy puts the copies' folders under the destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Organise {
    /// Folders from a template of the export's tokens: By date
    /// ([`BY_DATE`]), or one folder ("Holiday").
    Template(String),
    /// The source's own folders, below the source.
    KeepFolders,
}

/// Copy's organise and rename templates as one: where under the
/// destination each copy goes.
#[derive(Clone, Debug)]
pub struct ImportNaming {
    /// The organise template followed by the rename one; just the rename
    /// one when the source's folders are kept.
    template: FilenameTemplate,
    keep_folders: bool,
}

impl ImportNaming {
    /// `rename` is a file name template without the extension (`None`
    /// keeps the original names); the error says what is wrong with
    /// either.
    pub fn new(organise: &Organise, rename: Option<&str>) -> Result<Self, String> {
        let rename = rename.map(str::trim).unwrap_or("{original}");
        if rename.is_empty() {
            return Err("The rename template is empty.".to_owned());
        }
        if rename.contains('/') {
            return Err("The rename template names a file, so it cannot hold a /.".to_owned());
        }
        FilenameTemplate::new(rename).map_err(|error| format!("Rename: {error}"))?;
        let (text, keep_folders) = match organise {
            Organise::Template(folders) => {
                let folders = folders.trim().trim_end_matches('/');
                if folders.trim().is_empty() {
                    return Err("The folder template is empty.".to_owned());
                }
                FilenameTemplate::new(folders).map_err(|error| format!("Organise: {error}"))?;
                (format!("{folders}/{rename}"), false)
            }
            Organise::KeepFolders => (rename.to_owned(), true),
        };
        let template = FilenameTemplate::new(&text).map_err(|error| error.to_string())?;
        Ok(Self {
            template,
            keep_folders,
        })
    }

    /// Whether the names use the capture time or the camera, which
    /// [`NamingFacts`] hold.
    pub fn uses_capture_facts(&self) -> bool {
        self.template.uses_capture_facts()
    }

    /// Where the copy of `source` (found under `root`, the source folder)
    /// goes, relative to the destination. It always stays inside it.
    pub fn relative(&self, root: &Path, source: &Path, facts: &NamingFacts) -> PathBuf {
        let mut path = PathBuf::new();
        if self.keep_folders
            && let Some(folders) = source
                .parent()
                .and_then(|parent| parent.strip_prefix(root).ok())
        {
            for component in folders.components() {
                if let Component::Normal(name) = component {
                    let name = sanitise(&name.to_string_lossy());
                    path.push(if name.trim().is_empty() {
                        "unknown"
                    } else {
                        &name
                    });
                }
            }
        }
        for segment in self
            .template
            .relative_path_keeping_extension(source, facts)
            .segments()
        {
            path.push(segment);
        }
        path
    }
}

/// The sidecars of `source` among the names in its folder (`siblings`):
/// `NAME.xmp` and `NAME.RAF.xmp`, the extension in any case.
pub fn sidecars(source: &Path, siblings: &[OsString]) -> Vec<PathBuf> {
    let (Some(folder), Some(name), Some(stem)) = (
        source.parent(),
        source.file_name().and_then(|name| name.to_str()),
        source.file_stem().and_then(|stem| stem.to_str()),
    ) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = siblings
        .iter()
        .filter_map(|sibling| sibling.to_str())
        .filter(|sibling| {
            [name, stem].iter().any(|base| {
                sibling
                    .strip_prefix(base)
                    .and_then(|rest| rest.strip_prefix('.'))
                    .is_some_and(|extension| {
                        SIDECAR_EXTENSIONS
                            .iter()
                            .any(|wanted| extension.eq_ignore_ascii_case(wanted))
                    })
            })
        })
        .map(|sibling| folder.join(sibling))
        .collect();
    found.sort();
    found
}

/// A sidecar's name beside `copy`, the copy of `source`: `NAME.xmp` follows
/// the copy's stem, `NAME.RAF.xmp` its whole name.
fn sidecar_name(sidecar: &Path, source: &Path, copy: &Path) -> Option<OsString> {
    let sidecar = sidecar.file_name()?.to_str()?;
    let copy_name = copy.file_name()?.to_str()?;
    let copy_stem = copy.file_stem()?.to_str()?;
    let source_name = source.file_name()?.to_str()?;
    let source_stem = source.file_stem()?.to_str()?;
    if let Some(rest) = sidecar.strip_prefix(source_name)
        && rest.starts_with('.')
    {
        return Some(format!("{copy_name}{rest}").into());
    }
    let rest = sidecar.strip_prefix(source_stem)?;
    rest.starts_with('.')
        .then(|| format!("{copy_stem}{rest}").into())
}

/// One file to copy.
#[derive(Clone, Copy, Debug)]
pub struct CopyRequest<'a> {
    pub source: &'a Path,
    /// Where the copy should go; `NAME-1.EXT` and so on if a different
    /// file is there.
    pub target: &'a Path,
    /// Its sidecars ([`sidecars`]).
    pub sidecars: &'a [PathBuf],
}

/// How a copy ended up in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// Copied and verified.
    Copied,
    /// A byte-identical file was already there; it was kept.
    Existing,
}

/// A copy in place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copied {
    /// The copy (or the identical file kept).
    pub path: PathBuf,
    pub placement: Placement,
    /// Bytes written (0 when an identical file was kept).
    pub bytes: u64,
    /// The sidecars beside it.
    pub sidecars: Vec<PathBuf>,
    /// Sidecars that could not be copied, and why.
    pub sidecar_errors: Vec<String>,
}

/// Why a file was not copied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopyError {
    Cancelled,
    Failed(String),
}

impl std::fmt::Display for CopyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => formatter.write_str("cancelled"),
            Self::Failed(reason) => formatter.write_str(reason),
        }
    }
}

impl std::error::Error for CopyError {}

fn failed(what: &str, path: &Path, error: impl std::fmt::Display) -> CopyError {
    CopyError::Failed(format!("{what} {}: {error}", path.display()))
}

/// Copies `request.source` to `request.target`'s folder, verified, never
/// over a file (see the module docs). `progress` hears of the bytes as
/// they are written; `cancel` stops at the next chunk, removing the
/// temporary file. The target's folder must exist.
pub fn copy_verified(
    request: &CopyRequest<'_>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64),
) -> Result<Copied, CopyError> {
    copy_numbered(request, MAX_NUMBER, cancel, progress, &mut || {})
}

/// [`copy_verified`], trying `-1` to `-highest` after the target's name.
/// `reading_back` hears of each chunk the read-back reads.
fn copy_numbered(
    request: &CopyRequest<'_>,
    highest: u32,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64),
    reading_back: &mut dyn FnMut(),
) -> Result<Copied, CopyError> {
    copy_numbered_placing(request, highest, cancel, progress, reading_back, &mut place)
}

/// [`copy_numbered`], naming each copy with `place` (a test's rival).
fn copy_numbered_placing(
    request: &CopyRequest<'_>,
    highest: u32,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64),
    reading_back: &mut dyn FnMut(),
    place: &mut dyn FnMut(&Path, &Path) -> io::Result<()>,
) -> Result<Copied, CopyError> {
    let CopyRequest {
        source,
        target,
        sidecars,
    } = *request;
    let metadata = fs::metadata(source).map_err(|error| failed("Could not read", source, error))?;
    if !metadata.is_file() {
        return Err(CopyError::Failed(format!(
            "{} is not a file",
            source.display()
        )));
    }
    let size = metadata.len();
    let modified = metadata.modified().ok();
    let folder = target
        .parent()
        .ok_or_else(|| CopyError::Failed(format!("{} has no folder", target.display())))?;
    let mut source_hash: Option<[u8; 32]> = None;
    let mut taken = 0;
    for number in 0..=highest {
        if cancel.load(Ordering::Acquire) {
            return Err(CopyError::Cancelled);
        }
        let candidate = numbered(target, number);
        let sidecars_of = |copy: &Path| -> Vec<(PathBuf, PathBuf)> {
            sidecars
                .iter()
                .filter_map(|sidecar| {
                    let name = sidecar_name(sidecar, source, copy)?;
                    Some((sidecar.clone(), folder.join(name)))
                })
                .collect()
        };
        let sidecar_targets = sidecars_of(&candidate);
        match fs::symlink_metadata(&candidate) {
            Ok(existing) => {
                if existing.is_file() && existing.len() == size {
                    let wanted = match source_hash {
                        Some(hash) => hash,
                        None => {
                            let hash = hash_file(source, cancel, false, &mut || {})
                                .map_err(|error| read_error(error, source))?;
                            *source_hash.insert(hash)
                        }
                    };
                    let there = hash_file(&candidate, cancel, false, &mut || {})
                        .map_err(|error| read_error(error, &candidate))?;
                    if there == wanted {
                        let path = on_disk_name(&candidate, &existing);
                        let (copied, errors) = copy_sidecars(&sidecars_of(&path));
                        return Ok(Copied {
                            path,
                            placement: Placement::Existing,
                            bytes: 0,
                            sidecars: copied,
                            sidecar_errors: errors,
                        });
                    }
                }
                continue;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(failed("Could not look at", &candidate, error)),
        }
        // A sidecar of someone else's there would become this copy's.
        if sidecar_targets
            .iter()
            .any(|(_, path)| fs::symlink_metadata(path).is_ok())
        {
            continue;
        }
        let temp = temp_path(folder);
        let written = write_temp(source, &temp, size, modified, cancel, progress);
        let hash = match written {
            Ok(hash) => hash,
            Err(error) => {
                let _ = fs::remove_file(&temp);
                return Err(error);
            }
        };
        if source_hash.is_some_and(|known| known != hash) {
            let _ = fs::remove_file(&temp);
            return Err(CopyError::Failed(format!(
                "{} changed while it was copied",
                source.display()
            )));
        }
        match hash_file(&temp, cancel, true, reading_back) {
            Ok(read_back) if read_back == hash => {}
            Ok(_) => {
                let _ = fs::remove_file(&temp);
                return Err(CopyError::Failed(format!(
                    "The copy of {} did not read back the same",
                    source.display()
                )));
            }
            Err(error) => {
                let _ = fs::remove_file(&temp);
                return Err(read_error(error, &temp));
            }
        }
        match place(&temp, &candidate) {
            Ok(()) => {
                let (copied, errors) = copy_sidecars(&sidecar_targets);
                return Ok(Copied {
                    path: candidate,
                    placement: Placement::Copied,
                    bytes: size,
                    sidecars: copied,
                    sidecar_errors: errors,
                });
            }
            // Something took the name meanwhile: try the next, unless
            // reservations keep being taken.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let _ = fs::remove_file(&temp);
                if is_taken(&error) {
                    taken += 1;
                    if taken >= MAX_TAKEN {
                        return Err(CopyError::Failed(format!(
                            "The names for {} in {} kept being taken",
                            source.display(),
                            folder.display()
                        )));
                    }
                }
            }
            Err(error) => {
                let _ = fs::remove_file(&temp);
                return Err(failed("Could not name", &candidate, error));
            }
        }
    }
    Err(CopyError::Failed(format!(
        "No free name for {} in {}",
        target
            .file_name()
            .map(|name| name.to_string_lossy())
            .unwrap_or_default(),
        folder.display()
    )))
}

/// `path` under the name its folder lists it by: on a case-insensitive
/// volume `img_0001.cr3` finds `IMG_0001.CR3`, which is what is catalogued.
/// `found` is what `path` led to.
fn on_disk_name(path: &Path, found: &fs::Metadata) -> PathBuf {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return path.to_path_buf();
    };
    let Ok(entries) = fs::read_dir(folder) else {
        return path.to_path_buf();
    };
    let mut same_file = None;
    for entry in entries.flatten() {
        let listed = entry.file_name();
        if listed == name {
            return path.to_path_buf();
        }
        if same_file.is_none()
            && listed.to_string_lossy().to_lowercase() == name.to_string_lossy().to_lowercase()
            && entry
                .metadata()
                .is_ok_and(|metadata| same_inode(&metadata, found))
        {
            same_file = Some(listed);
        }
    }
    same_file.map_or_else(|| path.to_path_buf(), |listed| folder.join(listed))
}

#[cfg(unix)]
fn same_inode(one: &fs::Metadata, other: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    one.dev() == other.dev() && one.ino() == other.ino()
}

#[cfg(not(unix))]
fn same_inode(one: &fs::Metadata, other: &fs::Metadata) -> bool {
    one.len() == other.len() && one.modified().ok() == other.modified().ok()
}

fn read_error(error: io::Error, path: &Path) -> CopyError {
    if error.kind() == io::ErrorKind::Interrupted {
        CopyError::Cancelled
    } else {
        failed("Could not read", path, error)
    }
}

/// Copies each sidecar beside its photo's copy, verified and never over a
/// file (one identical is kept). Returns the ones there and the errors.
fn copy_sidecars(sidecars: &[(PathBuf, PathBuf)]) -> (Vec<PathBuf>, Vec<String>) {
    let never = AtomicBool::new(false);
    let mut copied = Vec::new();
    let mut errors = Vec::new();
    for (source, target) in sidecars {
        let request = CopyRequest {
            source,
            target,
            sidecars: &[],
        };
        // Under its own name or not at all.
        match copy_numbered(&request, 0, &never, &mut |_| {}, &mut || {}) {
            Ok(done) => copied.push(done.path),
            Err(error) => errors.push(error.to_string()),
        }
    }
    (copied, errors)
}

/// `path` with `-number` before its extension; `path` itself for 0.
fn numbered(path: &Path, number: u32) -> PathBuf {
    if number == 0 {
        return path.to_path_buf();
    }
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = match path.extension() {
        Some(extension) => format!("{stem}-{number}.{}", extension.to_string_lossy()),
        None => format!("{stem}-{number}"),
    };
    path.with_file_name(name)
}

/// A temporary copy's path in `folder`, unique to this process.
fn temp_path(folder: &Path) -> PathBuf {
    own_path(folder, TEMP_SUFFIX)
}

/// A path in `folder` unique to this process, ending in `suffix`.
fn own_path(folder: &Path, suffix: &str) -> PathBuf {
    let number = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    folder.join(format!(
        "{TEMP_PREFIX}{}-{number}{suffix}",
        std::process::id()
    ))
}

/// Copies `source` to the new file `temp`, hashing as it reads, keeps the
/// modification time and flushes it to disk. Returns the hash.
fn write_temp(
    source: &Path,
    temp: &Path,
    size: u64,
    modified: Option<SystemTime>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64),
) -> Result<[u8; 32], CopyError> {
    let mut input = File::open(source).map_err(|error| failed("Could not open", source, error))?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(temp)
        .map_err(|error| failed("Could not create", temp, error))?;
    // Before the first write, so none of the copy stays in the cache for
    // the read-back to find.
    no_cache(&output);
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; CHUNK];
    let mut total = 0_u64;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(CopyError::Cancelled);
        }
        let read = match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(failed("Could not read", source, error)),
        };
        hasher.update(&buffer[..read]);
        output
            .write_all(&buffer[..read])
            .map_err(|error| failed("Could not write", temp, error))?;
        total += read as u64;
        progress(read as u64);
    }
    if total != size {
        return Err(CopyError::Failed(format!(
            "{} changed size while it was copied",
            source.display()
        )));
    }
    if let Some(modified) = modified {
        output
            .set_times(FileTimes::new().set_modified(modified))
            .map_err(|error| failed("Could not set the time of", temp, error))?;
    }
    output
        .sync_all()
        .map_err(|error| failed("Could not write", temp, error))?;
    Ok(hasher.finalize().into())
}

/// The SHA-256 of a file's content. `uncached` reads it from the disk
/// rather than the cache where the system allows (a copy's read-back).
/// `tick` hears of each chunk before it is read. An `Interrupted` error
/// means `cancel` was set.
fn hash_file(
    path: &Path,
    cancel: &AtomicBool,
    uncached: bool,
    tick: &mut dyn FnMut(),
) -> io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    if uncached {
        no_cache(&file);
    }
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; CHUNK];
    loop {
        tick();
        if cancel.load(Ordering::Acquire) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => hasher.update(&buffer[..read]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(hasher.finalize().into())
}

#[cfg(target_os = "macos")]
fn no_cache(file: &File) {
    use std::os::fd::AsRawFd;
    // SAFETY: F_NOCACHE on an open descriptor only changes how it reads
    // and writes.
    unsafe {
        libc::fcntl(file.as_raw_fd(), libc::F_NOCACHE, 1);
    }
}

#[cfg(not(target_os = "macos"))]
fn no_cache(_file: &File) {}

/// Renames `temp` to `target` unless something is there: an
/// `AlreadyExists` error then, and `temp` stays.
pub(crate) fn place(temp: &Path, target: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let from = std::ffi::CString::new(temp.as_os_str().as_bytes())?;
        let to = std::ffi::CString::new(target.as_os_str().as_bytes())?;
        // SAFETY: two NUL-terminated paths; RENAME_EXCL fails rather than
        // replace the target.
        let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
        if result == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            // File systems without an exclusive rename (ExFAT, FAT, SMB).
            Some(libc::ENOTSUP | libc::EINVAL | libc::ENOSYS) => {}
            _ => return Err(error),
        }
    }
    place_without_exclusive_rename(temp, target)
}

/// [`place`] where the file system has no exclusive rename: a hard link
/// (which never replaces), or where there are none either (ExFAT, FAT),
/// a reservation ([`place_by_reservation`]).
pub(crate) fn place_without_exclusive_rename(temp: &Path, target: &Path) -> io::Result<()> {
    match fs::hard_link(temp, target) {
        Ok(()) => {
            let _ = fs::remove_file(temp);
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(error),
        Err(_) => place_by_reservation(temp, target, &mut || {}),
    }
}

/// Takes `target`'s name with a new empty file (which fails if anything
/// is there), then renames `temp` over it only if the name still holds
/// that same empty file. If something else holds the name by then, it is
/// not touched and the error is `AlreadyExists` ([`is_taken`]); if the
/// name cannot be looked at, that error. A marker beside it
/// ([`RESERVE_SUFFIX`]) names the reservation until the copy has the
/// name, so [`remove_leftovers`] can remove a reservation an interrupted
/// copy left. `meanwhile` runs between the two (a test's rival).
pub(crate) fn place_by_reservation(
    temp: &Path,
    target: &Path,
    meanwhile: &mut dyn FnMut(),
) -> io::Result<()> {
    place_by_reservation_with(temp, target, meanwhile, &mut || {})
}

/// [`place_by_reservation`], running `renamed_wrong` after a failed
/// rename (a test's rival).
fn place_by_reservation_with(
    temp: &Path,
    target: &Path,
    meanwhile: &mut dyn FnMut(),
    renamed_wrong: &mut dyn FnMut(),
) -> io::Result<()> {
    let folder = target.parent().unwrap_or(Path::new("."));
    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a UTF-8 name"))?;
    let marker = own_path(folder, RESERVE_SUFFIX);
    let mut note = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&marker)?;
    // On an error, `reserve` has left no reservation.
    let reserved = match reserve(&mut note, name, target) {
        Ok(reserved) => reserved,
        Err(error) => {
            drop(note);
            let _ = fs::remove_file(&marker);
            return Err(error);
        }
    };
    drop(note);
    meanwhile();
    let ours = |path: &Path| -> io::Result<bool> {
        let now = fs::symlink_metadata(path)?;
        Ok(now.is_file() && now.len() == 0 && same_inode(&now, &reserved))
    };
    match ours(target) {
        Ok(true) => {}
        Ok(false) => {
            let _ = fs::remove_file(&marker);
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, Taken));
        }
        // The marker stays: a later run removes the reservation if it is
        // still this empty file.
        Err(error) => return Err(error),
    }
    match fs::rename(temp, target) {
        Ok(()) => {
            let _ = fs::remove_file(&marker);
            Ok(())
        }
        Err(error) => {
            renamed_wrong();
            match ours(target) {
                Ok(true) => {
                    if fs::remove_file(target).is_ok() {
                        let _ = fs::remove_file(&marker);
                    }
                }
                Ok(false) => {
                    let _ = fs::remove_file(&marker);
                }
                // As above: the marker stays for a later run.
                Err(_) => {}
            }
            Err(error)
        }
    }
}

/// Writes the name to the marker `note`, creates the empty reservation at
/// `target` and adds its identity to the marker. On any error after the
/// reservation was made, removes it again, so an error leaves none.
fn reserve(note: &mut dyn Write, name: &str, target: &Path) -> io::Result<fs::Metadata> {
    note.write_all(format!("{name}\n").as_bytes())?;
    let reservation = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)?;
    let reserved = reservation.metadata();
    drop(reservation);
    let noted = match &reserved {
        Ok(reserved) => match identity(reserved) {
            Some((device, inode)) => note
                .write_all(format!("{device} {inode}\n").as_bytes())
                .and_then(|()| note.flush()),
            None => Ok(()),
        },
        Err(_) => Ok(()),
    };
    let error = match (reserved, noted) {
        (Ok(reserved), Ok(())) => return Ok(reserved),
        (Ok(reserved), Err(error)) => {
            remove_if_empty(target, Some(&reserved));
            error
        }
        (Err(error), _) => {
            remove_if_empty(target, None);
            error
        }
    };
    Err(error)
}

/// Removes the reservation just made at `target` if it is still a regular
/// file of no bytes (and `reserved`, if known). Made empty a moment ago
/// with `create_new`, nothing of anyone's is in it.
fn remove_if_empty(target: &Path, reserved: Option<&fs::Metadata>) {
    let ours = fs::symlink_metadata(target).is_ok_and(|now| {
        now.is_file()
            && now.len() == 0
            && reserved.is_none_or(|reserved| same_inode(&now, reserved))
    });
    if ours {
        let _ = fs::remove_file(target);
    }
}

/// The error a reservation taken by someone else gives.
#[derive(Debug)]
struct Taken;

impl std::fmt::Display for Taken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the name was taken")
    }
}

impl std::error::Error for Taken {}

/// Whether `error` is a reservation taken by someone else.
fn is_taken(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<Taken>())
}

#[cfg(unix)]
fn identity(metadata: &fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Some((metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
fn identity(_metadata: &fs::Metadata) -> Option<(u64, u64)> {
    None
}

/// Removes the reservation a marker names if it is still that empty file:
/// a regular file of no bytes with the inode number the marker noted. Only
/// the inode is compared: the marker is in the same folder, so on the same
/// volume, and the device number changes when a drive is connected again,
/// as it is after a crash or power loss. A file system that numbers its
/// files afresh at each mount leaves the reservation (an empty file) be.
fn remove_reservation(folder: &Path, marker: &Path) -> bool {
    let Ok(text) = fs::read_to_string(marker) else {
        return false;
    };
    let mut lines = text.lines();
    let (Some(name), Some(numbers)) = (lines.next(), lines.next()) else {
        return false;
    };
    if name.is_empty() || name.contains('/') || name == "." || name == ".." {
        return false;
    }
    let Some(inode) = numbers
        .split_once(' ')
        .and_then(|(_, inode)| inode.parse::<u64>().ok())
    else {
        return false;
    };
    let target = folder.join(name);
    let still = fs::symlink_metadata(&target).is_ok_and(|now| {
        now.is_file() && now.len() == 0 && identity(&now).map(|(_, ino)| ino) == Some(inode)
    });
    still && fs::remove_file(&target).is_ok()
}

/// Removes the reservation at `target` an interrupted
/// [`place_by_reservation`] left, with its marker. It goes only if a
/// marker beside it names `target` and noted its inode, and `target` is
/// still that empty file; any other file at `target` stays. Returns
/// whether it went.
pub fn remove_reservation_at(target: &Path) -> bool {
    let (Some(folder), Some(name)) = (target.parent(), target.file_name()) else {
        return false;
    };
    let Ok(entries) = fs::read_dir(folder) else {
        return false;
    };
    for entry in entries.flatten() {
        let marker = entry.path();
        let is_marker = entry
            .file_name()
            .to_str()
            .is_some_and(|text| text.ends_with(RESERVE_SUFFIX) && leftover_pid(text).is_some());
        let names_target = is_marker
            && fs::read_to_string(&marker).is_ok_and(|text| text.lines().next() == name.to_str());
        if names_target && remove_reservation(folder, &marker) {
            let _ = fs::remove_file(&marker);
            return true;
        }
    }
    false
}

/// Removes the temporary copies an interrupted import left in `folder`:
/// only names with the current or legacy prefix and a `<pid>-<n>.part`
/// suffix, of this process
/// (a run tidies a folder before it writes there), or of a process that
/// is gone and untouched for [`LEFTOVER_AGE`] (on a shared destination
/// the pid may be another computer's). A reservation marker
/// ([`RESERVE_SUFFIX`]) by the same rule goes too, with the reservation
/// it names if that is still the same empty file. Returns how many files
/// went.
pub fn remove_leftovers(folder: &Path) -> usize {
    remove_leftovers_older_than(folder, LEFTOVER_AGE)
}

fn remove_leftovers_older_than(folder: &Path, age: Duration) -> usize {
    let Ok(entries) = fs::read_dir(folder) else {
        return 0;
    };
    let own = std::process::id();
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(leftover_pid) else {
            continue;
        };
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_file() || metadata.is_symlink() {
            continue;
        }
        let gone = pid == own || (!process_alive(pid) && untouched_for(&metadata) >= age);
        if !gone {
            continue;
        }
        if name
            .to_str()
            .is_some_and(|name| name.ends_with(RESERVE_SUFFIX))
            && remove_reservation(folder, &entry.path())
        {
            removed += 1;
        }
        if fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// How long since a file was last written or changed (its status too: a
/// copy's modification time is set back to its source's).
fn untouched_for(metadata: &fs::Metadata) -> Duration {
    let mut latest = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let changed = u64::try_from(metadata.ctime())
            .ok()
            .map(|seconds| SystemTime::UNIX_EPOCH + Duration::from_secs(seconds));
        latest = latest.max(changed.unwrap_or(SystemTime::UNIX_EPOCH));
    }
    SystemTime::now()
        .duration_since(latest)
        .unwrap_or(Duration::ZERO)
}

/// Flushes `folder`'s entries (the names of the copies made in it, or of
/// the folders made in it) to disk. File systems that cannot flush a
/// folder are not an error.
pub fn sync_folder(folder: &Path) -> io::Result<()> {
    let file = File::open(folder)?;
    match file.sync_all() {
        Ok(()) => Ok(()),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput
            ) =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

/// The process id in a temporary copy's or reservation marker's name.
fn leftover_pid(name: &str) -> Option<u32> {
    let rest = name
        .strip_prefix(TEMP_PREFIX)
        .or_else(|| name.strip_prefix(LEGACY_TEMP_PREFIX))?;
    let rest = rest
        .strip_suffix(TEMP_SUFFIX)
        .or_else(|| rest.strip_suffix(RESERVE_SUFFIX))?;
    let (pid, number) = rest.split_once('-')?;
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    pid.parse().ok()
}

#[cfg(target_os = "macos")]
fn process_alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: signal 0 only asks whether the process exists.
    if unsafe { libc::kill(pid, 0) } == 0 {
        return true;
    }
    io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(not(target_os = "macos"))]
fn process_alive(pid: u32) -> bool {
    Path::new("/proc").join(pid.to_string()).exists()
}

/// Free bytes where `destination` is (or would be made): on the disk of
/// its nearest existing folder.
pub fn free_space_for(destination: &Path) -> Option<u64> {
    let mut folder = destination;
    loop {
        if folder.is_dir() {
            return crate::offline::free_bytes(folder);
        }
        folder = folder.parent()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("library-index-copy-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("workspace");
        path
    }

    /// The names in `folder`, without the `._` files macOS keeps extended
    /// attributes in on ExFAT and FAT.
    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(folder)
            .expect("read")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .filter(|name| !name.starts_with("._"))
            .collect();
        names.sort();
        names
    }

    fn write(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().expect("folder")).expect("folders");
        fs::write(path, bytes).expect("write");
    }

    fn copy(source: &Path, target: &Path, sidecars: &[PathBuf]) -> Result<Copied, CopyError> {
        copy_verified(
            &CopyRequest {
                source,
                target,
                sidecars,
            },
            &AtomicBool::new(false),
            &mut |_| {},
        )
    }

    fn set_old_time(path: &Path) -> SystemTime {
        let time = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        File::options()
            .write(true)
            .open(path)
            .expect("open")
            .set_times(FileTimes::new().set_modified(time))
            .expect("times");
        time
    }

    #[test]
    fn a_copy_is_verified_keeps_its_time_and_leaves_the_source_alone() {
        let root = workspace("copy");
        let source = root.join("card/DCIM/IMG_0001.CR3");
        let content: Vec<u8> = (0..(3 * CHUNK + 17))
            .map(|index| (index % 251) as u8)
            .collect();
        write(&source, &content);
        let time = set_old_time(&source);
        let destination = root.join("out/2026");
        fs::create_dir_all(&destination).expect("destination");
        let mut written = 0;
        let done = copy_verified(
            &CopyRequest {
                source: &source,
                target: &destination.join("IMG_0001.CR3"),
                sidecars: &[],
            },
            &AtomicBool::new(false),
            &mut |bytes| written += bytes,
        )
        .expect("copied");
        assert_eq!(done.placement, Placement::Copied);
        assert_eq!(done.path, destination.join("IMG_0001.CR3"));
        assert_eq!(done.bytes, content.len() as u64);
        assert_eq!(written, content.len() as u64);
        assert_eq!(fs::read(&done.path).expect("copy"), content);
        assert_eq!(
            fs::metadata(&done.path)
                .expect("copy")
                .modified()
                .expect("time"),
            time
        );
        assert_eq!(names(&destination), ["IMG_0001.CR3"]);
        assert_eq!(fs::read(&source).expect("source"), content);
        assert_eq!(
            fs::metadata(&source)
                .expect("source")
                .modified()
                .expect("time"),
            time
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn an_identical_file_is_kept_and_a_different_one_is_never_overwritten() {
        let root = workspace("collisions");
        let source = root.join("card/DSCF1234.RAF");
        write(&source, b"the photo");
        let out = root.join("out");
        let target = out.join("DSCF1234.RAF");
        // Identical: kept as it is, nothing written.
        write(&target, b"the photo");
        let time = set_old_time(&target);
        let done = copy(&source, &target, &[]).expect("kept");
        assert_eq!(done.placement, Placement::Existing);
        assert_eq!(done.path, target);
        assert_eq!(done.bytes, 0);
        assert_eq!(
            fs::metadata(&target)
                .expect("there")
                .modified()
                .expect("time"),
            time
        );
        assert_eq!(names(&out), ["DSCF1234.RAF"]);
        // Different (same size, then another size): numbered.
        fs::remove_file(&target).expect("remove");
        write(&target, b"the other");
        write(&out.join("DSCF1234-1.RAF"), b"different and longer");
        let done = copy(&source, &target, &[]).expect("numbered");
        assert_eq!(done.placement, Placement::Copied);
        assert_eq!(done.path, out.join("DSCF1234-2.RAF"));
        assert_eq!(fs::read(&target).expect("untouched"), b"the other");
        assert_eq!(
            fs::read(out.join("DSCF1234-1.RAF")).expect("untouched"),
            b"different and longer"
        );
        assert_eq!(fs::read(&done.path).expect("copy"), b"the photo");
        // Again: the numbered copy is found identical.
        let again = copy(&source, &target, &[]).expect("kept");
        assert_eq!(again.placement, Placement::Existing);
        assert_eq!(again.path, out.join("DSCF1234-2.RAF"));
        assert_eq!(
            names(&out),
            ["DSCF1234-1.RAF", "DSCF1234-2.RAF", "DSCF1234.RAF"]
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn sidecars_follow_the_copy_and_a_foreign_one_moves_it_on() {
        let root = workspace("sidecars");
        let card = root.join("card");
        let source = card.join("DSCF1234.RAF");
        write(&source, b"raw");
        write(&card.join("DSCF1234.xmp"), b"<xmp/>");
        write(&card.join("DSCF1234.RAF.XMP"), b"<xmp raf/>");
        write(&card.join("DSCF12345.xmp"), b"not ours");
        write(&card.join("DSCF1234.JPG"), b"jpeg");
        let siblings: Vec<OsString> = fs::read_dir(&card)
            .expect("read")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        let found = sidecars(&source, &siblings);
        assert_eq!(
            found,
            [card.join("DSCF1234.RAF.XMP"), card.join("DSCF1234.xmp")]
        );
        let out = root.join("out");
        // Someone else's sidecar under the plain name: the copy goes to -1.
        write(&out.join("DSCF1234.xmp"), b"someone else's");
        let done = copy(&source, &out.join("DSCF1234.RAF"), &found).expect("copied");
        assert_eq!(done.path, out.join("DSCF1234-1.RAF"));
        assert_eq!(
            done.sidecars,
            [out.join("DSCF1234-1.RAF.XMP"), out.join("DSCF1234-1.xmp")]
        );
        assert!(done.sidecar_errors.is_empty());
        assert_eq!(
            fs::read(out.join("DSCF1234-1.xmp")).expect("xmp"),
            b"<xmp/>"
        );
        assert_eq!(
            fs::read(out.join("DSCF1234.xmp")).expect("theirs"),
            b"someone else's"
        );
        assert_eq!(
            names(&out),
            [
                "DSCF1234-1.RAF",
                "DSCF1234-1.RAF.XMP",
                "DSCF1234-1.xmp",
                "DSCF1234.xmp"
            ]
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_cancelled_copy_leaves_nothing_and_leftovers_are_tidied() {
        let root = workspace("cancel");
        let source = root.join("card/big.NEF");
        write(&source, &vec![7; 3 * CHUNK]);
        let out = root.join("out");
        fs::create_dir_all(&out).expect("out");
        let cancel = AtomicBool::new(false);
        let result = copy_verified(
            &CopyRequest {
                source: &source,
                target: &out.join("big.NEF"),
                sidecars: &[],
            },
            &cancel,
            &mut |_| cancel.store(true, Ordering::Release),
        );
        assert_eq!(result, Err(CopyError::Cancelled));
        assert!(names(&out).is_empty(), "{:?}", names(&out));
        assert_eq!(
            fs::metadata(&source).expect("source").len(),
            3 * CHUNK as u64
        );

        // What a crash leaves: a dead process's temporary file, and this
        // one's; a live process's (launchd) and other names stay.
        let dead = format!("{TEMP_PREFIX}4000000-3{TEMP_SUFFIX}");
        let own = format!("{TEMP_PREFIX}{}-9{TEMP_SUFFIX}", std::process::id());
        let legacy = format!(".pwl-import-{}-9.part", std::process::id());
        let live = format!("{TEMP_PREFIX}1-2{TEMP_SUFFIX}");
        for name in [
            dead.as_str(),
            own.as_str(),
            legacy.as_str(),
            live.as_str(),
            ".pwl-import-notes.part",
            "photo.part",
            "IMG_0001.CR3",
        ] {
            write(&out.join(name), b"x");
        }
        // A dead process's is only removed once it is an hour old: on a
        // shared destination its pid may be another computer's.
        assert_eq!(remove_leftovers(&out), 2);
        assert!(out.join(&dead).exists());
        assert_eq!(remove_leftovers_older_than(&out, Duration::ZERO), 1);
        let mut kept = vec![
            ".pwl-import-notes.part".to_owned(),
            "IMG_0001.CR3".to_owned(),
            "photo.part".to_owned(),
        ];
        if cfg!(target_os = "macos") {
            kept.push(live);
            kept.sort();
        } else {
            let _ = fs::remove_file(out.join(live));
        }
        assert_eq!(names(&out), kept);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn placing_never_replaces_a_file() {
        let root = workspace("place");
        let (temp, target) = (root.join(".temp"), root.join("photo.ARW"));
        write(&temp, b"new");
        write(&target, b"old");
        let ways: [fn(&Path, &Path) -> io::Result<()>; 3] =
            [place, place_without_exclusive_rename, |temp, target| {
                place_by_reservation(temp, target, &mut || {})
            }];
        for place in ways {
            let error = place(&temp, &target).expect_err("taken");
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(fs::read(&target).expect("old"), b"old");
            assert_eq!(fs::read(&temp).expect("temp"), b"new");
        }
        let free = root.join("free.ARW");
        place_without_exclusive_rename(&temp, &free).expect("placed");
        assert_eq!(fs::read(&free).expect("placed"), b"new");
        assert!(!temp.exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_reservation_taken_meanwhile_is_left_be() {
        let root = workspace("reserve");
        let temp = root.join(".temp");
        write(&temp, b"ours");
        // Nobody else: the copy takes the reserved name.
        let free = root.join("free.ARW");
        place_by_reservation(&temp, &free, &mut || {}).expect("placed");
        assert_eq!(fs::read(&free).expect("placed"), b"ours");
        assert!(!temp.exists());
        // Someone replaces the reservation between the two steps: theirs
        // stays and the copy is told to move on.
        write(&temp, b"ours");
        let target = root.join("photo.ARW");
        let error = place_by_reservation(&temp, &target, &mut || {
            fs::remove_file(&target).expect("rival removes");
            fs::write(&target, b"theirs").expect("rival writes");
        })
        .expect_err("taken");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert!(is_taken(&error));
        assert_eq!(fs::read(&target).expect("theirs"), b"theirs");
        assert_eq!(fs::read(&temp).expect("temp"), b"ours");
        // Or swaps in an empty file of its own (another inode).
        let other = root.join("other.ARW");
        let error = place_by_reservation(&temp, &other, &mut || {
            let keep = root.join("keep");
            fs::write(&keep, b"").expect("rival's");
            fs::rename(&keep, &other).expect("rival swaps");
        })
        .expect_err("taken");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&other).expect("theirs"), b"");
        assert_eq!(fs::read(&temp).expect("temp"), b"ours");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_reservation_that_cannot_be_looked_at_fails_and_is_tidied_later() {
        let root = workspace("reserve-gone");
        let temp = root.join(".temp");
        write(&temp, b"ours");
        // The reservation vanishes: not taken, an error, and the marker
        // stays for the next run.
        let target = root.join("photo.ARW");
        let error = place_by_reservation(&temp, &target, &mut || {
            fs::remove_file(&target).expect("rival removes");
        })
        .expect_err("gone");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(!is_taken(&error));
        assert_eq!(fs::read(&temp).expect("temp"), b"ours");
        let markers = |root: &Path| {
            names(root)
                .into_iter()
                .filter(|name| name.ends_with(RESERVE_SUFFIX))
                .count()
        };
        assert_eq!(markers(&root), 1);
        assert_eq!(remove_leftovers(&root), 1);
        assert_eq!(markers(&root), 0);
        assert!(!target.exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn reservations_taken_again_and_again_fail_the_photo() {
        let root = workspace("reserve-taken");
        let source = root.join("card/DSC_0001.NEF");
        write(&source, b"the photo");
        let out = root.join("out");
        fs::create_dir_all(&out).expect("out");
        let target = out.join("DSC_0001.NEF");
        let request = CopyRequest {
            source: &source,
            target: &target,
            sidecars: &[],
        };
        let mut rivals = 0;
        let error = copy_numbered_placing(
            &request,
            MAX_NUMBER,
            &AtomicBool::new(false),
            &mut |_| {},
            &mut || {},
            &mut |temp, target| {
                place_by_reservation(temp, target, &mut || {
                    rivals += 1;
                    fs::remove_file(target).expect("rival removes");
                    fs::write(target, b"theirs").expect("rival writes");
                })
            },
        )
        .expect_err("kept being taken");
        assert!(matches!(error, CopyError::Failed(_)), "{error:?}");
        assert_eq!(rivals, MAX_TAKEN);
        assert_eq!(
            names(&out),
            ["DSC_0001-1.NEF", "DSC_0001-2.NEF", "DSC_0001.NEF"]
        );
        for name in names(&out) {
            assert_eq!(fs::read(out.join(name)).expect("theirs"), b"theirs");
        }
        assert_eq!(fs::read(&source).expect("source"), b"the photo");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn an_interrupted_reservation_is_removed_only_while_it_is_still_empty_and_the_same() {
        let root = workspace("reserve-leftover");
        let dead =
            |number: u32| root.join(format!("{TEMP_PREFIX}4000000-{number}{RESERVE_SUFFIX}"));
        // A copy stopped between reserving and renaming: its empty file
        // holds the photo's name.
        let mut note =
            File::create_new(root.join(".pwl-import-4000000-1.reserve")).expect("marker");
        reserve(&mut note, "IMG_0001.CR3", &root.join("IMG_0001.CR3")).expect("reserved");
        drop(note);
        // Another's reservation was since replaced by a real photo.
        let mut note = File::create_new(dead(2)).expect("marker");
        reserve(&mut note, "IMG_0002.CR3", &root.join("IMG_0002.CR3")).expect("reserved");
        drop(note);
        fs::remove_file(root.join("IMG_0002.CR3")).expect("replaced");
        write(&root.join("IMG_0002.CR3"), b"a photo");
        // And one whose marker names a file that was never reserved.
        fs::write(dead(3), "IMG_0003.CR3\n").expect("marker");
        write(&root.join("IMG_0003.CR3"), b"");
        // Within the hour, all stay.
        assert_eq!(remove_leftovers(&root), 0);
        assert_eq!(names(&root).len(), 6);
        assert_eq!(remove_leftovers_older_than(&root, Duration::ZERO), 4);
        assert_eq!(names(&root), ["IMG_0002.CR3", "IMG_0003.CR3"]);
        assert_eq!(
            fs::read(root.join("IMG_0002.CR3")).expect("kept"),
            b"a photo"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_crash_s_reservation_is_tidied_after_the_drive_is_connected_again() {
        let root = workspace("reserve-remount");
        let target = root.join("IMG_0001.CR3");
        write(&target, b"");
        let (device, inode) = identity(&fs::metadata(&target).expect("reserved")).expect("unix");
        // Connected again, the volume has another device number.
        fs::write(
            root.join(format!("{TEMP_PREFIX}4000000-1{RESERVE_SUFFIX}")),
            format!("IMG_0001.CR3\n{} {inode}\n", device + 1),
        )
        .expect("marker");
        assert_eq!(remove_leftovers_older_than(&root, Duration::ZERO), 2);
        assert!(names(&root).is_empty(), "{:?}", names(&root));
        let _ = fs::remove_dir_all(root);
    }

    /// Takes that many writes, then fails.
    struct FailsAfter(usize);

    impl Write for FailsAfter {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            if self.0 == 0 {
                return Err(io::Error::other("the marker's disk failed"));
            }
            self.0 -= 1;
            Ok(buffer.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_reservation_whose_marker_cannot_be_completed_is_removed() {
        let root = workspace("reserve-note");
        let target = root.join("IMG_0001.CR3");
        let error = reserve(&mut FailsAfter(1), "IMG_0001.CR3", &target).expect_err("failed");
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert!(!target.exists());
        // Failing before the reservation, it makes none.
        let error = reserve(&mut FailsAfter(0), "IMG_0001.CR3", &target).expect_err("failed");
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert!(names(&root).is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_failed_rename_keeps_either_the_marker_or_no_reservation() {
        let root = workspace("reserve-rename");
        let markers = |root: &Path| {
            names(root)
                .into_iter()
                .filter(|name| name.ends_with(RESERVE_SUFFIX))
                .count()
        };
        // The temporary copy is gone, so the rename fails: the reservation
        // is still ours and goes, and its marker with it.
        let target = root.join("IMG_0001.CR3");
        let error = place_by_reservation_with(&root.join(".gone"), &target, &mut || {}, &mut || {})
            .expect_err("no temporary copy");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(names(&root).is_empty(), "{:?}", names(&root));
        // The name cannot be looked at after the failed rename: the marker
        // stays for a later run.
        let error =
            place_by_reservation_with(&root.join(".gone"), &target, &mut || {}, &mut || {
                fs::remove_file(&target).expect("rival removes");
            })
            .expect_err("no temporary copy");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(markers(&root), 1);
        assert_eq!(remove_leftovers(&root), 1);
        assert!(names(&root).is_empty(), "{:?}", names(&root));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_cancel_during_the_read_back_leaves_nothing() {
        let root = workspace("cancel-read-back");
        let source = root.join("card/big.NEF");
        write(&source, &vec![9; 2 * CHUNK + 5]);
        let out = root.join("out");
        fs::create_dir_all(&out).expect("out");
        let cancel = AtomicBool::new(false);
        let mut written = 0;
        let mut chunks = 0;
        let result = copy_numbered(
            &CopyRequest {
                source: &source,
                target: &out.join("big.NEF"),
                sidecars: &[],
            },
            MAX_NUMBER,
            &cancel,
            &mut |bytes| written += bytes,
            &mut || {
                chunks += 1;
                if chunks == 2 {
                    cancel.store(true, Ordering::Release);
                }
            },
        );
        assert_eq!(result, Err(CopyError::Cancelled));
        assert_eq!(written, 2 * CHUNK as u64 + 5, "the copy was written");
        assert!(names(&out).is_empty(), "{:?}", names(&out));
        assert_eq!(fs::read(&source).expect("source"), vec![9; 2 * CHUNK + 5]);
        let _ = fs::remove_dir_all(root);
    }

    /// Whether `folder`'s volume tells names apart by case alone.
    fn case_insensitive(folder: &Path) -> bool {
        let probe = folder.join("CaseProbe");
        fs::write(&probe, b"").expect("probe");
        let insensitive = folder.join("caseprobe").exists();
        fs::remove_file(probe).expect("probe");
        insensitive
    }

    /// Copies onto `out`, already holding `IMG_0001.CR3` and its sidecar,
    /// the same photo named in lower case: the files there are kept and
    /// reported under their own names. A different photo of that name is
    /// numbered.
    fn case_only_matches_are_reported_by_their_names(root: &Path, out: &Path) {
        let card = root.join("card");
        let source = card.join("img_0001.cr3");
        write(&source, b"the photo");
        write(&card.join("img_0001.xmp"), b"<xmp/>");
        write(&card.join("img_0001.cr3.xmp"), b"<xmp whole/>");
        let found = sidecars(
            &source,
            &[
                "img_0001.cr3".into(),
                "img_0001.xmp".into(),
                "img_0001.cr3.xmp".into(),
            ],
        );
        write(&out.join("IMG_0001.CR3"), b"the photo");
        write(&out.join("IMG_0001.XMP"), b"<xmp/>");
        let done = copy(&source, &out.join("img_0001.cr3"), &found).expect("kept");
        assert_eq!(done.placement, Placement::Existing);
        assert_eq!(done.path, out.join("IMG_0001.CR3"));
        assert_eq!(
            done.sidecars,
            [out.join("IMG_0001.CR3.xmp"), out.join("IMG_0001.XMP")]
        );
        assert!(done.sidecar_errors.is_empty(), "{:?}", done.sidecar_errors);
        assert_eq!(
            names(out),
            ["IMG_0001.CR3", "IMG_0001.CR3.xmp", "IMG_0001.XMP"]
        );
        // A different photo under the name in another case: numbered,
        // nothing there touched.
        let other = card.join("Img_0001.cr3");
        let _ = fs::remove_file(&source);
        write(&other, b"another photo");
        let done = copy(&other, &out.join("Img_0001.cr3"), &[]).expect("numbered");
        assert_eq!(done.placement, Placement::Copied);
        assert_eq!(done.path, out.join("Img_0001-1.cr3"));
        assert_eq!(
            fs::read(out.join("IMG_0001.CR3")).expect("kept"),
            b"the photo"
        );
    }

    #[test]
    fn a_case_only_match_is_catalogued_under_its_name_on_disk() {
        let root = workspace("case");
        let out = root.join("out");
        fs::create_dir_all(&out).expect("out");
        if case_insensitive(&out) {
            case_only_matches_are_reported_by_their_names(&root, &out);
        }
        let _ = fs::remove_dir_all(root);
    }

    /// An ExFAT disk image, made and attached with `hdiutil` in a temporary
    /// folder of this test's own; detached (only it) when dropped.
    #[cfg(target_os = "macos")]
    struct ExfatImage {
        root: PathBuf,
        mount: PathBuf,
    }

    #[cfg(target_os = "macos")]
    impl ExfatImage {
        fn attach(root: &Path) -> Option<Self> {
            use std::process::Command;
            let image = root.join("destination.dmg");
            let mount = root.join("LYSARKIV_TO");
            let made = Command::new("hdiutil")
                .args(["create", "-quiet", "-size", "16m", "-fs", "ExFAT"])
                .args(["-volname", "LYSARKIV_TO", "-layout", "NONE"])
                .arg(&image)
                .status()
                .ok()?;
            if !made.success() {
                eprintln!("skipped: hdiutil could not make an ExFAT image");
                return None;
            }
            fs::create_dir_all(&mount).ok()?;
            let attached = Command::new("hdiutil")
                .args(["attach", "-quiet", "-nobrowse", "-noverify", "-mountpoint"])
                .arg(&mount)
                .arg(&image)
                .status()
                .ok()?;
            if !attached.success() {
                eprintln!("skipped: hdiutil could not attach the ExFAT image");
                return None;
            }
            Some(Self {
                root: root.to_path_buf(),
                mount,
            })
        }
    }

    #[cfg(target_os = "macos")]
    impl Drop for ExfatImage {
        fn drop(&mut self) {
            use std::process::Command;
            let detach = |force: bool| {
                let mut command = Command::new("hdiutil");
                command.args(["detach", "-quiet"]);
                if force {
                    command.arg("-force");
                }
                command
                    .arg(&self.mount)
                    .status()
                    .is_ok_and(|status| status.success())
            };
            if !detach(false) {
                let _ = detach(true);
            }
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn copies_onto_exfat_are_verified_numbered_and_never_replace() {
        let root = workspace("exfat");
        let Some(image) = ExfatImage::attach(&root) else {
            return;
        };
        let out = image.mount.join("2026");
        fs::create_dir_all(&out).expect("out");
        let source = root.join("card/DSCF1234.RAF");
        let content: Vec<u8> = (0..(CHUNK + 99)).map(|index| (index % 13) as u8).collect();
        write(&source, &content);
        write(&root.join("card/DSCF1234.xmp"), b"<xmp/>");
        let found = [root.join("card/DSCF1234.xmp")];
        let target = out.join("DSCF1234.RAF");
        // No exclusive rename and no hard links here: the reservation.
        let done = copy(&source, &target, &found).expect("copied");
        assert_eq!(done.placement, Placement::Copied);
        assert_eq!(done.path, target);
        assert_eq!(fs::read(&target).expect("copy"), content);
        assert_eq!(done.sidecars, [out.join("DSCF1234.xmp")]);
        // Again: kept. A different one of that name: numbered.
        assert_eq!(
            copy(&source, &target, &found).expect("kept").placement,
            Placement::Existing
        );
        let other = root.join("other/DSCF1234.RAF");
        write(&other, b"another photo");
        let done = copy(&other, &target, &[]).expect("numbered");
        assert_eq!(done.path, out.join("DSCF1234-1.RAF"));
        assert_eq!(fs::read(&target).expect("untouched"), content);
        // A reservation someone else takes over is left be here too.
        let temp = out.join(".temp");
        write(&temp, b"ours");
        let taken = out.join("taken.RAF");
        let error = place_by_reservation(&temp, &taken, &mut || {
            fs::remove_file(&taken).expect("rival removes");
            fs::write(&taken, b"theirs").expect("rival writes");
        })
        .expect_err("taken");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&taken).expect("theirs"), b"theirs");
        fs::remove_file(&temp).expect("temp");
        sync_folder(&out).expect("synced");
        // ExFAT ignores case: a case-only match keeps its own name.
        let case = image.mount.join("case");
        fs::create_dir_all(&case).expect("case");
        if case_insensitive(&case) {
            case_only_matches_are_reported_by_their_names(&root, &case);
        }
        assert!(
            names(&out)
                .iter()
                .all(|name| !name.starts_with(TEMP_PREFIX)),
            "{:?}",
            names(&out)
        );
        drop(image);
    }

    #[test]
    fn naming_organises_and_renames_inside_the_destination() {
        let facts = NamingFacts {
            capture_time: Some("2026-12-12T09:30:00".to_owned()),
            camera: Some("X-T5".to_owned()),
            version: None,
        };
        let root = Path::new("/Volumes/EOS_DIGITAL");
        let source = root.join("DCIM/100CANON/IMG_0001.CR3");
        let path = |organise: Organise, rename: Option<&str>| {
            ImportNaming::new(&organise, rename)
                .expect("valid")
                .relative(root, &source, &facts)
                .display()
                .to_string()
        };
        assert_eq!(
            path(Organise::Template(BY_DATE.to_owned()), None),
            "2026/2026-12-12/IMG_0001.CR3"
        );
        assert_eq!(
            path(Organise::Template("Holiday".to_owned()), None),
            "Holiday/IMG_0001.CR3"
        );
        assert_eq!(
            path(Organise::KeepFolders, None),
            "DCIM/100CANON/IMG_0001.CR3"
        );
        assert_eq!(
            path(
                Organise::Template("{YYYY}/".to_owned()),
                Some("{date}-{camera}-{original}")
            ),
            "2026/20261212-X-T5-IMG_0001.CR3"
        );
        assert!(
            ImportNaming::new(&Organise::Template(BY_DATE.to_owned()), None)
                .expect("valid")
                .uses_capture_facts()
        );
        assert!(
            !ImportNaming::new(&Organise::KeepFolders, None)
                .expect("valid")
                .uses_capture_facts()
        );
        // A source outside the root keeps no folders; no template escapes.
        assert_eq!(
            ImportNaming::new(&Organise::KeepFolders, None)
                .expect("valid")
                .relative(Path::new("/elsewhere"), &source, &facts),
            Path::new("IMG_0001.CR3")
        );
        for (organise, rename) in [
            ("../up", None),
            ("/abs", None),
            ("", None),
            ("{nope}", None),
            (BY_DATE, Some("a/b")),
            (BY_DATE, Some("")),
            (BY_DATE, Some("{original")),
        ] {
            assert!(
                ImportNaming::new(&Organise::Template(organise.to_owned()), rename).is_err(),
                "{organise:?} {rename:?}"
            );
        }
    }

    #[test]
    fn free_space_is_read_from_the_nearest_existing_folder() {
        let root = workspace("space");
        let free = free_space_for(&root.join("not/yet/made"));
        if cfg!(target_os = "macos") {
            assert!(free.is_some_and(|bytes| bytes > 0));
        }
        let _ = fs::remove_dir_all(root);
    }
}
