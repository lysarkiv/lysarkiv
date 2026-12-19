//! The system Trash (#316): `NSFileManager trashItemAtURL:resultingItemURL:error:`
//! on macOS, the Finder's own Move to Trash, so Put Back works there too.
//! It moves; it never deletes. Elsewhere there is no system Trash yet and
//! every photo is reported as not moved.

use std::io;
use std::path::{Path, PathBuf};

use library_index::Trash;

/// The user's Trash.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemTrash;

#[cfg(target_os = "macos")]
impl Trash for SystemTrash {
    fn has_trash(&self, path: &Path) -> Option<bool> {
        use objc2_foundation::{
            NSFileManager, NSSearchPathDirectory, NSSearchPathDomainMask, NSURL,
        };

        objc2::rc::autoreleasepool(|_| {
            let url = NSURL::from_file_path(path)?;
            match NSFileManager::defaultManager()
                .URLForDirectory_inDomain_appropriateForURL_create_error(
                    NSSearchPathDirectory::TrashDirectory,
                    NSSearchPathDomainMask::UserDomainMask,
                    Some(&url),
                    false,
                ) {
                Ok(_) => Some(true),
                Err(error) if trash_unsupported(&error) => Some(false),
                Err(_) => None,
            }
        })
    }

    fn trash(&self, path: &Path) -> io::Result<PathBuf> {
        // Many files move on a worker thread: what Cocoa autoreleases for
        // each is released with it.
        objc2::rc::autoreleasepool(|_| trash_item(path))
    }
}

#[cfg(target_os = "macos")]
fn trash_unsupported(error: &objc2_foundation::NSError) -> bool {
    let domain = error.domain().to_string();
    (domain == "NSCocoaErrorDomain" && error.code() == 3328)
        || (domain == "NSPOSIXErrorDomain" && error.code() == libc::ENOTSUP as isize)
}

#[cfg(target_os = "macos")]
fn trash_item(path: &Path) -> io::Result<PathBuf> {
    use objc2_foundation::{NSFileManager, NSURL};

    // Cocoa error codes (FoundationErrors.h).
    const NO_SUCH_FILE: isize = 4;
    const NO_PERMISSION: isize = 513;
    const VOLUME_READ_ONLY: isize = 642;

    let url = NSURL::from_file_path(path)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a file path"))?;
    let manager = NSFileManager::defaultManager();
    let mut resulting = None;
    if let Err(error) = manager.trashItemAtURL_resultingItemURL_error(&url, Some(&mut resulting)) {
        if trash_unsupported(&error) {
            return Err(library_index::no_trash());
        }
        let cocoa = error.domain().to_string() == "NSCocoaErrorDomain";
        let kind = match error.code() {
            VOLUME_READ_ONLY if cocoa => io::ErrorKind::ReadOnlyFilesystem,
            NO_SUCH_FILE if cocoa => io::ErrorKind::NotFound,
            NO_PERMISSION if cocoa => io::ErrorKind::PermissionDenied,
            _ => io::ErrorKind::Other,
        };
        return Err(io::Error::new(
            kind,
            error.localizedDescription().to_string(),
        ));
    }
    // Moved: say where, so Undo can move it back. Without that it is
    // still in the Trash, where the Finder's Put Back finds it.
    resulting
        .and_then(|url| url.to_file_path())
        .filter(|trashed| trashed.symlink_metadata().is_ok())
        .ok_or_else(|| io::Error::other("moved to the Trash, but the Trash did not say where"))
}

#[cfg(not(target_os = "macos"))]
impl Trash for SystemTrash {
    fn has_trash(&self, _path: &Path) -> Option<bool> {
        Some(false)
    }

    fn trash(&self, _path: &Path) -> io::Result<PathBuf> {
        Err(library_index::no_trash())
    }
}
