//! Finding supported files under a root, and their cheap identity and
//! content fingerprint.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use catalog_sqlite::{FileIdentity, SourceFile};
use sha2::{Digest, Sha256};

use crate::listing::{EntryKind, Method, list};

/// Bytes hashed from each end of a file for its fingerprint.
pub const FINGERPRINT_SPAN: u64 = 64 * 1024;
/// Prefix naming the fingerprint algorithm, so a later full-content hash can
/// coexist with older values.
pub const FINGERPRINT_SCHEME: &str = "sha256-headtail-v1";

/// Whether the library indexes `path`: its extension (compared
/// case-insensitively) is one of `raw-loader`'s formats
/// ([`raw_loader::RAW_FORMATS`], #275). A file of an unsupported camera or
/// mode is indexed as unsupported, with the reason, not left out.
pub fn is_supported(path: &Path) -> bool {
    raw_loader::formats::is_raw_path(path)
}

/// The identity of the file version at `path`: size, modification time and
/// change token. Reads metadata only.
pub fn file_identity(metadata: &fs::Metadata) -> FileIdentity {
    let modified_ns = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .and_then(|elapsed| i64::try_from(elapsed.as_nanos()).ok())
        .unwrap_or(0);
    FileIdentity {
        byte_size: metadata.len(),
        modified_ns,
        change_token: change_token(metadata),
    }
}

#[cfg(unix)]
fn change_token(metadata: &fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    format!(
        "{}:{}:{}.{}",
        metadata.dev(),
        metadata.ino(),
        metadata.ctime(),
        metadata.ctime_nsec()
    )
}

#[cfg(not(unix))]
fn change_token(metadata: &fs::Metadata) -> String {
    let created = metadata
        .created()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!("created:{created}")
}

/// A content fingerprint over the size and the first and last
/// [`FINGERPRINT_SPAN`] bytes. It distinguishes edited or replaced files
/// cheaply and will let a later version recognize moved files; it is not a
/// full-content hash. Reads the file, never writes it.
pub fn fingerprint(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    fingerprint_file(&mut file, size)
}

/// Do not use a fingerprint sampled from a different version than the listing.
pub(crate) fn fingerprint_if_current(source: &SourceFile) -> io::Result<Option<String>> {
    let mut file = File::open(&source.path)?;
    if file_identity(&file.metadata()?) != source.identity {
        return Ok(None);
    }
    let sample = fingerprint_file(&mut file, source.identity.byte_size)?;
    let after = fs::symlink_metadata(&source.path)?;
    Ok((after.is_file() && file_identity(&after) == source.identity).then_some(sample))
}

fn fingerprint_file(file: &mut File, size: u64) -> io::Result<String> {
    let mut hasher = Sha256::new();
    hasher.update(size.to_le_bytes());
    let mut buffer = vec![0; FINGERPRINT_SPAN as usize];
    let head = read_up_to(file, &mut buffer)?;
    hasher.update(&buffer[..head]);
    if size > FINGERPRINT_SPAN {
        let start = (size - FINGERPRINT_SPAN).max(head as u64);
        file.seek(SeekFrom::Start(start))?;
        let tail = read_up_to(file, &mut buffer)?;
        hasher.update(&buffer[..tail]);
    }
    Ok(format!("{FINGERPRINT_SCHEME}:{}", hex(&hasher.finalize())))
}

fn read_up_to(file: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read(&mut buffer[filled..])? {
            0 => break,
            read => filled += read,
        }
    }
    Ok(filled)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
}

/// A depth-first walk yielding supported files in component-wise path order
/// (the order [`catalog_sqlite::Library::photos_under`] returns): each
/// directory's entries are visited sorted by name, and a subdirectory is
/// walked completely before its next sibling. Hidden entries (leading `.`),
/// symbolic links and macOS packages below the root ([`is_package`]) are
/// skipped; unreadable directories (and directories
/// holding a file whose metadata could not be read) are recorded and
/// skipped. Only metadata is read, a directory at a time
/// ([`crate::listing::list`]).
pub struct Discovery {
    /// Each frame holds a directory's remaining entries, reversed.
    frames: Vec<Vec<(PathBuf, EntryKind)>>,
    unreadable: Vec<(PathBuf, io::Error)>,
    /// Directories listed, and with `getattrlistbulk`.
    listed: (u64, u64),
}

