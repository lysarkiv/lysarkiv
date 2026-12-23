//! Moving a photo's files to the Trash and back (#316): the one place the
//! app moves originals. Nothing here deletes a file: a file goes to the
//! Trash ([`Trash`]) or stays where it is, and comes back from the Trash
//! only to a name nothing holds ([`put_back`]).
//!
//! A photo's files are its original, its XMP sidecars and the JPEG of a
//! RAW+JPEG pair ([`photo_files`]). The catalog holds only the RAW; the
//! rest are the files beside it that belong to it.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use crate::copy::{place, sidecars};
use crate::discover::is_supported;

/// The extensions of the JPEG of a RAW+JPEG pair, in any case.
pub const PAIRED_JPEG_EXTENSIONS: [&str; 2] = ["jpg", "jpeg"];

/// Where files go when they are moved to the Trash.
pub trait Trash: Send + Sync {
    /// Whether a Trash is known to be available at `path`, without creating one.
    /// `None` means availability will be determined by the move.
    fn has_trash(&self, _path: &Path) -> Option<bool> {
        None
    }

    /// Moves the file at `path` to the Trash and returns where it went.
    /// `ErrorKind::Unsupported` means the file's volume has no Trash;
    /// the file stays where it is.
    fn trash(&self, path: &Path) -> io::Result<PathBuf>;

    fn trash_companion(&self, _original: &Path, path: &Path) -> io::Result<PathBuf> {
        self.trash(path)
    }
}

/// A Trash that moves nothing: every file's volume has none. The app's
/// Trash where there is no system Trash, and in unit tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoTrash;

impl Trash for NoTrash {
    fn has_trash(&self, _path: &Path) -> Option<bool> {
        Some(false)
    }

    fn trash(&self, _path: &Path) -> io::Result<PathBuf> {
        Err(no_trash())
    }
}

/// The error of a volume without a Trash.
pub fn no_trash() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, "no Trash on its volume")
}

/// A Trash in a folder, for tests and the control demo, so they never
/// touch the user's Trash: files are renamed into it (never copied, so a
/// file on another volume stays put), `NAME 2.EXT` and so on beside one
/// of the same name, like the Finder's.
#[derive(Debug)]
pub struct FolderTrash {
    folder: PathBuf,
    refused: Mutex<Vec<PathBuf>>,
}

impl FolderTrash {
    /// A Trash in `folder`, made if need be.
    pub fn new(folder: impl Into<PathBuf>) -> io::Result<Self> {
        let folder = folder.into();
        fs::create_dir_all(&folder)?;
        Ok(Self {
            folder,
            refused: Mutex::new(Vec::new()),
        })
    }

    /// The folder files go to.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Acts as if the files below `path` were on a volume without a
    /// Trash: they are refused with `ErrorKind::Unsupported`.
    pub fn refuse_below(&self, path: impl Into<PathBuf>) {
        self.refused
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(path.into());
    }

    fn refuses(&self, path: &Path) -> bool {
        self.refused
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .any(|below| path.starts_with(below))
    }
}

impl Trash for FolderTrash {
    fn has_trash(&self, path: &Path) -> Option<bool> {
        Some(!self.refuses(path))
    }

    fn trash(&self, path: &Path) -> io::Result<PathBuf> {
        if self.refuses(path) {
            return Err(no_trash());
        }
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
        let name = Path::new(name);
        let stem = name.file_stem().unwrap_or_default().to_string_lossy();
        let extension = name
            .extension()
            .map(|extension| extension.to_string_lossy());
        for number in 1..=10_000_u32 {
            let target = if number == 1 {
                self.folder.join(name)
            } else {
                let numbered = match &extension {
                    Some(extension) => format!("{stem} {number}.{extension}"),
                    None => format!("{stem} {number}"),
                };
                self.folder.join(numbered)
            };
            match place(path, &target) {
                Ok(()) => return Ok(target),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "too many files of that name in the Trash",
        ))
    }
}

