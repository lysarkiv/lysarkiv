//! The folder tree, nested catalogued folders and scans of a folder below a
//! root (#227, step 2).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use catalog_sqlite::{
    Availability, FileIdentity, Library, PhotoFilter, PhotoId, ScanId, ScanOutcome, SourceFile,
};

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "catalog-folders-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("workspace");
        Self(fs::canonicalize(&path).expect("canonical workspace"))
    }

    fn photos(&self) -> PathBuf {
        let path = self.0.join("photos");
        fs::create_dir_all(&path).expect("photos");
        path
    }

    fn library(&self) -> Library {
        Library::open(&self.0.join("catalog.sqlite3")).expect("catalog")
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn file(path: &Path) -> SourceFile {
    SourceFile {
        path: path.to_path_buf(),
        identity: FileIdentity {
            byte_size: 3,
            modified_ns: 1,
            change_token: "ctime".to_owned(),
        },
    }
}

fn register(library: &mut Library, scan: ScanId, paths: &[PathBuf]) -> Vec<PhotoId> {
    library
        .register(
            scan,
            &paths.iter().map(|path| file(path)).collect::<Vec<_>>(),
        )
        .expect("register")
        .into_iter()
        .map(|registered| registered.photo.id)
        .collect()
}

fn availability(library: &Library, id: &PhotoId) -> Availability {
    library
        .photo(id)
        .expect("query")
        .expect("photo")
        .availability
}

#[test]
fn folder_counts_cover_every_folder_and_nested_roots_stay_one_tree() {
    let workspace = Workspace::new("tree");
    let photos = workspace.photos();
    let mut library = workspace.library();
    let root = library.open_root(&photos).expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let a = photos.join("a.raf");
    let rome = photos.join("2024/Rome/b.raf");
    let rome2 = photos.join("2024/Rome/c.raf");
    let oslo = photos.join("2024/Oslo/d.raf");
    register(
        &mut library,
        scan,
        &[a.clone(), rome.clone(), rome2.clone(), oslo.clone()],
    );
    library
        .finish_scan(scan, ScanOutcome::Completed)
        .expect("finish");

    // A catalogued folder inside another is filed under the same volume,
    // with the same folder rows.
    fs::create_dir_all(photos.join("2024/Rome")).expect("rome");
    let nested = library
        .open_root(&photos.join("2024/Rome"))
        .expect("nested");
    assert_eq!(nested.volume, root.volume);
    let roots = library.outermost_roots(root.volume).expect("outermost");
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].root.id, root.id);
    assert_eq!(library.catalogued_folders().expect("folders").len(), 2);
    let holding = library
        .root_holding(root.volume, &format!("{}/2024/Rome", roots[0].relative))
        .expect("holding")
        .expect("a root holds it");
    assert_eq!(holding.root.id, root.id);

    let counts = library.folder_counts().expect("counts");
    let count = |suffix: &str| {
        counts
            .iter()
            .find(|folder| folder.path == photos.join(suffix))
            .map(|folder| folder.photos)
    };
    assert_eq!(count(""), Some(1));
    assert_eq!(count("2024/Rome"), Some(2));
    assert_eq!(count("2024/Oslo"), Some(1));
    assert_eq!(count("2024"), None, "no row for a folder without photos");

    let base = &roots[0].relative;
    let rome_relative = format!("{base}/2024/Rome");
    let filter = PhotoFilter::default();
    assert_eq!(
        library
            .photos_in_folder(root.volume, &format!("{base}/2024"), true, &filter)
            .expect("subtree")
            .len(),
        3
    );
    assert_eq!(
        library
            .photos_in_folder(root.volume, &format!("{base}/2024"), false, &filter)
            .expect("folder only")
            .len(),
        0
    );
    assert_eq!(
        library
            .photos_in_folder(root.volume, &rome_relative, false, &filter)
            .expect("rome")
            .len(),
        2
    );
    assert_eq!(
        library
            .photos_on_volume(root.volume, &filter)
            .expect("volume")
            .len(),
        4
    );
    assert_eq!(
        library
            .folder_at(&photos.join("2024/Rome"))
            .expect("folder at"),
        Some((root.volume, rome_relative))
    );
}

