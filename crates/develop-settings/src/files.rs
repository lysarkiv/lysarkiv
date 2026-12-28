//! Replacing a file whole: the bytes go to a hidden temporary file beside
//! it, which is renamed into place, so a reader (or the next launch, after
//! a crash or a forced quit) sees the old file or the new one, never half.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The next thread's number, for [`temporary_path`].
static THREADS: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// This thread's number: two threads writing beside each other (an
    /// import on a worker and a save on the UI thread) never share a
    /// temporary file.
    static THREAD: u64 = THREADS.fetch_add(1, Ordering::Relaxed);
}

/// Whether the new bytes reach the disk before the rename.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flush {
    /// Flushed to the disk first, so even a power loss leaves a whole
    /// file: for what the user made or chose (presets, the panel layout,
    /// the session).
    Durable,
    /// Left to the system: for caches, which are rebuilt when lost.
    Cache,
}

/// Writes `bytes` to [`temporary_path`] and renames it to `path`, making
/// `path`'s folder if needed. On an error, `path` is left as it was and the
/// temporary file is removed.
pub fn write_atomically(path: &Path, bytes: &[u8], flush: Flush) -> io::Result<()> {
    let temporary = temporary_path(path);
    if let Some(dir) = temporary.parent() {
        fs::create_dir_all(dir)?;
    }
    let written = (|| {
        let mut file = File::create(&temporary)?;
        file.write_all(bytes)?;
        if flush == Flush::Durable {
            file.sync_all()?;
        }
        drop(file);
        fs::rename(&temporary, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

/// Where [`write_atomically`] writes `path`'s bytes before the rename: a
/// hidden file beside it, named for this process and thread.
pub fn temporary_path(path: &Path) -> PathBuf {
    let dir = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_owned());
    let thread = THREAD.with(|thread| *thread);
    dir.join(format!(".{name}.{}-{thread}.tmp", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(test: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("lysarkiv-files-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_write_replaces_the_file_and_leaves_no_temporary_file() {
        let dir = scratch("replace");
        let path = dir.join("sub").join("kept.json");
        write_atomically(&path, b"first", Flush::Durable).unwrap();
        write_atomically(&path, b"second", Flush::Cache).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert_eq!(fs::read_dir(dir.join("sub")).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_write_leaves_the_old_file_whole() {
        let dir = scratch("failed");
        let path = dir.join("kept.json");
        write_atomically(&path, b"whole", Flush::Durable).unwrap();
        // A write that cannot finish: its temporary file cannot be made.
        fs::create_dir(temporary_path(&path)).unwrap();
        assert!(write_atomically(&path, b"half", Flush::Durable).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"whole");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_temporary_file_left_by_a_crash_is_overwritten() {
        let dir = scratch("crash");
        let path = dir.join("kept.json");
        fs::write(temporary_path(&path), b"ha").unwrap();
        write_atomically(&path, b"whole", Flush::Durable).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"whole");
        assert!(!temporary_path(&path).exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn threads_writing_the_same_file_never_share_a_temporary_file() {
        let dir = scratch("threads");
        let path = dir.join("kept.json");
        std::thread::scope(|scope| {
            for thread in 0..8u8 {
                let path = &path;
                scope.spawn(move || {
                    for _ in 0..50 {
                        write_atomically(path, &[thread; 64], Flush::Cache).unwrap();
                    }
                });
            }
        });
        let bytes = fs::read(&path).unwrap();
        assert!(bytes.len() == 64 && bytes.iter().all(|byte| *byte == bytes[0]));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "no temporary file");
        fs::remove_dir_all(dir).unwrap();
    }
}
