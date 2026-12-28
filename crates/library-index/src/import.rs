//! What File ▸ Import Photos… offers (#305): the photos in a folder or on a
//! card, listed on a background thread in batches as the walk finds them,
//! with what it skips counted, and each candidate's capture time and a
//! small thumbnail from its embedded preview. Originals are only read.

#[cfg(test)]
include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use image::RgbImage;
use raw_loader::{InspectOptions, RawDecoder};

use crate::discover::{file_identity, is_supported};
use crate::service::normalize_exif_time;
use crate::thumbnail::make_thumbnail;
use catalog_sqlite::{FileIdentity, ImportTwin};
use render_core::export::CaptureTime;

/// Extensions (lower case) counted as videos, which Import skips.
pub const VIDEO_EXTENSIONS: &[&str] = &[
    "3gp", "avi", "braw", "crm", "lrv", "m2ts", "m4v", "mkv", "mov", "mp4", "mpg", "mts", "mxf",
    "r3d", "wmv",
];

/// The long edge of a candidate's thumbnail, in pixels.
pub const CANDIDATE_THUMBNAIL_EDGE: u32 = 160;

/// One supported file Import offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub path: PathBuf,
    pub identity: FileIdentity,
}

/// What a listing skipped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Skipped {
    pub videos: u64,
    /// Neither a supported photo, a video nor a sidecar (JPEGs, the
    /// camera's own files).
    pub others: u64,
    /// XMP sidecars: they go with their photo (Copy copies them).
    pub sidecars: u64,
    /// Folders that could not be read.
    pub unreadable: u64,
}

impl Skipped {
    fn count(&mut self, path: &Path) {
        if is_video(path) {
            self.videos += 1;
        } else if path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                crate::copy::SIDECAR_EXTENSIONS
                    .iter()
                    .any(|sidecar| extension.eq_ignore_ascii_case(sidecar))
            })
        {
            self.sidecars += 1;
        } else {
            self.others += 1;
        }
    }
}

/// Whether Import counts `path` as a video.
pub fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .is_some_and(|extension| VIDEO_EXTENSIONS.contains(&extension.as_str()))
}

/// Lists the supported files in `folder` (and its subfolders when
/// `subfolders`), each directory's files by name before its subfolders,
/// handing them to `batch` a directory at a time with the running skipped
/// counts; stops early once `cancel` is set. Hidden entries and symbolic
/// links are skipped and not counted. Fails only if `folder` itself cannot
/// be read.
pub fn list_candidates(
    folder: &Path,
    subfolders: bool,
    cancel: &AtomicBool,
    mut batch: impl FnMut(Vec<Candidate>, Skipped),
) -> io::Result<Skipped> {
    let mut skipped = Skipped::default();
    let mut pending = vec![folder.to_path_buf()];
    let mut first = true;
    while let Some(directory) = pending.pop() {
        if cancel.load(Ordering::Acquire) {
            break;
        }
        let entries = match read_sorted(&directory) {
            Ok(entries) => entries,
            Err(error) if first => return Err(error),
            Err(_) => {
                skipped.unreadable += 1;
                continue;
            }
        };
        first = false;
        let mut found = Vec::new();
        let mut children = Vec::new();
        for (path, metadata) in entries {
            if metadata.is_dir() {
                if subfolders {
                    children.push(path);
                }
            } else if metadata.is_file() {
                if is_supported(&path) {
                    found.push(Candidate {
                        identity: file_identity(&metadata),
                        path,
                    });
                } else {
                    skipped.count(&path);
                }
            }
        }
        // Depth first, in name order: the stack pops the first child next.
        pending.extend(children.into_iter().rev());
        batch(found, skipped);
    }
    Ok(skipped)
}

/// `folder`'s own visible subfolders, by name: what an import without
/// subfolders leaves unlisted.
pub fn subfolders_of(folder: &Path) -> io::Result<Vec<PathBuf>> {
    Ok(read_sorted(folder)?
        .into_iter()
        .filter(|(_, metadata)| metadata.is_dir())
        .map(|(path, _)| path)
        .collect())
}

/// A directory's visible, non-link entries, sorted by name.
fn read_sorted(directory: &Path) -> io::Result<Vec<(PathBuf, fs::Metadata)>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(directory)? {
        let Ok(entry) = entry else { continue };
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        entries.push((entry.path(), metadata));
    }
    entries.sort_by(|(a, _), (b, _)| a.file_name().cmp(&b.file_name()));
    Ok(entries)
}

/// What Import shows of a candidate once read: its capture time and a
/// thumbnail of its embedded preview.
#[derive(Clone, Debug)]
pub struct CandidatePreview {
    /// `YYYY-MM-DDTHH:MM:SS`, local camera time, when recorded.
    pub capture_time: Option<String>,
    /// The camera model, as Info shows it, for Copy's `{camera}` token.
    pub camera: Option<String>,
    /// Display orientation, at most [`CANDIDATE_THUMBNAIL_EDGE`] on its
    /// long edge; `None` when the file has no readable preview.
    pub thumbnail: Option<RgbImage>,
}

/// Reads `path`'s capture time and embedded preview (never its sensor
/// data), or `None` if it cannot be read at all.
pub fn candidate_preview(decoder: &RawDecoder, path: &Path) -> Option<CandidatePreview> {
    let inspection = decoder
        .inspect(
            path,
            InspectOptions {
                embedded_preview: true,
            },
        )
        .ok()?;
    let orientation = inspection.capture.orientation;
    let capture_time = inspection
        .capture
        .capture_time
        .as_deref()
        .map(normalize_exif_time);
    let thumbnail = inspection
        .preview
        .and_then(|preview| make_thumbnail(preview, orientation, CANDIDATE_THUMBNAIL_EDGE).ok());
    let camera = Some(inspection.capture.model).filter(|model| !model.trim().is_empty());
    Some(CandidatePreview {
        capture_time,
        camera,
        thumbnail,
    })
}

