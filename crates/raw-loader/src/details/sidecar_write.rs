//! Writing `.xmp` sidecars beside photos (#191).
//!
//! - **Which photos:** RAW files, JPEGs and DNGs (decision 3); anything else
//!   is [`SidecarWriteError::Unsupported`].
//! - **Which file:** the existing sidecar the reader would read
//!   ([`super::read_xmp_sidecar`]'s order: `NAME.xmp`, `NAME.XMP`,
//!   `NAME.EXT.xmp`), keeping its name as it is on disk; else a new
//!   `NAME.xmp`. A JPEG or DNG that shares its name with another photo in
//!   the folder (a RAW+JPEG or RAW+DNG pair) only ever uses `NAME.EXT.xmp`,
//!   so it never writes into the other photo's sidecar, and only that
//!   file's stamp counts for its conflict check. The reader falls back to
//!   `NAME.xmp` until the paired photo has its own readable sidecar.
//! - **Merging:** [`super::merge_xmp_packet`] keeps every property we don't
//!   own (decision 5). A sidecar it cannot read is left alone.
//! - **Changed since we read it** (decision 4): with
//!   [`SidecarExpectation::Unchanged`] the write is refused with
//!   [`SidecarWriteError::Conflict`] when the photo's sidecar stamps differ
//!   from the ones given. They are checked before reading, after reading and
//!   again just before the rename.
//! - **Backup** (decision 5): [`SidecarBackup::Once`] copies an existing
//!   sidecar to `SIDECAR.lysarkiv-backup` before its first change, unless a
//!   current or legacy backup already exists.
//! - **Atomic:** the new bytes go to a hidden temporary file in the same
//!   folder, are flushed to disk (`fsync`), and are renamed over the
//!   sidecar; the folder is flushed after. A failure at any step leaves the
//!   old sidecar whole and removes the temporary file.
//! - **Recording first:** [`write_xmp_sidecar_with`] tells the caller the
//!   stamp the sidecar will have just before the rename, so a catalog can
//!   record its write before another reader can see the new file.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use photo_metadata::{SidecarStamp, formats};

use super::limits::MAX_XMP;
use super::xmp::merge::{self, MergeError, SidecarUpdate};
use super::{sidecar_candidates, xmp_sidecar_stamps};

/// What the photo's sidecars must still be for the write to go ahead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidecarExpectation {
    /// Merge into whatever is there now. A change during the write is
    /// still a conflict.
    Any,
    /// The photo's sidecar stamps ([`xmp_sidecar_stamps`]) as the catalog
    /// last read or wrote them, in any order; empty means no sidecar. Only
    /// the stamps of the files this photo may write count: for a paired
    /// JPEG or DNG, `NAME.xmp` belongs to the other photo and is ignored.
    Unchanged(Vec<SidecarStamp>),
}

/// Whether to keep a copy of an existing sidecar before changing it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidecarBackup {
    Skip,
    /// Copy it to `SIDECAR.lysarkiv-backup` unless a backup already exists.
    Once,
}

/// Which existing sidecars may be changed.
#[derive(Clone, Copy, Debug, Default)]
pub enum SidecarExisting<'a> {
    #[default]
    Merge,
    /// Only a sidecar the catalog created, and only at its last written stamp.
    AppCreated(Option<&'a SidecarStamp>),
}

/// One sidecar write.
#[derive(Clone, Debug)]
pub struct SidecarWrite<'a> {
    pub update: SidecarUpdate<'a>,
    pub expected: SidecarExpectation,
    pub backup: SidecarBackup,
    pub existing: SidecarExisting<'a>,
}