/// The files of one photo: its original and the files beside it that go
/// with it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhotoFiles {
    pub original: PathBuf,
    /// Its XMP sidecars and the JPEG of a RAW+JPEG pair, in name order.
    pub companions: Vec<PathBuf>,
}

/// The files of each of `originals` (in that order), reading each folder
/// once. A companion named after the stem alone (`NAME.xmp`, `NAME.JPG`)
/// goes with a photo only if no other photo of that stem stays in the
/// folder, and with only the first photo of that stem among `originals`.
pub fn photo_files(originals: &[PathBuf]) -> Vec<PhotoFiles> {
    let mut folders: BTreeMap<PathBuf, Vec<OsString>> = BTreeMap::new();
    for original in originals {
        if let Some(folder) = original.parent()
            && !folders.contains_key(folder)
        {
            let names = fs::read_dir(folder)
                .map(|entries| {
                    entries
                        .filter_map(Result::ok)
                        .map(|entry| entry.file_name())
                        .collect()
                })
                .unwrap_or_default();
            folders.insert(folder.to_path_buf(), names);
        }
    }
    let leaving: HashSet<&Path> = originals.iter().map(PathBuf::as_path).collect();
    let mut taken: HashSet<PathBuf> = HashSet::new();
    originals
        .iter()
        .map(|original| {
            let empty = Vec::new();
            let siblings = original
                .parent()
                .and_then(|folder| folders.get(folder))
                .unwrap_or(&empty);
            let companions = companions(original, siblings, &leaving)
                .into_iter()
                .filter(|companion| taken.insert(companion.clone()))
                .collect();
            PhotoFiles {
                original: original.clone(),
                companions,
            }
        })
        .collect()
}

/// The companions of `original` among `siblings`, the names in its folder;
/// `leaving` are the photos going with it.
fn companions(original: &Path, siblings: &[OsString], leaving: &HashSet<&Path>) -> Vec<PathBuf> {
    let (Some(folder), Some(name), Some(stem)) = (
        original.parent(),
        original.file_name().and_then(|name| name.to_str()),
        original.file_stem().and_then(|stem| stem.to_str()),
    ) else {
        return Vec::new();
    };
    // Another photo of this stem staying behind keeps `NAME.xmp` and the
    // JPEG: they may be its.
    let stem_shared = siblings.iter().any(|sibling| {
        let path = folder.join(sibling);
        sibling.to_str() != Some(name)
            && path.file_stem().and_then(|other| other.to_str()) == Some(stem)
            && is_supported(&path)
            && !leaving.contains(path.as_path())
    });
    let mut found: Vec<PathBuf> = sidecars(original, siblings)
        .into_iter()
        .filter(|sidecar| {
            !stem_shared
                || sidecar
                    .file_name()
                    .and_then(|sidecar| sidecar.to_str())
                    .is_some_and(|sidecar| sidecar.starts_with(&format!("{name}.")))
        })
        .collect();
    if !stem_shared {
        found.extend(
            siblings
                .iter()
                .filter_map(|sibling| sibling.to_str())
                .filter(|sibling| {
                    sibling
                        .strip_prefix(stem)
                        .and_then(|rest| rest.strip_prefix('.'))
                        .is_some_and(|extension| {
                            PAIRED_JPEG_EXTENSIONS
                                .iter()
                                .any(|jpeg| extension.eq_ignore_ascii_case(jpeg))
                        })
                })
                .map(|sibling| folder.join(sibling)),
        );
    }
    found.retain(|path| path.as_path() != original && is_file(path));
    found.sort();
    found.dedup();
    found
}

fn is_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
}

/// A file moved to the Trash.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Trashed {
    /// Where it was.
    pub original: PathBuf,
    /// Where the Trash put it.
    pub trashed: PathBuf,
    /// The file as it went into the Trash, so that only it comes back:
    /// the Trash reuses free names, and camera file names repeat. `None`
    /// when it could not be looked at; it then stays in the Trash.
    pub stamp: Option<FileStamp>,
}

