//! Atomic placement of an encoded export: the bytes go to a hidden temporary
//! file in the destination folder, and only a complete file is ever given its
//! final name. A cancelled or failed export leaves nothing behind.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::ExportError;
use super::naming::{OverwritePolicy, numbered};

/// The files a batch has written, so that it never replaces its own output
/// or skips against it. Two names can reach one file: on a case-insensitive
/// or normalising volume (APFS, HFS+, NTFS) `Trip/P.jpg` and `trip/P.jpg` are
/// the same file, so besides the names this keeps each file's identity
/// (device and inode on Unix) and compares a candidate's.
#[derive(Debug, Default)]
pub(crate) struct Taken {
    paths: HashSet<PathBuf>,
    files: HashSet<FileId>,
}

impl Taken {
    /// Records `path`, just written.
    pub(crate) fn insert(&mut self, path: &Path) {
        self.paths.insert(path.to_path_buf());
        if let Some(id) = file_id(path) {
            self.files.insert(id);
        }
    }

    /// Whether `path` names a file this batch wrote.
    pub(crate) fn contains(&self, path: &Path) -> bool {
        self.paths.contains(path)
            || (!self.files.is_empty() && file_id(path).is_some_and(|id| self.files.contains(&id)))
    }
}

#[cfg(unix)]
type FileId = (u64, u64);