/// What a write did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidecarWritten {
    /// The sidecar's file name, beside the photo.
    pub file_name: String,
    /// Whether the file was replaced or made. `false` when the merge
    /// changed nothing, or there was no sidecar and nothing to write.
    pub written: bool,
    /// Whether the sidecar is new.
    pub created: bool,
    /// The backup's file name, when this write made one.
    pub backup: Option<String>,
    /// The photo's sidecar stamps after the write, for the catalog to
    /// expect next time.
    pub stamps: Vec<SidecarStamp>,
    /// Stamp of the exact file installed by the rename, not a later stat.
    pub installed: Option<SidecarStamp>,
    /// Stamp of the file that was merged, if there was one.
    pub previous: Option<SidecarStamp>,
}

/// The sidecar about to be installed, passed to [`write_xmp_sidecar_with`]'s
/// hook after the last change check and just before the rename.
#[derive(Clone, Copy, Debug)]
pub struct SidecarInstall<'a> {
    /// The stamp the sidecar will have; the rename keeps it.
    pub installed: &'a SidecarStamp,
    /// Whether the sidecar is new.
    pub created: bool,
    /// Stamp of the file being replaced, if there is one.
    pub previous: Option<&'a SidecarStamp>,
}

/// Why a sidecar was not written. The files on disk are as they were.
#[derive(Debug)]
pub enum SidecarWriteError {
    /// The photo is not a RAW file, JPEG or DNG.
    Unsupported,
    /// The sidecars changed since the catalog read them: their stamps now.
    Conflict {
        current: Vec<SidecarStamp>,
    },
    /// The sidecar's name is taken by a link, a folder or something else
    /// that is not a plain file.
    NotAFile(String),
    /// The sidecar is read-only, or we may not write it. Lightroom and
    /// Bridge leave such a sidecar alone too.
    NotWritable(String),
    /// Catalog policy does not allow merging this existing sidecar.
    External(String),
    Merge(MergeError),
    Io(io::Error),
    /// The hook given to [`write_xmp_sidecar_with`] refused the install.
    Hook(String),
}

impl fmt::Display for SidecarWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => {
                f.write_str("sidecars are written for RAW, JPEG and DNG files only")
            }
            Self::Conflict { .. } => f.write_str("the sidecar changed since it was last read"),
            Self::NotAFile(name) => write!(f, "{name} is not a plain file"),
            Self::NotWritable(name) => write!(f, "{name} is read-only"),
            Self::External(name) => write!(f, "{name} was created or changed outside this archive"),
            Self::Merge(error) => error.fmt(f),
            Self::Io(error) => error.fmt(f),
            Self::Hook(error) => f.write_str(error),
        }
    }
}

impl std::error::Error for SidecarWriteError {}

impl From<io::Error> for SidecarWriteError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<MergeError> for SidecarWriteError {
    fn from(error: MergeError) -> Self {
        Self::Merge(error)
    }
}

/// What a backup file is called: the sidecar's name plus this.
pub const SIDECAR_BACKUP_SUFFIX: &str = ".lysarkiv-backup";
const LEGACY_BACKUP_SUFFIX: &str = ".pwl-backup";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Raw,
    /// JPEG and DNG: formats other apps often write metadata into.
    JpegOrDng,
}

fn kind(photo: &Path) -> Option<Kind> {
    let extension = photo.extension()?.to_str()?;
    if extension.eq_ignore_ascii_case("jpg")
        || extension.eq_ignore_ascii_case("jpeg")
        || extension.eq_ignore_ascii_case("dng")
    {
        Some(Kind::JpegOrDng)
    } else {
        formats::raw_format(extension).map(|_| Kind::Raw)
    }
}

/// Whether another RAW, JPEG or DNG in the folder has `photo`'s name
/// without the extension.
fn has_paired_photo(photo: &Path) -> bool {
    let own = photo
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default();
    formats::raw_extensions()
        .chain(["jpg", "jpeg"])
        .filter(|extension| !extension.eq_ignore_ascii_case(own))
        .flat_map(|extension| [extension.to_owned(), extension.to_ascii_uppercase()])
        .any(|extension| fs::symlink_metadata(photo.with_extension(extension)).is_ok())
}

