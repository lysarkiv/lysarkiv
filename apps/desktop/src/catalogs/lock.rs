//! An OS advisory lock, not a PID marker. A crash releases it automatically;
//! `lock` stays inside the bundle (unlinking it would split the lock).

use std::fs::{File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub struct CatalogLock {
    pub path: PathBuf,
    file: File,
}

#[cfg(unix)]
const INHERITED: &str = "LYSARKIV_CATALOG_LOCK";

#[cfg(unix)]
pub(crate) fn inherited_value() -> Option<std::ffi::OsString> {
    std::env::var_os(INHERITED).or_else(|| std::env::var_os("PHOTO_WORKFLOW_CATALOG_LOCK"))
}

impl CatalogLock {
    pub fn acquire(path: &Path) -> Result<Self, String> {
        let path = path
            .canonicalize()
            .map_err(|error| format!("Cannot open {}: {error}", path.display()))?;
        super::bundle::validate(&path)?;
        let lock_path = path.join(super::bundle::LOCK);
        #[cfg(unix)]
        if let Some(file) = inherited(&path, &lock_path)? {
            return Ok(Self { path, file });
        }
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let mut file = options
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .map_err(|error| format!("Cannot lock {}: {error}", path.display()))?;
        file.try_lock().map_err(|error| format!(
            "Cannot open {}: this archive is already open in another Lysarkiv instance, or its disk cannot lock files ({error}). Close the other instance and try again.",
            path.display()
        ))?;
        file.set_len(0)
            .and_then(|()| file.seek(SeekFrom::Start(0)).map(|_| ()))
            .and_then(|()| writeln!(file, "pid={}", std::process::id()))
            .map_err(|error| format!("Cannot write {}: {error}", lock_path.display()))?;
        Ok(Self { path, file })
    }

    /// exec keeps the destination descriptor and lock, but all old-catalog
    /// descriptors are close-on-exec. If exec fails the caller drops both.
    #[cfg(unix)]
    pub fn exec(&self, command: &mut std::process::Command) -> std::io::Error {
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;
        let fd = self.file.as_raw_fd();
        let inherited = match serde_json::to_string(&(std::process::id(), fd, &self.path)) {
            Ok(value) => value,
            Err(error) => return std::io::Error::new(std::io::ErrorKind::InvalidInput, error),
        };
        // SAFETY: fd belongs to self and remains open for this entire call.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) } < 0 {
            return std::io::Error::last_os_error();
        }
        command.env(INHERITED, inherited);
        let error = command.exec();
        // SAFETY: exec failed, so self still owns fd.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, flags) } < 0 {
            eprintln!(
                "archive: could not restore close-on-exec: {}",
                std::io::Error::last_os_error()
            );
        }
        error
    }
}

#[cfg(unix)]
fn inherited(path: &Path, lock_path: &Path) -> Result<Option<File>, String> {
    use std::os::fd::FromRawFd;
    use std::os::unix::fs::MetadataExt;
    static CHECKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if CHECKED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return Ok(None);
    }
    let Some(value) = inherited_value() else {
        return Ok(None);
    };
    let Ok((pid, fd, expected)) =
        serde_json::from_str::<(u32, i32, PathBuf)>(&value.to_string_lossy())
    else {
        return Err("Invalid inherited archive lock".into());
    };
    if pid != std::process::id() || expected != path || fd < 3 {
        return Err("Inherited archive lock does not match this launch".into());
    }
    // SAFETY: fcntl validates the supplied descriptor, returning a new,
    // independently owned descriptor, or -1. No ownership of fd is assumed.
    let duplicate = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    if duplicate < 0 {
        return Err("Inherited archive lock is no longer open".into());
    }
    // SAFETY: duplicate is a newly owned descriptor from fcntl.
    let file = unsafe { File::from_raw_fd(duplicate) };
    let actual = file.metadata().map_err(|error| error.to_string())?;
    let expected = std::fs::metadata(lock_path).map_err(|error| error.to_string())?;
    if actual.dev() != expected.dev() || actual.ino() != expected.ino() {
        return Err("Inherited archive lock points to a different file".into());
    }
    file.try_lock()
        .map_err(|error| format!("Cannot reclaim inherited archive lock: {error}"))?;
    // SAFETY: the inherited descriptor has now been validated and duplicated.
    unsafe { libc::close(fd) };
    Ok(Some(file))
}