#[test]
fn a_scan_of_a_subfolder_makes_only_its_photos_missing() {
    let workspace = Workspace::new("scoped");
    let photos = workspace.photos();
    let mut library = workspace.library();
    let root = library.open_root(&photos).expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let ids = register(
        &mut library,
        scan,
        &[photos.join("a.raf"), photos.join("2024/Rome/b.raf")],
    );
    library
        .finish_scan(scan, ScanOutcome::Completed)
        .expect("finish");
    let base = library.catalogued_folders().expect("roots")[0]
        .relative
        .clone();

    // Rome is walked and finds nothing: only Rome's photo goes missing.
    let rome = library
        .begin_scan_at(root.id, &format!("{base}/2024/Rome"))
        .expect("scoped scan");
    let missing = library
        .finish_scan(rome, ScanOutcome::Completed)
        .expect("finish");
    assert_eq!(missing.len(), 1);
    assert_eq!(availability(&library, &ids[0]), Availability::Online);
    assert_eq!(availability(&library, &ids[1]), Availability::Missing);
    // FOLDERS counts it as missing in Rome, and still as one of its photos.
    let counts = library.folder_counts().expect("counts");
    let rome_count = counts
        .iter()
        .find(|folder| folder.path == photos.join("2024/Rome"))
        .expect("Rome");
    assert_eq!((rome_count.photos, rome_count.missing), (1, 1));
    let top = counts
        .iter()
        .find(|folder| folder.path == photos)
        .expect("photos");
    assert_eq!((top.photos, top.missing), (1, 0));
    assert!(
        library
            .last_scan_covering(root.volume, &format!("{base}/2024/Rome"))
            .expect("covering")
            .is_some()
    );
    assert!(
        library
            .begin_scan_at(root.id, "elsewhere")
            .is_err_and(|error| error.to_string().contains("outside its root"))
    );
}

#[test]
fn an_older_scan_finishing_last_does_not_hide_what_a_newer_one_saw() {
    let workspace = Workspace::new("concurrent");
    let photos = workspace.photos();
    let mut library = workspace.library();
    let root = library.open_root(&photos).expect("root");
    let first = library.begin_scan(root.id).expect("scan");
    let ids = register(&mut library, first, &[photos.join("a.raf")]);
    library
        .finish_scan(first, ScanOutcome::Completed)
        .expect("finish");

    // A background synchronisation starts, then the person opens the
    // folder: the foreground scan sees the photo and finishes first.
    let background = library.begin_scan(root.id).expect("background");
    let foreground = library.begin_scan(root.id).expect("foreground");
    register(&mut library, foreground, &[photos.join("a.raf")]);
    library
        .finish_scan(foreground, ScanOutcome::Completed)
        .expect("finish");
    // The background scan, which had not reached it yet, sees it too and
    // keeps the newer scan's mark; then one that saw nothing finishes.
    register(&mut library, background, &[photos.join("a.raf")]);
    let stale = library.begin_scan(root.id).expect("stale");
    let missing = library
        .finish_scan(background, ScanOutcome::Completed)
        .expect("finish");
    assert!(missing.is_empty());
    assert_eq!(availability(&library, &ids[0]), Availability::Online);
    // A scan that started after both and saw nothing still finds it gone.
    let missing = library
        .finish_scan(stale, ScanOutcome::Completed)
        .expect("finish");
    assert_eq!(missing.len(), 1);
}

#[test]
fn a_folders_first_photos_are_the_start_of_its_photos_in_path_order() {
    let workspace = Workspace::new("first");
    let photos = workspace.photos();
    let mut library = workspace.library();
    let root = library.open_root(&photos).expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let paths: Vec<PathBuf> = [
        "2024/b.raf",
        "2024/a.raf",
        "2024/Rome/c.raf",
        "2024-old/d.raf",
        "2024 x/e.raf",
        "2023/f.raf",
        "z.raf",
    ]
    .iter()
    .map(|name| photos.join(name))
    .collect();
    register(&mut library, scan, &paths);
    library
        .finish_scan(scan, ScanOutcome::Completed)
        .expect("finish");
    let base = library.outermost_roots(root.volume).expect("roots")[0]
        .relative
        .clone();
    let filter = PhotoFilter::default();
    let names = |photos: Vec<catalog_sqlite::LibraryPhoto>| -> Vec<PathBuf> {
        photos.into_iter().map(|photo| photo.path).collect()
    };
    for (relative, subfolders) in [
        (format!("{base}/2024"), true),
        (format!("{base}/2024"), false),
        (base.clone(), true),
    ] {
        // In the grid's order: the paths' bytes.
        let mut all = names(
            library
                .photos_in_folder(root.volume, &relative, subfolders, &filter)
                .expect("all"),
        );
        all.sort_by(|a, b| {
            a.as_os_str()
                .as_encoded_bytes()
                .cmp(b.as_os_str().as_encoded_bytes())
        });
        for limit in [1, 2, 3, 100] {
            let mut first = names(
                library
                    .first_photos_in_folder(root.volume, &relative, subfolders, limit)
                    .expect("first"),
            );
            first.sort_by(|a, b| {
                a.as_os_str()
                    .as_encoded_bytes()
                    .cmp(b.as_os_str().as_encoded_bytes())
            });
            let expected: Vec<PathBuf> = all.iter().take(limit).cloned().collect();
            assert_eq!(first, expected, "{relative} {subfolders} {limit}");
        }
    }
}