impl Discovery {
    pub fn new(root: &Path) -> Self {
        let mut discovery = Self {
            frames: Vec::new(),
            unreadable: Vec::new(),
            listed: (0, 0),
        };
        discovery.enter(root.to_path_buf());
        discovery
    }

    /// Directories that could not be listed so far.
    pub fn unreadable(&self) -> &[(PathBuf, io::Error)] {
        &self.unreadable
    }

    /// How many directories were listed so far, and how many of them with
    /// `getattrlistbulk`.
    pub fn listed(&self) -> (u64, u64) {
        self.listed
    }

    /// The next up to `limit` files.
    pub fn next_batch(&mut self, limit: usize) -> Vec<SourceFile> {
        self.by_ref().take(limit.max(1)).collect()
    }

    fn enter(&mut self, directory: PathBuf) {
        let (entries, method) = match list(&directory) {
            Ok(listed) => listed,
            Err(error) => {
                self.unreadable.push((directory, error));
                return;
            }
        };
        self.listed.0 += 1;
        if method == Method::Bulk {
            self.listed.1 += 1;
        }
        let mut entries: Vec<(PathBuf, EntryKind)> = entries
            .into_iter()
            .map(|entry| (directory.join(entry.name), entry.kind))
            .collect();
        entries.sort_by(|left, right| right.0.cmp(&left.0));
        self.frames.push(entries);
    }
}

impl Iterator for Discovery {
    type Item = SourceFile;

    fn next(&mut self) -> Option<SourceFile> {
        loop {
            let frame = self.frames.last_mut()?;
            let Some((path, kind)) = frame.pop() else {
                self.frames.pop();
                continue;
            };
            match kind {
                // Another app's library: not ours to read, and macOS
                // refuses it anyway (#411).
                EntryKind::Directory if is_package(&path) => {}
                EntryKind::Directory => self.enter(path),
                EntryKind::Photo(_) if path.to_str().is_none() => {}
                EntryKind::Photo(Ok(identity)) => return Some(SourceFile { identity, path }),
                // Deleted since the listing: simply not there.
                EntryKind::Photo(Err(io::ErrorKind::NotFound)) => {}
                // Could not be read (an I/O error, a refused access): its
                // folder does not count as listed, so nothing in it becomes
                // missing.
                EntryKind::Photo(Err(error)) => {
                    if let Some(parent) = path.parent()
                        && !self.unreadable.iter().any(|(known, _)| known == parent)
                    {
                        self.unreadable
                            .push((parent.to_path_buf(), io::Error::from(error)));
                    }
                }
            }
        }
    }
}

/// Folder extensions macOS shows as one file: other apps' libraries and
/// bundles. Lower case.
const PACKAGE_EXTENSIONS: &[&str] = &[
    "photoslibrary",
    "migratedphotolibrary",
    "photolibrary",
    "aplibrary",
    "fcpbundle",
    "imovielibrary",
    "tvlibrary",
    "musiclibrary",
    "app",
    "bundle",
    "framework",
    "plugin",
    "xcarchive",
];

/// Whether `directory` is a package macOS shows as a single file (#411):
/// one of [`PACKAGE_EXTENSIONS`], the Photo Booth Library, or a folder
/// with the Finder's bundle bit.
pub fn is_package(directory: &Path) -> bool {
    let extension = directory
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    if extension.is_some_and(|extension| PACKAGE_EXTENSIONS.contains(&extension.as_str())) {
        return true;
    }
    if directory
        .file_name()
        .is_some_and(|name| name == "Photo Booth Library")
    {
        return true;
    }
    has_bundle_bit(directory)
}

