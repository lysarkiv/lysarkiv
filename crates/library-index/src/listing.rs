//! Listing one directory with each supported file's identity.
//!
//! On macOS a directory is read with `getattrlistbulk(2)`: one call returns
//! many entries with their type, size, times and file id, so a folder of a
//! thousand photos costs a handful of round trips on a network share instead
//! of one `stat` per file. Elsewhere, and where a file system refuses it, the
//! listing falls back to `read_dir` and a `metadata` call per supported file.
//! Both give the same [`FileIdentity`] for the same file version, so a
//! catalog written by one is not reindexed by the other.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::Path;

use catalog_sqlite::FileIdentity;

use crate::discover::{file_identity, is_supported};

/// What an entry of a listed directory is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Directory,
    /// A supported photo file, with its identity, or the error reading it.
    Photo(Result<FileIdentity, io::ErrorKind>),
}

/// One visible entry: a subdirectory or a supported file. Hidden entries
/// (a leading `.`), symbolic links and unsupported files are left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: OsString,
    pub kind: EntryKind,
}

/// How a directory was listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// `getattrlistbulk(2)`.
    Bulk,
    /// `read_dir` and a `metadata` per supported file.
    ReadDir,
}

/// Lists `directory`'s subdirectories and supported files, in no
/// particular order.
pub fn list(directory: &Path) -> io::Result<(Vec<Entry>, Method)> {
    #[cfg(target_os = "macos")]
    match bulk::list(directory) {
        Ok(entries) => return Ok((entries, Method::Bulk)),
        Err(error)
            if matches!(
                error.raw_os_error(),
                Some(libc::ENOTSUP | libc::EINVAL | libc::ENOSYS)
            ) => {}
        Err(error) => return Err(error),
    }
    list_with_read_dir(directory).map(|entries| (entries, Method::ReadDir))
}

/// [`list`] with `read_dir` and a `metadata` per supported file.
pub fn list_with_read_dir(directory: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(directory)? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        if name.as_encoded_bytes().first() == Some(&b'.') {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            entries.push(Entry {
                name,
                kind: EntryKind::Directory,
            });
        } else if file_type.is_file() && is_supported(Path::new(&name)) {
            let identity = fs::metadata(entry.path())
                .map(|metadata| file_identity(&metadata))
                .map_err(|error| error.kind());
            entries.push(Entry {
                name,
                kind: EntryKind::Photo(identity),
            });
        }
    }
    Ok(entries)
}

#[cfg(target_os = "macos")]
mod bulk {
    use std::ffi::{CString, OsStr, OsString};
    use std::io;
    use std::mem::size_of;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::path::Path;

    use catalog_sqlite::FileIdentity;

    use super::{Entry, EntryKind};
    use crate::discover::is_supported;

    /// `<sys/attr.h>`'s per-entry error, which `libc` does not define.
    const ATTR_CMN_ERROR: libc::attrgroup_t = 0x2000_0000;
    /// `<sys/vnode.h>`'s object types.
    const VREG: u32 = 1;
    const VDIR: u32 = 2;
    const BUFFER: usize = 256 * 1024;

    struct Directory(libc::c_int);

    impl Drop for Directory {
        fn drop(&mut self) {
            // SAFETY: the descriptor was opened by `list` and is closed once.
            unsafe { libc::close(self.0) };
        }
    }