pub(super) fn uses_private_sidecar(photo: &Path) -> bool {
    kind(photo) == Some(Kind::JpegOrDng) && has_paired_photo(photo)
}

/// The sidecars `photo` may write, in the reader's order: all of them,
/// except that a JPEG or DNG paired with another photo of the same name
/// keeps to its own `NAME.EXT.xmp`, as `NAME.xmp` belongs to that photo.
fn writing_candidates(photo: &Path) -> Option<Vec<PathBuf>> {
    kind(photo)?;
    let mut candidates = sidecar_candidates(photo);
    if uses_private_sidecar(photo) {
        candidates.drain(..candidates.len().saturating_sub(1));
    }
    Some(candidates)
}

/// The stamps among `stamps` of the sidecars `photo` may write.
fn own_stamps(candidates: &[PathBuf], stamps: &[SidecarStamp]) -> Vec<SidecarStamp> {
    stamps
        .iter()
        .filter(|stamp| {
            candidates
                .iter()
                .any(|candidate| candidate.file_name() == Some(stamp.file_name.as_ref()))
        })
        .cloned()
        .collect()
}

/// The sidecar [`write_xmp_sidecar`] would write for `photo`; `None` when
/// the photo is not a RAW file, JPEG or DNG.
pub fn sidecar_path_for_writing(photo: &Path) -> Option<PathBuf> {
    let candidates = writing_candidates(photo)?;
    Some(path_for_writing(&candidates))
}

fn path_for_writing(candidates: &[PathBuf]) -> PathBuf {
    let existing = candidates
        .iter()
        .find(|candidate| fs::symlink_metadata(candidate).is_ok());
    existing.map_or_else(|| candidates[0].clone(), |path| name_on_disk(path))
}

/// `path` with its file name as the folder lists it: on a file system that
/// ignores case, `NAME.xmp` may be `NAME.XMP` on disk.
fn name_on_disk(path: &Path) -> PathBuf {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return path.to_owned();
    };
    let folder = if folder.as_os_str().is_empty() {
        Path::new(".")
    } else {
        folder
    };
    let Ok(entries) = fs::read_dir(folder) else {
        return path.to_owned();
    };
    let mut similar = None;
    for entry in entries.flatten() {
        let entry_name = entry.file_name();
        if entry_name == name {
            return path.to_owned();
        }
        if similar.is_none()
            && entry_name
                .to_str()
                .zip(name.to_str())
                .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
        {
            similar = Some(entry_name);
        }
    }
    similar.map_or_else(|| path.to_owned(), |name| path.with_file_name(name))
}

/// Merges `write.update` into `photo`'s sidecar, or makes one. See the
/// module documentation for which file, the checks and the guarantees.
pub fn write_xmp_sidecar(
    photo: &Path,
    write: &SidecarWrite<'_>,
) -> Result<SidecarWritten, SidecarWriteError> {
    write_xmp_sidecar_with(photo, write, &mut |_| Ok(()))
}