impl Trashed {
    /// The file `original` that the Trash moved to `trashed`, as it is
    /// there now.
    pub fn record(original: PathBuf, trashed: PathBuf) -> Self {
        let stamp = fs::symlink_metadata(&trashed)
            .ok()
            .map(|metadata| FileStamp::of(&metadata));
        Self {
            original,
            trashed,
            stamp,
        }
    }
}

/// What tells one file from another of the same name: its size,
/// modification time and (on Unix) device and inode, none of which a move
/// within a volume changes.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
    inode: Option<(u64, u64)>,
}

impl FileStamp {
    pub fn bytes(&self) -> u64 {
        self.len
    }

    pub fn matches(&self, path: &Path) -> io::Result<bool> {
        let metadata = fs::symlink_metadata(path)?;
        Ok(metadata.is_file() && *self == Self::of(&metadata))
    }

    pub fn matches_on_share(&self, path: &Path) -> io::Result<bool> {
        let metadata = fs::symlink_metadata(path)?;
        let current = Self::of(&metadata);
        // The caller verifies the share. SMB may change both device and inode
        // on reconnect, so use size and mtime when those identifiers differ.
        Ok(metadata.is_file()
            && self.modified.is_some()
            && self.len == current.len
            && self.modified == current.modified)
    }

    fn of(metadata: &fs::Metadata) -> Self {
        #[cfg(unix)]
        let inode = {
            use std::os::unix::fs::MetadataExt;
            Some((metadata.dev(), metadata.ino()))
        };
        #[cfg(not(unix))]
        let inode = None;
        Self {
            len: metadata.len(),
            modified: metadata.modified().ok(),
            inode,
        }
    }
}

/// A photo moved to the Trash: its original first, then its companions.
#[derive(Clone, Debug, Default)]
pub struct TrashedPhoto {
    /// The files moved, the original first.
    pub moved: Vec<Trashed>,
    /// Companions that could not be moved, and why. They stay where they
    /// were.
    pub left: Vec<(PathBuf, String)>,
}

/// Moves each of `photos` (an original and the size the catalog knows) to
/// `trash`, with its companions; one result per photo, in order.
///
/// Every original goes first; a file that changed since it was catalogued
/// (another size, or no longer a plain file) is left alone, with an
/// `ErrorKind::InvalidData` error, and on any error nothing of that photo
/// moves. Only then are the companions of the originals that moved found
/// ([`photo_files`], reading the folders again) and moved, so a sidecar or
/// JPEG shared by a photo of the same stem that stayed (refused, changed,
/// offline) stays with it.
pub fn trash_photos(
    trash: &dyn Trash,
    photos: &[(PathBuf, Option<u64>)],
) -> Vec<io::Result<TrashedPhoto>> {
    let mut results: Vec<io::Result<TrashedPhoto>> = photos
        .iter()
        .map(|(original, byte_size)| {
            trash_original(trash, original, *byte_size).map(|trashed| TrashedPhoto {
                moved: vec![trashed],
                left: Vec::new(),
            })
        })
        .collect();
    let gone: Vec<PathBuf> = photos
        .iter()
        .zip(&results)
        .filter(|(_, result)| result.is_ok())
        .map(|((original, _), _)| original.clone())
        .collect();
    let mut files = photo_files(&gone).into_iter();
    for photo in results.iter_mut().filter_map(|result| result.as_mut().ok()) {
        let Some(files) = files.next() else {
            break;
        };
        for companion in files.companions {
            match trash.trash_companion(&files.original, &companion) {
                Ok(trashed) => photo.moved.push(Trashed::record(companion, trashed)),
                Err(error) => photo.left.push((companion, error.to_string())),
            }
        }
    }
    results
}

fn trash_original(
    trash: &dyn Trash,
    original: &Path,
    byte_size: Option<u64>,
) -> io::Result<Trashed> {
    let metadata = fs::symlink_metadata(original)?;
    if !metadata.is_file() || byte_size.is_some_and(|size| size != metadata.len()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the file changed since it was added to the archive",
        ));
    }
    let trashed = trash.trash(original)?;
    Ok(Trashed::record(original.to_path_buf(), trashed))
}