/// The file `path` reaches, if it exists.
#[cfg(unix)]
fn file_id(path: &Path) -> Option<FileId> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path)
        .ok()
        .map(|metadata| (metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
type FileId = PathBuf;

/// The file `path` reaches, if it exists: its canonical path, which has the
/// name as stored on disk.
#[cfg(not(unix))]
fn file_id(path: &Path) -> Option<FileId> {
    fs::canonicalize(path).ok()
}

/// Where an export ended up.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Placed {
    Written(PathBuf),
    /// [`OverwritePolicy::Skip`] found this file already there.
    Skipped(PathBuf),
}

/// The prefix of every temporary export file.
pub const TEMP_PREFIX: &str = ".lysarkiv-export-";

/// A temporary file that is removed unless it was renamed.
struct TempFile {
    path: PathBuf,
    armed: bool,
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn io_error(path: &Path, source: io::Error) -> ExportError {
    ExportError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Writes `bytes` to a temporary file next to `destination` and flushes it
/// to disk.
fn write_temp(destination: &Path, bytes: &[u8]) -> Result<TempFile, ExportError> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let folder = destination.parent().unwrap_or(Path::new("."));
    let path = folder.join(format!(
        "{TEMP_PREFIX}{}-{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let mut temp = TempFile { path, armed: false };
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp.path)
        .map_err(|source| io_error(&temp.path, source))?;
    temp.armed = true;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|source| io_error(&temp.path, source))?;
    Ok(temp)
}

/// Gives `temp` the name `candidate` only if no file has it. `Ok(false)` when
/// it is taken.
fn place_new(temp: &mut TempFile, candidate: &Path) -> Result<bool, ExportError> {
    match fs::hard_link(&temp.path, candidate) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        // Some volumes (exFAT, SMB) cannot hard-link; fall back to a checked
        // rename, which can only lose a race with another writer.
        Err(_) => {
            if candidate.exists() {
                return Ok(false);
            }
            fs::rename(&temp.path, candidate).map_err(|source| io_error(candidate, source))?;
            temp.armed = false;
            Ok(true)
        }
    }
}

/// Atomically writes `bytes` as `destination` under `policy`. Files in
/// `taken` were written earlier in the same batch and are always numbered
/// around, whatever the policy and however they are named, so a batch never
/// replaces its own output.
pub(crate) fn place(
    bytes: &[u8],
    destination: &Path,
    policy: OverwritePolicy,
    taken: &Taken,
    cancelled: impl Fn() -> bool,
) -> Result<Placed, ExportError> {
    // Held until the temporary file is renamed or removed: quitting (#234)
    // waits for it, or the export is skipped if the app is already quitting.
    let Some(_writing) = crate::writes::WRITES.enter() else {
        return Err(ExportError::Cancelled);
    };
    let mut temp = write_temp(destination, bytes)?;
    if cancelled() {
        return Err(ExportError::Cancelled);
    }
    let collides = taken.contains(destination);
    match policy {
        OverwritePolicy::Overwrite if !collides => {
            fs::rename(&temp.path, destination).map_err(|source| io_error(destination, source))?;
            temp.armed = false;
            Ok(Placed::Written(destination.to_path_buf()))
        }
        OverwritePolicy::Skip if !collides => {
            if place_new(&mut temp, destination)? {
                Ok(Placed::Written(destination.to_path_buf()))
            } else {
                Ok(Placed::Skipped(destination.to_path_buf()))
            }
        }
        OverwritePolicy::Overwrite | OverwritePolicy::Skip | OverwritePolicy::Number => {
            for n in 1..=u32::MAX {
                let candidate = numbered(destination, n);
                if taken.contains(&candidate) {
                    continue;
                }
                if place_new(&mut temp, &candidate)? {
                    return Ok(Placed::Written(candidate));
                }
            }
            Err(io_error(
                destination,
                io::Error::new(io::ErrorKind::AlreadyExists, "no free numbered name"),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("render-core-place-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).expect("scratch folder");
        folder
    }

    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(folder)
            .expect("list")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn policies_skip_number_and_overwrite() {
        let folder = scratch("policies");
        let target = folder.join("a.jpg");
        let none = Taken::default();
        let never = || false;
        assert_eq!(
            place(b"one", &target, OverwritePolicy::Skip, &none, never).expect("first"),
            Placed::Written(target.clone())
        );
        assert_eq!(
            place(b"two", &target, OverwritePolicy::Skip, &none, never).expect("skip"),
            Placed::Skipped(target.clone())
        );
        assert_eq!(fs::read(&target).expect("read"), b"one");
        assert_eq!(
            place(b"three", &target, OverwritePolicy::Number, &none, never).expect("number"),
            Placed::Written(folder.join("a-2.jpg"))
        );
        assert_eq!(
            place(b"four", &target, OverwritePolicy::Overwrite, &none, never).expect("overwrite"),
            Placed::Written(target.clone())
        );
        assert_eq!(fs::read(&target).expect("read"), b"four");
        assert_eq!(names(&folder), ["a-2.jpg", "a.jpg"], "no temporary files");
        fs::remove_dir_all(folder).expect("cleanup");
    }

    #[test]
    fn a_batch_never_replaces_its_own_output() {
        let folder = scratch("taken");
        let target = folder.join("a.jpg");
        for policy in [OverwritePolicy::Overwrite, OverwritePolicy::Skip] {
            let mut taken = Taken::default();
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).expect("folder");
            let Placed::Written(first) =
                place(b"1", &target, policy, &taken, || false).expect("first")
            else {
                panic!("first export is written");
            };
            taken.insert(&first);
            assert_eq!(
                place(b"2", &target, policy, &taken, || false).expect("second"),
                Placed::Written(folder.join("a-2.jpg")),
                "{policy:?}"
            );
        }
        fs::remove_dir_all(folder).expect("cleanup");
    }

    /// Two names for one file (here a folder and a link to it, `Alias`;
    /// on APFS also `Trip/` and `trip/`) are still the batch's own output:
    /// Overwrite and Skip number around it rather than replacing or
    /// skipping it.
    #[cfg(unix)]
    #[test]
    fn a_batch_never_replaces_its_own_output_under_another_name() {
        for policy in [OverwritePolicy::Overwrite, OverwritePolicy::Skip] {
            let folder = scratch(&format!("alias-{policy:?}"));
            let real = folder.join("Trip");
            fs::create_dir_all(&real).expect("folder");
            let alias = folder.join("Alias");
            std::os::unix::fs::symlink(&real, &alias).expect("link");
            let mut taken = Taken::default();
            let first = real.join("P.jpg");
            assert_eq!(
                place(b"1", &first, policy, &taken, || false).expect("first"),
                Placed::Written(first.clone())
            );
            taken.insert(&first);
            let other = alias.join("P.jpg");
            assert!(taken.contains(&other), "{policy:?}");
            assert!(!taken.contains(&alias.join("Q.jpg")), "{policy:?}");
            assert_eq!(
                place(b"2", &other, policy, &taken, || false).expect("second"),
                Placed::Written(alias.join("P-2.jpg")),
                "{policy:?}"
            );
            assert_eq!(fs::read(&first).expect("read"), b"1", "{policy:?}");
            assert_eq!(names(&real), ["P-2.jpg", "P.jpg"], "{policy:?}");
            fs::remove_dir_all(folder).expect("cleanup");
        }
    }

    #[test]
    fn cancelling_before_placement_leaves_no_file() {
        let folder = scratch("cancel");
        let target = folder.join("a.jpg");
        let result = place(
            b"bytes",
            &target,
            OverwritePolicy::Overwrite,
            &Taken::default(),
            || true,
        );
        assert!(matches!(result, Err(ExportError::Cancelled)));
        assert!(names(&folder).is_empty());
        fs::remove_dir_all(folder).expect("cleanup");
    }
}