/// The Finder's "has bundle" flag in the folder's FinderInfo.
#[cfg(target_os = "macos")]
fn has_bundle_bit(directory: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    const HAS_BUNDLE: u16 = 0x2000;
    let Ok(path) = std::ffi::CString::new(directory.as_os_str().as_bytes()) else {
        return false;
    };
    let mut info = [0_u8; 32];
    // SAFETY: both strings end in NUL and `info` holds the 32 bytes asked
    // for.
    let read = unsafe {
        libc::getxattr(
            path.as_ptr(),
            c"com.apple.FinderInfo".as_ptr(),
            info.as_mut_ptr().cast(),
            info.len(),
            0,
            libc::XATTR_NOFOLLOW,
        )
    };
    read == 32 && u16::from_be_bytes([info[8], info[9]]) & HAS_BUNDLE != 0
}

#[cfg(not(target_os = "macos"))]
fn has_bundle_bit(_: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walk_order_is_component_wise_path_order_and_skips_hidden_and_links() {
        let root = std::env::temp_dir().join(format!("library-discover-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for relative in [
            "a.raf",
            "a/b.PEF",
            "a/c/d.raf",
            "a/c/e.Nef",
            "a-b.raf",
            "b.raf",
            "b.nrw",
            "b.jpg",
            "notes.txt",
            ".hidden/x.raf",
            "a/.y.raf",
        ] {
            let path = root.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"x").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("b.raf"), root.join("link.raf")).unwrap();
        let found: Vec<PathBuf> = Discovery::new(&root)
            .map(|file| file.path.strip_prefix(&root).unwrap().to_path_buf())
            .collect();
        let mut sorted = found.clone();
        sorted.sort();
        assert_eq!(found, sorted);
        assert_eq!(
            found,
            [
                "a/b.PEF",
                "a/c/d.raf",
                "a/c/e.Nef",
                "a-b.raf",
                "a.raf",
                "b.nrw",
                "b.raf"
            ]
            .map(PathBuf::from)
        );
        let missing = Discovery::new(&root.join("missing"));
        assert_eq!(missing.unreadable().len(), 1);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn packages_below_the_root_are_skipped_quietly() {
        let root = std::env::temp_dir().join(format!("library-packages-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for relative in [
            "a.raf",
            "Photos Library.photoslibrary/originals/b.raf",
            "Photo Booth Library/Pictures/c.raf",
            "Tool.APP/Contents/d.raf",
            "plain.folder/e.raf",
        ] {
            let path = root.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"x").unwrap();
        }
        let mut discovery = Discovery::new(&root);
        let found: Vec<PathBuf> = discovery
            .by_ref()
            .map(|file| file.path.strip_prefix(&root).unwrap().to_path_buf())
            .collect();
        assert_eq!(found, ["a.raf", "plain.folder/e.raf"].map(PathBuf::from));
        assert!(discovery.unreadable().is_empty());
        // Chosen itself, a package is walked.
        let chosen = Discovery::new(&root.join("Photos Library.photoslibrary")).count();
        assert_eq!(chosen, 1);
        fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_folder_with_the_bundle_bit_is_a_package() {
        let root = std::env::temp_dir().join(format!("library-bundle-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        assert!(!is_package(&root));
        let mut info = [0_u8; 32];
        info[8] = 0x20;
        let status = std::process::Command::new("xattr")
            .arg("-wx")
            .arg("com.apple.FinderInfo")
            .arg(
                info.iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>(),
            )
            .arg(&root)
            .status()
            .unwrap();
        assert!(status.success());
        assert!(is_package(&root));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn fingerprints_cover_size_head_and_tail() {
        let root = std::env::temp_dir().join(format!("library-fp-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("f.raf");
        let mut bytes = vec![7_u8; 300 * 1024];
        fs::write(&path, &bytes).unwrap();
        let first = fingerprint(&path).unwrap();
        assert!(first.starts_with("sha256-headtail-v1:"));
        assert_eq!(first, fingerprint(&path).unwrap());
        *bytes.last_mut().unwrap() = 8;
        fs::write(&path, &bytes).unwrap();
        assert_ne!(first, fingerprint(&path).unwrap());
        fs::write(&path, b"tiny").unwrap();
        assert_ne!(first, fingerprint(&path).unwrap());
        fs::remove_dir_all(&root).unwrap();
    }
}