    pub(super) fn list(directory: &Path) -> io::Result<Vec<Entry>> {
        let path = CString::new(directory.as_os_str().as_bytes())
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        // SAFETY: `path` is a valid NUL-terminated string.
        let fd = unsafe {
            libc::open(
                path.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let directory = Directory(fd);
        let mut request = libc::attrlist {
            bitmapcount: libc::ATTR_BIT_MAP_COUNT,
            reserved: 0,
            commonattr: libc::ATTR_CMN_RETURNED_ATTRS
                | ATTR_CMN_ERROR
                | libc::ATTR_CMN_NAME
                | libc::ATTR_CMN_DEVID
                | libc::ATTR_CMN_OBJTYPE
                | libc::ATTR_CMN_MODTIME
                | libc::ATTR_CMN_CHGTIME
                | libc::ATTR_CMN_FILEID,
            volattr: 0,
            dirattr: 0,
            fileattr: libc::ATTR_FILE_DATALENGTH,
            forkattr: 0,
        };
        // u64s, so every 8-byte read below stays inside an aligned buffer.
        let mut buffer = vec![0_u64; BUFFER / 8];
        let mut entries = Vec::new();
        loop {
            // SAFETY: `request` and `buffer` outlive the call and `buffer`
            // is `BUFFER` bytes long.
            let count = unsafe {
                libc::getattrlistbulk(
                    directory.0,
                    (&raw mut request).cast(),
                    buffer.as_mut_ptr().cast(),
                    BUFFER,
                    0,
                )
            };
            if count < 0 {
                return Err(io::Error::last_os_error());
            }
            if count == 0 {
                return Ok(entries);
            }
            // SAFETY: the buffer is plain bytes; reading it as `u8` is sound.
            let bytes = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), BUFFER) };
            let mut start = 0;
            for _ in 0..count {
                let length = read::<u32>(bytes, start)? as usize;
                if length == 0 || start + length > BUFFER {
                    return Err(io::Error::from(io::ErrorKind::InvalidData));
                }
                if let Some(entry) = parse(&bytes[start..start + length])? {
                    entries.push(entry);
                }
                start += length;
            }
        }
    }

    /// One packed entry: its length, the attributes returned, then each
    /// returned attribute in `<sys/attr.h>`'s order (the error first).
    fn parse(entry: &[u8]) -> io::Result<Option<Entry>> {
        let mut at = size_of::<u32>();
        let returned: libc::attribute_set_t = read(entry, at)?;
        at += size_of::<libc::attribute_set_t>();
        let common = returned.commonattr;
        let mut error = 0;
        if common & ATTR_CMN_ERROR != 0 {
            error = read::<u32>(entry, at)?;
            at += 4;
        }
        let mut name = None;
        if common & libc::ATTR_CMN_NAME != 0 {
            let reference: libc::attrreference_t = read(entry, at)?;
            let begin = at
                .checked_add_signed(reference.attr_dataoffset as isize)
                .ok_or(io::ErrorKind::InvalidData)?;
            let end = begin + reference.attr_length as usize;
            let text = entry.get(begin..end).ok_or(io::ErrorKind::InvalidData)?;
            let text = text.split(|byte| *byte == 0).next().unwrap_or_default();
            name = Some(OsString::from_vec(text.to_vec()));
            at += size_of::<libc::attrreference_t>();
        }
        let Some(name) = name else { return Ok(None) };
        if name.as_bytes().first() == Some(&b'.') {
            return Ok(None);
        }
        let mut device: i32 = 0;
        if common & libc::ATTR_CMN_DEVID != 0 {
            device = read(entry, at)?;
            at += size_of::<libc::dev_t>();
        }
        let mut kind = None;
        if common & libc::ATTR_CMN_OBJTYPE != 0 {
            kind = Some(read::<u32>(entry, at)?);
            at += 4;
        }
        let mut modified = None;
        if common & libc::ATTR_CMN_MODTIME != 0 {
            modified = Some(read::<libc::timespec>(entry, at)?);
            at += size_of::<libc::timespec>();
        }
        let mut changed = None;
        if common & libc::ATTR_CMN_CHGTIME != 0 {
            changed = Some(read::<libc::timespec>(entry, at)?);
            at += size_of::<libc::timespec>();
        }
        let mut file_id = None;
        if common & libc::ATTR_CMN_FILEID != 0 {
            file_id = Some(read::<u64>(entry, at)?);
            at += 8;
        }
        match kind {
            Some(VDIR) => {
                return Ok(Some(Entry {
                    name,
                    kind: EntryKind::Directory,
                }));
            }
            Some(VREG) if is_supported(Path::new(OsStr::new(&name))) => {}
            // A link, another kind of file, or one whose type the file
            // system could not say (with its error): a supported name is
            // reported unreadable, anything else is skipped.
            None if error != 0 && is_supported(Path::new(&name)) => {
                return Ok(Some(Entry {
                    name,
                    kind: EntryKind::Photo(Err(io::Error::from_raw_os_error(error as i32).kind())),
                }));
            }
            _ => return Ok(None),
        }
        let size = if returned.fileattr & libc::ATTR_FILE_DATALENGTH != 0 {
            Some(read::<libc::off_t>(entry, at)?)
        } else {
            None
        };
        let identity = match (error, size, modified, changed, file_id) {
            (0, Some(size), Some(modified), Some(changed), Some(file_id)) => Ok(FileIdentity {
                byte_size: size.max(0) as u64,
                modified_ns: nanoseconds(&modified),
                // As `discover::change_token` formats `stat`'s fields.
                change_token: format!(
                    "{}:{}:{}.{}",
                    device as u64, file_id, changed.tv_sec, changed.tv_nsec
                ),
            }),
            (0, ..) => Err(io::ErrorKind::Unsupported),
            (error, ..) => Err(io::Error::from_raw_os_error(error as i32).kind()),
        };
        Ok(Some(Entry {
            name,
            kind: EntryKind::Photo(identity),
        }))
    }

    /// Nanoseconds since the epoch as `SystemTime` gives them, 0 before it
    /// or past `i64`.
    fn nanoseconds(time: &libc::timespec) -> i64 {
        if time.tv_sec < 0 {
            return 0;
        }
        (time.tv_sec as i128 * 1_000_000_000 + time.tv_nsec as i128)
            .try_into()
            .unwrap_or(0)
    }

    fn read<T: Copy>(bytes: &[u8], at: usize) -> io::Result<T> {
        let end = at
            .checked_add(size_of::<T>())
            .ok_or(io::ErrorKind::InvalidData)?;
        let slice = bytes.get(at..end).ok_or(io::ErrorKind::InvalidData)?;
        // SAFETY: `slice` holds `size_of::<T>()` bytes and `T` is a plain
        // C value with no invalid bit patterns.
        Ok(unsafe { slice.as_ptr().cast::<T>().read_unaligned() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(mut entries: Vec<Entry>) -> Vec<Entry> {
        entries.sort_by(|left, right| left.name.cmp(&right.name));
        entries
    }

    #[test]
    fn both_listings_give_the_same_entries_and_identities() {
        let root = std::env::temp_dir().join(format!("library-listing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::create_dir_all(root.join(".hidden")).unwrap();
        for (name, size) in [
            ("a.raf", 10),
            ("B.PEF", 2000),
            ("notes.txt", 3),
            (".x.raf", 1),
        ] {
            fs::write(root.join(name), vec![1_u8; size]).unwrap();
        }
        // A name past one byte per character, as a Danish one would be.
        fs::write(root.join("Århus æblé.raf"), b"x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("a.raf"), root.join("link.raf")).unwrap();

        let (listed, method) = list(&root).unwrap();
        #[cfg(target_os = "macos")]
        assert_eq!(method, Method::Bulk);
        let _ = method;
        let listed = sorted(listed);
        let reference = sorted(list_with_read_dir(&root).unwrap());
        assert_eq!(listed, reference);
        let names: Vec<_> = listed
            .iter()
            .map(|entry| entry.name.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["B.PEF", "a.raf", "sub", "Århus æblé.raf"]);
        let size = listed
            .iter()
            .find_map(|entry| match &entry.kind {
                EntryKind::Photo(Ok(identity)) if entry.name == "B.PEF" => Some(identity.byte_size),
                _ => None,
            })
            .unwrap();
        assert_eq!(size, 2000);
        assert!(list(&root.join("missing")).is_err());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_large_directory_spans_several_bulk_calls() {
        let root =
            std::env::temp_dir().join(format!("library-listing-large-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        for index in 0..3000 {
            fs::write(
                root.join(format!("a-long-photo-file-name-{index:05}.raf")),
                b"x",
            )
            .unwrap();
        }
        let listed = sorted(list(&root).unwrap().0);
        assert_eq!(listed.len(), 3000);
        assert_eq!(listed, sorted(list_with_read_dir(&root).unwrap()));
        fs::remove_dir_all(&root).unwrap();
    }
}