/// [`write_xmp_sidecar`], calling `before_install` once the new sidecar is
/// flushed, just before the rename. The sidecar is checked for outside
/// changes after the hook, which may wait on the catalog, so nothing saved
/// in the meantime is overwritten. An error from the hook cancels the
/// write. When the final check or the rename then fails, the caller must
/// undo whatever `before_install` recorded.
pub fn write_xmp_sidecar_with(
    photo: &Path,
    write: &SidecarWrite<'_>,
    before_install: &mut dyn FnMut(&SidecarInstall<'_>) -> Result<(), String>,
) -> Result<SidecarWritten, SidecarWriteError> {
    let candidates = writing_candidates(photo).ok_or(SidecarWriteError::Unsupported)?;
    let plan = merge::plan(&write.update)?;
    let undated = merge::plan(&SidecarUpdate {
        metadata_date: None,
        ..write.update
    })?;

    let all = xmp_sidecar_stamps(photo);
    let current = own_stamps(&candidates, &all);
    check(&write.expected, &candidates, &current, &all)?;
    let path = path_for_writing(&candidates);
    let file_name = file_name(&path);
    let previous = current
        .iter()
        .find(|entry| entry.file_name == file_name)
        .or_else(|| {
            current
                .iter()
                .find(|entry| entry.file_name.eq_ignore_ascii_case(&file_name))
        })
        .map(|entry| SidecarStamp {
            file_name: file_name.clone(),
            ..entry.clone()
        });
    if let SidecarExisting::AppCreated(stamp) = write.existing
        && fs::symlink_metadata(&path).is_ok()
        && (stamp.is_none() || stamp != previous.as_ref())
    {
        return Err(SidecarWriteError::External(file_name));
    }
    let existing = read_existing(&path, &file_name)?;
    let unchanged = || -> Result<(), SidecarWriteError> {
        let now = xmp_sidecar_stamps(photo);
        if same_stamps(&own_stamps(&candidates, &now), &current) {
            Ok(())
        } else {
            Err(SidecarWriteError::Conflict { current: now })
        }
    };
    unchanged()?;

    let not_written = |stamps| SidecarWritten {
        file_name: file_name.clone(),
        written: false,
        created: false,
        backup: None,
        stamps,
        installed: None,
        previous: previous.clone(),
    };
    let Some((bytes, permissions)) = existing else {
        if plan.sets_nothing() {
            return Ok(not_written(all));
        }
        let merged = merge::merge(None, &plan)?;
        let installed = replace(
            &path,
            &merged,
            None,
            &mut |stamp| {
                install(before_install, stamp, true, None)?;
                unchanged()
            },
            true,
        )?;
        return Ok(SidecarWritten {
            written: true,
            created: true,
            stamps: xmp_sidecar_stamps(photo),
            installed,
            ..not_written(Vec::new())
        });
    };
    if merge::merge(Some(&bytes), &undated)? == bytes {
        return Ok(not_written(all));
    }
    let merged = merge::merge(Some(&bytes), &plan)?;
    let backup = match write.backup {
        SidecarBackup::Once => make_backup(&path, &bytes)?,
        SidecarBackup::Skip => None,
    };
    let installed = replace(
        &path,
        &merged,
        Some(permissions),
        &mut |stamp| {
            install(before_install, stamp, false, previous.as_ref())?;
            unchanged()
        },
        true,
    )?;
    Ok(SidecarWritten {
        written: true,
        backup,
        stamps: xmp_sidecar_stamps(photo),
        installed,
        ..not_written(Vec::new())
    })
}

fn install(
    hook: &mut dyn FnMut(&SidecarInstall<'_>) -> Result<(), String>,
    stamp: Option<&SidecarStamp>,
    created: bool,
    previous: Option<&SidecarStamp>,
) -> Result<(), SidecarWriteError> {
    let Some(installed) = stamp else {
        return Ok(());
    };
    hook(&SidecarInstall {
        installed,
        created,
        previous,
    })
    .map_err(SidecarWriteError::Hook)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn same_stamps(a: &[SidecarStamp], b: &[SidecarStamp]) -> bool {
    let sorted = |stamps: &[SidecarStamp]| {
        let mut stamps = stamps.to_vec();
        stamps.sort_by(|a, b| {
            (&a.file_name, a.byte_size, a.modified_ns).cmp(&(
                &b.file_name,
                b.byte_size,
                b.modified_ns,
            ))
        });
        stamps
    };
    sorted(a) == sorted(b)
}

fn check(
    expected: &SidecarExpectation,
    candidates: &[PathBuf],
    current: &[SidecarStamp],
    all: &[SidecarStamp],
) -> Result<(), SidecarWriteError> {
    match expected {
        SidecarExpectation::Any => Ok(()),
        SidecarExpectation::Unchanged(stamps)
            if same_stamps(&own_stamps(candidates, stamps), current) =>
        {
            Ok(())
        }
        SidecarExpectation::Unchanged(_) => Err(SidecarWriteError::Conflict {
            current: all.to_vec(),
        }),
    }
}

/// The sidecar's bytes and permissions; `None` when there is none.
fn read_existing(
    path: &Path,
    file_name: &str,
) -> Result<Option<(Vec<u8>, fs::Permissions)>, SidecarWriteError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if !metadata.file_type().is_file() {
        return Err(SidecarWriteError::NotAFile(file_name.to_owned()));
    }
    // The rename only needs a writable folder, so a read-only sidecar
    // would be replaced without this check. Opening it for writing (without
    // truncating) also catches one owned by someone else, or locked.
    let not_writable = || SidecarWriteError::NotWritable(file_name.to_owned());
    if metadata.permissions().readonly() {
        return Err(not_writable());
    }
    match OpenOptions::new().write(true).open(path) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            return Err(not_writable());
        }
        Err(error) => return Err(error.into()),
    }
    if metadata.len() > MAX_XMP as u64 {
        return Err(MergeError::Unreadable.into());
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_XMP as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_XMP {
        return Err(MergeError::Unreadable.into());
    }
    Ok(Some((bytes, metadata.permissions())))
}

/// Copies `bytes` (the sidecar as read) to `SIDECAR.lysarkiv-backup`, the same
/// atomic way, unless a backup exists already.
fn make_backup(path: &Path, bytes: &[u8]) -> Result<Option<String>, SidecarWriteError> {
    let with_suffix = |suffix| {
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(suffix);
        path.with_file_name(name)
    };
    let backup = with_suffix(SIDECAR_BACKUP_SUFFIX);
    for candidate in [&backup, &with_suffix(LEGACY_BACKUP_SUFFIX)] {
        match fs::symlink_metadata(candidate) {
            Ok(_) => return Ok(None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    replace(&backup, bytes, None, &mut |_| Ok(()), false)?;
    Ok(Some(file_name(&backup)))
}

/// A hidden temporary file beside `path`, unique to this process and call.
fn temporary_path(path: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut name = std::ffi::OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
    name.push(format!(
        ".lysarkiv-{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    path.with_file_name(name)
}

/// Writes `bytes` to a temporary file beside `path`, flushes it, runs
/// `before_rename` with the file's stamp (when `stamp`) and renames it over
/// `path`. On any error `path` is as it was and the temporary file is gone.
fn replace(
    path: &Path,
    bytes: &[u8],
    permissions: Option<fs::Permissions>,
    before_rename: &mut dyn FnMut(Option<&SidecarStamp>) -> Result<(), SidecarWriteError>,
    stamp: bool,
) -> Result<Option<SidecarStamp>, SidecarWriteError> {
    let temporary = temporary_path(path);
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)?;
        }
        file.sync_all()?;
        let installed = if stamp {
            let metadata = file.metadata()?;
            let modified_ns = metadata
                .modified()?
                .duration_since(std::time::UNIX_EPOCH)
                .ok()
                .and_then(|duration| i64::try_from(duration.as_nanos()).ok())
                .ok_or_else(|| io::Error::other("sidecar modification time is out of range"))?;
            Some(SidecarStamp {
                file_name: file_name(path),
                byte_size: metadata.len(),
                modified_ns,
            })
        } else {
            None
        };
        drop(file);
        before_rename(installed.as_ref())?;
        fs::rename(&temporary, path)?;
        Ok(installed)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
        return result;
    }
    // The rename is durable once the folder is flushed; some file systems
    // cannot flush a folder, and the file itself is already on disk.
    if let Some(folder) = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
    {
        let _ = File::open(folder).and_then(|folder| folder.sync_all());
    }
    result
}

#[cfg(test)]
mod tests;