/// Moves a trashed file back to where it was, if that same file is still
/// in the Trash and nothing has taken its name or removed its folder;
/// otherwise it stays in the Trash and the error says why (`NotFound` for
/// a file no longer in the Trash, or another file in its place there;
/// `AlreadyExists` for a name taken). The same file already back where it
/// was (Finder's Put Back, or an earlier undo whose catalog half failed)
/// is `Ok` and nothing moves.
pub fn put_back(file: &Trashed) -> io::Result<()> {
    let held = crate::is_held(&file.trashed);
    let matches = |path: &Path| {
        let Some(stamp) = &file.stamp else {
            return Ok(false);
        };
        if held {
            stamp.matches_on_share(path)
        } else {
            stamp.matches(path)
        }
    };
    let gone = || {
        io::Error::new(
            io::ErrorKind::NotFound,
            if crate::is_held(&file.trashed) {
                "no longer in the holding folder or changed"
            } else {
                "no longer in the Trash"
            },
        )
    };
    if !held && matches(&file.original).unwrap_or(false) {
        return Ok(());
    }
    match matches(&file.trashed) {
        Ok(true) => {}
        Ok(false) => return Err(gone()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return match held.then(|| matches(&file.original)) {
                Some(Ok(true)) => Ok(()),
                Some(Err(error)) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Err(gone()),
            };
        }
        Err(error) => return Err(error),
    }
    if let Some(folder) = file.original.parent()
        && !folder.is_dir()
    {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "its folder is gone",
        ));
    }
    place(&file.trashed, &file.original).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            io::Error::new(io::ErrorKind::AlreadyExists, "another file has its name")
        } else {
            error
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "photo-workflow-trash-{name}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("temp");
            Self(path)
        }

        fn file(&self, relative: &str, contents: &str) -> PathBuf {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().expect("parent")).expect("dir");
            fs::write(&path, contents).expect("write");
            path
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn trash_one(
        trash: &dyn Trash,
        original: &Path,
        byte_size: Option<u64>,
    ) -> io::Result<TrashedPhoto> {
        trash_photos(trash, &[(original.to_path_buf(), byte_size)])
            .pop()
            .expect("one result")
    }

    fn names(paths: &[PathBuf]) -> Vec<String> {
        paths
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_photo_takes_its_sidecars_and_paired_jpeg() {
        let temp = Temp::new("companions");
        let raf = temp.file("shoot/DSCF0001.RAF", "raw");
        temp.file("shoot/DSCF0001.JPG", "jpeg");
        temp.file("shoot/DSCF0001.xmp", "xmp");
        temp.file("shoot/DSCF0001.RAF.XMP", "xmp");
        temp.file("shoot/DSCF0002.RAF", "other");
        temp.file("shoot/DSCF0002.jpeg", "other");
        temp.file("shoot/DSCF00011.JPG", "not a pair");
        let files = photo_files(std::slice::from_ref(&raf));
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].original, raf);
        assert_eq!(
            names(&files[0].companions),
            ["DSCF0001.JPG", "DSCF0001.RAF.XMP", "DSCF0001.xmp"]
        );
    }

    #[test]
    fn a_shared_stem_keeps_its_companions_for_the_photo_staying() {
        let temp = Temp::new("shared");
        let raf = temp.file("shoot/IMG_1.RAF", "raw");
        let dng = temp.file("shoot/IMG_1.DNG", "raw");
        temp.file("shoot/IMG_1.JPG", "jpeg");
        temp.file("shoot/IMG_1.xmp", "xmp");
        temp.file("shoot/IMG_1.RAF.xmp", "xmp");
        let files = photo_files(std::slice::from_ref(&raf));
        assert_eq!(names(&files[0].companions), ["IMG_1.RAF.xmp"]);
        // Both leaving: the shared ones go once, with the first.
        let files = photo_files(&[raf, dng]);
        assert_eq!(
            names(&files[0].companions),
            ["IMG_1.JPG", "IMG_1.RAF.xmp", "IMG_1.xmp"]
        );
        assert!(files[1].companions.is_empty());
    }

    #[test]
    fn moving_to_a_folder_trash_and_back() {
        let temp = Temp::new("folder");
        let trash = FolderTrash::new(temp.0.join("Trash")).expect("trash");
        let raf = temp.file("shoot/A.RAF", "raw");
        let jpg = temp.file("shoot/A.JPG", "jpeg");
        // Something of the same name already in the Trash.
        temp.file("Trash/A.RAF", "older");
        let photo = trash_one(&trash, &raf, Some(3)).expect("trash");
        assert!(photo.left.is_empty());
        assert_eq!(photo.moved.len(), 2);
        assert_eq!(photo.moved[0].original, raf);
        assert_eq!(photo.moved[0].trashed, temp.0.join("Trash/A 2.RAF"));
        assert_eq!(photo.moved[1].trashed, temp.0.join("Trash/A.JPG"));
        assert!(!raf.exists() && !jpg.exists());
        assert_eq!(
            fs::read_to_string(temp.0.join("Trash/A.RAF")).unwrap(),
            "older"
        );
        for file in &photo.moved {
            put_back(file).expect("put back");
        }
        assert_eq!(fs::read_to_string(&raf).unwrap(), "raw");
        assert_eq!(fs::read_to_string(&jpg).unwrap(), "jpeg");
        assert_eq!(
            fs::read_to_string(temp.0.join("Trash/A.RAF")).unwrap(),
            "older"
        );
    }

    #[test]
    fn a_volume_without_a_trash_moves_nothing() {
        let temp = Temp::new("refused");
        let trash = FolderTrash::new(temp.0.join("Trash")).expect("trash");
        let share = temp.0.join("share");
        trash.refuse_below(&share);
        let raf = temp.file("share/A.RAF", "raw");
        temp.file("share/A.xmp", "xmp");
        let error = trash_one(&trash, &raf, None).expect_err("refused");
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert!(raf.exists() && share.join("A.xmp").exists());
        let error = trash_one(&NoTrash, &raf, None).expect_err("refused");
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert!(raf.exists());
    }

    #[test]
    fn a_changed_file_is_left_alone() {
        let temp = Temp::new("changed");
        let trash = FolderTrash::new(temp.0.join("Trash")).expect("trash");
        let raf = temp.file("shoot/A.RAF", "raw, rewritten");
        let error = trash_one(&trash, &raf, Some(3)).expect_err("changed");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(raf.exists());
        let gone = temp.0.join("shoot/B.RAF");
        let error = trash_one(&trash, &gone, None).expect_err("gone");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    /// A Trash that refuses sidecars, as a volume might refuse one file.
    struct RefusesSidecars(FolderTrash);

    impl Trash for RefusesSidecars {
        fn trash(&self, path: &Path) -> io::Result<PathBuf> {
            if path.extension().is_some_and(|extension| extension == "xmp") {
                Err(io::Error::new(io::ErrorKind::PermissionDenied, "refused"))
            } else {
                self.0.trash(path)
            }
        }
    }

    #[test]
    fn a_companion_left_behind_is_reported() {
        let temp = Temp::new("left");
        let trash = RefusesSidecars(FolderTrash::new(temp.0.join("Trash")).expect("trash"));
        let raf = temp.file("shoot/A.RAF", "raw");
        let xmp = temp.file("shoot/A.xmp", "xmp");
        let photo = trash_one(&trash, &raf, None).expect("trash");
        assert_eq!(photo.moved.len(), 1);
        assert_eq!(photo.left.len(), 1);
        assert_eq!(photo.left[0].0, xmp);
        assert!(xmp.exists() && !raf.exists());
    }

    #[test]
    fn a_shared_companion_stays_with_a_photo_that_could_not_move() {
        let temp = Temp::new("shared-left");
        let trash = FolderTrash::new(temp.0.join("Trash")).expect("trash");
        let raf = temp.file("shoot/IMG_1.RAF", "raw");
        // Rewritten since it was catalogued (3 bytes then).
        let dng = temp.file("shoot/IMG_1.DNG", "raw, rewritten");
        let jpg = temp.file("shoot/IMG_1.JPG", "jpeg");
        let xmp = temp.file("shoot/IMG_1.xmp", "xmp");
        let own = temp.file("shoot/IMG_1.RAF.xmp", "xmp");
        let results = trash_photos(&trash, &[(raf.clone(), Some(3)), (dng.clone(), Some(3))]);
        let moved = results[0].as_ref().expect("the RAF moves");
        assert_eq!(
            moved
                .moved
                .iter()
                .map(|file| file.original.clone())
                .collect::<Vec<_>>(),
            [raf.clone(), own.clone()]
        );
        assert_eq!(
            results[1].as_ref().expect_err("the DNG changed").kind(),
            io::ErrorKind::InvalidData
        );
        assert!(dng.exists() && jpg.exists() && xmp.exists());
        assert!(!raf.exists() && !own.exists());
        // Both moving: the shared ones go once, with the first.
        let trash = FolderTrash::new(temp.0.join("Trash 2")).expect("trash");
        let raw = temp.file("shoot/IMG_2.RAF", "raw");
        let other = temp.file("shoot/IMG_2.DNG", "raw");
        temp.file("shoot/IMG_2.JPG", "jpeg");
        temp.file("shoot/IMG_2.xmp", "xmp");
        let results = trash_photos(&trash, &[(raw, Some(3)), (other, Some(3))]);
        assert_eq!(results[0].as_ref().expect("first").moved.len(), 3);
        assert_eq!(results[1].as_ref().expect("second").moved.len(), 1);
    }

    #[test]
    fn putting_back_never_replaces_and_reports_what_is_gone() {
        let temp = Temp::new("back");
        let trash = FolderTrash::new(temp.0.join("Trash")).expect("trash");
        let raf = temp.file("shoot/A.RAF", "raw");
        let moved = Trashed::record(raf.clone(), trash.trash(&raf).expect("trash"));
        temp.file("shoot/A.RAF", "newcomer");
        let error = put_back(&moved).expect_err("taken");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&raf).unwrap(), "newcomer");
        assert_eq!(fs::read_to_string(&moved.trashed).unwrap(), "raw");
        // The Trash emptied.
        fs::remove_file(&moved.trashed).expect("empty");
        let error = put_back(&moved).expect_err("gone");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(fs::read_to_string(&raf).unwrap(), "newcomer");
        // Another file of that name trashed since: it stays in the Trash.
        fs::remove_file(&raf).expect("clear the name");
        let other = temp.file("card/A.RAF", "another photo");
        assert_eq!(trash.trash(&other).expect("trash"), moved.trashed);
        let error = put_back(&moved).expect_err("another file");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(!raf.exists());
        assert_eq!(fs::read_to_string(&moved.trashed).unwrap(), "another photo");
    }

    #[test]
    fn a_file_already_back_counts_as_put_back() {
        let temp = Temp::new("already");
        let trash = FolderTrash::new(temp.0.join("Trash")).expect("trash");
        let raf = temp.file("shoot/A.RAF", "raw");
        let moved = Trashed::record(raf.clone(), trash.trash(&raf).expect("trash"));
        // Finder's Put Back: the same file, renamed back.
        fs::rename(&moved.trashed, &raf).expect("put back by hand");
        put_back(&moved).expect("already back");
        assert_eq!(fs::read_to_string(&raf).unwrap(), "raw");
        // Again, as an undo retried after its catalog half failed.
        put_back(&moved).expect("still back");
        assert_eq!(fs::read_to_string(&raf).unwrap(), "raw");
        // Another file at its place is not it.
        fs::remove_file(&raf).expect("remove");
        temp.file("shoot/A.RAF", "raw");
        let error = put_back(&moved).expect_err("another file");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }
}
