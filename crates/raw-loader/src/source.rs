use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use rawler::rawsource::RawSource;

use crate::decoder::{RawDecodeError, cancelled};

const CHUNK_BYTES: usize = 1024 * 1024;

pub(crate) fn open(path: &Path, cancel: Option<&AtomicBool>) -> Result<RawSource, RawDecodeError> {
    let io = |source| RawDecodeError::Io {
        path: path.to_path_buf(),
        source,
    };
    if cancelled(cancel) {
        return Err(RawDecodeError::Cancelled);
    }
    if is_local(path).map_err(io)? {
        return RawSource::new(path).map_err(io);
    }

    // A failed page fault on a network mapping can kill the process with SIGBUS.
    // Ordinary reads report the error instead.
    let file = File::open(path).map_err(io)?;
    let length = file.metadata().map_err(io)?.len();
    read_source(path, file, length, cancel)
}

fn read_source(
    path: &Path,
    mut file: impl Read,
    mut remaining: u64,
    cancel: Option<&AtomicBool>,
) -> Result<RawSource, RawDecodeError> {
    let io = |source| RawDecodeError::Io {
        path: path.to_path_buf(),
        source,
    };
    let mut bytes = Vec::new();
    loop {
        if cancelled(cancel) {
            return Err(RawDecodeError::Cancelled);
        }
        if remaining == 0 {
            break;
        }
        let count = remaining.min(CHUNK_BYTES as u64) as usize;
        bytes
            .try_reserve(count)
            .map_err(|error| io(io::Error::other(error)))?;
        let start = bytes.len();
        bytes.resize(start + count, 0);
        file.read_exact(&mut bytes[start..]).map_err(io)?;
        remaining -= count as u64;
    }
    Ok(RawSource::new_from_shared_vec(Arc::new(bytes)).with_path(path))
}

#[cfg(target_os = "macos")]
fn is_local(path: &Path) -> io::Result<bool> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    #[cfg(test)]
    if FORCE_BUFFERED.with(std::cell::Cell::get) {
        return Ok(false);
    }

    let path = CString::new(path.as_os_str().as_bytes())?;
    let mut stats = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: `path` is NUL-terminated and `statfs` initializes `stats` on success.
    if unsafe { libc::statfs(path.as_ptr(), stats.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let flags = unsafe { stats.assume_init() }.f_flags;
    Ok(flags & libc::MNT_LOCAL as u32 != 0)
}

#[cfg(not(target_os = "macos"))]
fn is_local(_path: &Path) -> io::Result<bool> {
    Ok(false)
}

#[cfg(all(test, target_os = "macos"))]
thread_local! {
    static FORCE_BUFFERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) fn with_buffered<T>(work: impl FnOnce() -> T) -> T {
    let previous = FORCE_BUFFERED.replace(true);
    let result = work();
    FORCE_BUFFERED.set(previous);
    result
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;

    #[test]
    fn a_read_error_after_the_first_chunk_keeps_the_path_and_io_error() {
        let path = Path::new("original.dng");
        let mut reads = 0;
        let reader = |buf: &mut [u8]| {
            reads += 1;
            if reads == 1 {
                assert_eq!(buf.len(), CHUNK_BYTES);
                Ok(buf.len())
            } else {
                Err(io::ErrorKind::ConnectionReset.into())
            }
        };
        let error = read_source(path, TestReader(reader), CHUNK_BYTES as u64 + 1, None)
            .expect_err("the read fails");
        assert!(matches!(error, RawDecodeError::Io { path: failed, source }
            if failed == path && source.kind() == io::ErrorKind::ConnectionReset));
        assert_eq!(reads, 2);
    }

    #[test]
    fn a_shortened_file_is_an_io_error() {
        let error = read_source(Path::new("original.dng"), &b"raw"[..], 4, None)
            .expect_err("the file ends early");
        assert!(matches!(error, RawDecodeError::Io { source, .. }
            if source.kind() == io::ErrorKind::UnexpectedEof));
    }

    #[test]
    fn cancellation_stops_before_the_next_chunk() {
        let cancel = AtomicBool::new(false);
        let reader = TestReader(|buf: &mut [u8]| {
            assert_eq!(buf.len(), CHUNK_BYTES);
            cancel.store(true, Ordering::Relaxed);
            Ok(buf.len())
        });
        let error = read_source(
            Path::new("original.dng"),
            reader,
            CHUNK_BYTES as u64 + 1,
            Some(&cancel),
        )
        .expect_err("cancelled after the first chunk");
        assert!(matches!(error, RawDecodeError::Cancelled));
    }

    struct TestReader<F>(F);

    impl<F: FnMut(&mut [u8]) -> io::Result<usize>> Read for TestReader<F> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            (self.0)(buf)
        }
    }
}