/// Copy's duplicate rule (#305): a candidate is already imported when the
/// catalog holds a photo with its file name and size (`twins`, from
/// [`catalog_sqlite::Library::import_twins`]) that also has its capture
/// time and its head-and-tail [`crate::fingerprint`], each compared where
/// both are known.
pub fn suspected_duplicate(
    twins: &[ImportTwin],
    capture_time: Option<&str>,
    fingerprint: Option<&str>,
) -> bool {
    let capture_time = capture_time.and_then(CaptureTime::parse);
    twins.iter().any(|twin| {
        let time = match (
            twin.capture_time.as_deref().and_then(CaptureTime::parse),
            capture_time,
        ) {
            (Some(theirs), Some(ours)) => theirs == ours,
            _ => true,
        };
        let content = match (twin.fingerprint.as_deref(), fingerprint) {
            (Some(theirs), Some(ours)) => theirs == ours,
            _ => true,
        };
        time && content
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "library-index-candidates-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("workspace");
        path
    }

    #[test]
    fn listing_streams_photos_in_path_order_and_counts_what_it_skips() {
        let root = workspace("list");
        fs::create_dir_all(root.join("DCIM/100CANON")).expect("folders");
        fs::create_dir_all(root.join("DCIM/101CANON")).expect("folders");
        for path in [
            "DCIM/100CANON/IMG_0002.CR2",
            "DCIM/100CANON/IMG_0001.CR2",
            "DCIM/100CANON/IMG_0001.JPG",
            "DCIM/100CANON/MVI_0003.MOV",
            "DCIM/101CANON/IMG_0100.cr3",
            "DCIM/101CANON/IMG_0100.XMP",
            "DCIM/101CANON/.hidden.CR2",
            "top.raf",
        ] {
            fs::write(root.join(path), b"x").expect("file");
        }
        let cancel = AtomicBool::new(false);
        let mut seen = Vec::new();
        let skipped = list_candidates(&root, true, &cancel, |found, _| {
            seen.extend(found.into_iter().map(|candidate| {
                candidate
                    .path
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            }));
        })
        .expect("list");
        assert_eq!(
            seen,
            [
                "top.raf",
                "DCIM/100CANON/IMG_0001.CR2",
                "DCIM/100CANON/IMG_0002.CR2",
                "DCIM/101CANON/IMG_0100.cr3",
            ]
        );
        assert_eq!(
            skipped,
            Skipped {
                videos: 1,
                others: 1,
                sidecars: 1,
                unreadable: 0
            }
        );

        let mut top = Vec::new();
        list_candidates(&root, false, &cancel, |found, _| top.extend(found)).expect("list");
        assert_eq!(top.len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn listing_a_missing_folder_fails_and_a_cancelled_one_stops() {
        let root = workspace("missing");
        let cancel = AtomicBool::new(false);
        assert!(list_candidates(&root.join("gone"), true, &cancel, |_, _| {}).is_err());
        fs::write(root.join("a.raf"), b"x").expect("file");
        cancel.store(true, Ordering::Release);
        let mut seen = 0;
        list_candidates(&root, true, &cancel, |found, _| seen += found.len()).expect("list");
        assert_eq!(seen, 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_fixture_has_a_capture_time_and_an_oriented_thumbnail() {
        require_raw_fixtures!(["fujifilm-x-pro2-iso500-compressed.raf"]);
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/raw/fujifilm-x-pro2-iso500-compressed.raf");
        let preview = candidate_preview(&RawDecoder, &fixture).expect("preview");
        assert!(preview.capture_time.is_some());
        let thumbnail = preview.thumbnail.expect("thumbnail");
        assert_eq!(
            thumbnail.width().max(thumbnail.height()),
            CANDIDATE_THUMBNAIL_EDGE
        );
        assert!(candidate_preview(&RawDecoder, Path::new("/nonexistent/a.raf")).is_none());
    }

    #[test]
    fn copy_duplicates_match_name_size_time_and_content_where_known() {
        let twin = |time: Option<&str>, print: Option<&str>| ImportTwin {
            capture_time: time.map(str::to_owned),
            fingerprint: print.map(str::to_owned),
        };
        let indexed = [twin(Some("2026-12-12T09:30:00"), Some("fp:a"))];
        assert!(suspected_duplicate(
            &indexed,
            Some("2026-12-12T09:30:00"),
            Some("fp:a")
        ));
        // EXIF's form of the same time.
        assert!(suspected_duplicate(
            &indexed,
            Some("2026:12:12 09:30:00"),
            Some("fp:a")
        ));
        assert!(!suspected_duplicate(
            &indexed,
            Some("2026-12-12T09:30:01"),
            Some("fp:a")
        ));
        assert!(!suspected_duplicate(
            &indexed,
            Some("2026-12-12T09:30:00"),
            Some("fp:b")
        ));
        // Unknown on either side: what is known decides.
        assert!(suspected_duplicate(&indexed, None, Some("fp:a")));
        assert!(suspected_duplicate(
            &[twin(None, None)],
            Some("2026-12-12T09:30:00"),
            Some("fp:b")
        ));
        assert!(!suspected_duplicate(
            &[twin(None, Some("fp:a"))],
            None,
            Some("fp:b")
        ));
        // No photo of that name and size.
        assert!(!suspected_duplicate(
            &[],
            Some("2026-12-12T09:30:00"),
            Some("fp:a")
        ));
    }
}
