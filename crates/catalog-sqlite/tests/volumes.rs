//! Volumes and the library v7 migration (#227, step 1).

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use catalog_sqlite::{
    Availability, EditCatalog, FileIdentity, IndexOutcome, IndexedPhoto, LIBRARY_COMPONENT_VERSION,
    Library, PhotoFilter, PhotoId, ScanOutcome, SourceFile, VolumeIdentity, VolumeKind,
    VolumeState, catalog_backups,
};
use common::DOWNGRADE_TO_V6;
use develop_settings::{ControlId, DevelopSettings, EditDocument, EditHistory, control};
use rusqlite::{Connection, params};

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "catalog-volumes-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("workspace");
        Self(fs::canonicalize(&path).expect("canonical workspace"))
    }

    fn catalog(&self) -> PathBuf {
        self.0.join("catalog.sqlite3")
    }

    fn source(&self, relative: &str) -> PathBuf {
        let path = self.0.join("photos").join(relative);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(&path, b"raw").expect("source");
        path
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A `/Volumes/<name>` that is not mounted on the test machine.
fn absent_volume(tag: &str) -> PathBuf {
    let path = PathBuf::from(format!(
        "/Volumes/lysarkiv-test-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    assert!(!path.exists());
    path
}

fn file(path: &Path, size: u64) -> SourceFile {
    SourceFile {
        path: path.to_path_buf(),
        identity: identity(size),
    }
}

fn identity(size: u64) -> FileIdentity {
    FileIdentity {
        byte_size: size,
        modified_ns: 1,
        change_token: "ctime".to_owned(),
    }
}

/// Registers `files` under `root` in one completed scan.
fn scan(library: &mut Library, root: &Path, files: &[SourceFile]) -> Vec<PhotoId> {
    let root = library.open_root(root).expect("root");
    scan_root(library, root, files)
}

/// [`scan`] as if `root`'s absent volume were mounted, as a share was when
/// a v6 catalog scanned it.
fn scan_mounted(library: &mut Library, root: &Path, files: &[SourceFile]) -> Vec<PhotoId> {
    let root = library.open_root_at(root, true).expect("root");
    scan_root(library, root, files)
}

fn scan_root(
    library: &mut Library,
    root: catalog_sqlite::LibraryRoot,
    files: &[SourceFile],
) -> Vec<PhotoId> {
    let scan = library.begin_scan(root.id).expect("scan");
    let ids: Vec<PhotoId> = library
        .register(scan, files)
        .expect("register")
        .into_iter()
        .map(|registered| registered.photo.id)
        .collect();
    library
        .record_indexed(
            scan,
            &ids.iter()
                .zip(files)
                .map(|(id, file)| IndexedPhoto {
                    id: id.clone(),
                    identity: file.identity.clone(),
                    fingerprint: Some(format!("fp-{}", file.identity.byte_size)),
                    outcome: IndexOutcome::Unsupported {
                        message: "test".to_owned(),
                        thumbnail: None,
                    },
                })
                .collect::<Vec<_>>(),
        )
        .expect("record");
    library
        .finish_scan(scan, ScanOutcome::Completed)
        .expect("finish");
    ids
}

fn photo(library: &Library, id: &PhotoId) -> catalog_sqlite::LibraryPhoto {
    library.photo(id).expect("query").expect("photo")
}

#[test]
fn a_library_v6_catalog_migrates_to_volumes_losslessly() {
    let workspace = Workspace::new("migrate");
    let share = absent_volume("share");
    let card = absent_volume("card");
    let local_a = workspace.source("2024/a.raf");
    let local_b = workspace.source("2024/b.raf");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let local = scan(
        &mut library,
        &workspace.0.join("photos"),
        &[file(&local_a, 10), file(&local_b, 11)],
    );
    let on_share = |name: &str| share.join("Rome").join(name);
    let shared = scan_mounted(
        &mut library,
        &share,
        &[
            file(&on_share("seen.raf"), 20),
            file(&on_share("trashed.raf"), 21),
            file(&on_share("away.raf"), 22),
        ],
    );
    let carded = scan_mounted(&mut library, &card, &[file(&card.join("c.raf"), 30)]);
    library.set_rating(&shared, 4).expect("rate");
    library.set_rating(&local, 2).expect("rate local");
    let mut edits = EditCatalog::open(&workspace.catalog()).expect("edits");
    let spec = control(ControlId::EXPOSURE.as_str()).expect("exposure");
    let mut document = EditDocument::new(DevelopSettings::default(), EditHistory::new(50));
    document.preview(spec, 0.5).expect("preview");
    assert!(document.commit_control(spec));
    edits.save(&shared[0], &document).expect("save");
    edits.save(&local[0], &document).expect("save local");
    drop(edits);
    drop(library);

    // As a v6 catalog would hold them after Thomas's history: b deleted from
    // the local disk; on the share, "trashed" not found by a completed scan
    // that found the others, and everything offline after the share was
    // unmounted (a root-offline scan); the card offline with no scan after.
    let connection = Connection::open(workspace.catalog()).expect("raw");
    connection
        .execute_batch(DOWNGRADE_TO_V6)
        .expect("downgrade");
    let share_root: i64 = connection
        .query_row(
            "SELECT id FROM library_roots WHERE path = ?1",
            [share.to_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    let card_root: i64 = connection
        .query_row(
            "SELECT id FROM library_roots WHERE path = ?1",
            [card.to_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    let insert_scan = |root: i64, outcome: &str, discovered: i64| -> i64 {
        connection
            .execute(
                "INSERT INTO scans (root_id, started_unix_ms, finished_unix_ms, outcome, discovered)
                 VALUES (?1, 4102444800000, 4102444800001, ?2, ?3)",
                params![root, outcome, discovered],
            )
            .unwrap();
        connection.last_insert_rowid()
    };
    let completed = insert_scan(share_root, "completed", 2);
    connection
        .execute(
            "UPDATE photos SET seen_scan = ?1 WHERE id IN (?2, ?3)",
            params![completed, shared[0].as_str(), shared[2].as_str()],
        )
        .unwrap();
    insert_scan(share_root, "root-offline", 0);
    // A stale, empty mount-point directory "completes" with nothing found.
    insert_scan(card_root, "completed", 0);
    connection
        .execute(
            "UPDATE photos SET availability = 'offline'
             WHERE id IN (?1, ?2, ?3, ?4, ?5)",
            params![
                local[1].as_str(),
                shared[0].as_str(),
                shared[1].as_str(),
                shared[2].as_str(),
                carded[0].as_str()
            ],
        )
        .unwrap();
    let count = |sql: &str| -> i64 { connection.query_row(sql, [], |row| row.get(0)).unwrap() };
    let before = (
        count("SELECT COUNT(*) FROM photos"),
        count("SELECT COUNT(*) FROM develop_state"),
        count("SELECT COUNT(*) FROM develop_history"),
        count("SELECT COUNT(*) FROM preview_cache"),
        count("SELECT COUNT(*) FROM scans"),
    );
    let paths: Vec<(String, String)> = {
        let mut statement = connection
            .prepare("SELECT id, source_path FROM photos ORDER BY id")
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    drop(connection);

    let library = Library::open(&workspace.catalog()).expect("migrate");
    assert_eq!(
        library.library_component_version().expect("version"),
        LIBRARY_COMPONENT_VERSION
    );
    let backups = catalog_backups(&workspace.catalog()).expect("backups");
    assert!(
        backups
            .iter()
            .any(|backup| backup.to_str().unwrap().ends_with("-before-library-v7")),
        "{backups:?}"
    );
    let connection = Connection::open(workspace.catalog()).expect("raw");
    let count = |sql: &str| -> i64 { connection.query_row(sql, [], |row| row.get(0)).unwrap() };
    assert_eq!(
        before,
        (
            count("SELECT COUNT(*) FROM photos"),
            count("SELECT COUNT(*) FROM develop_state"),
            count("SELECT COUNT(*) FROM develop_history"),
            count("SELECT COUNT(*) FROM preview_cache"),
            count("SELECT COUNT(*) FROM scans"),
        )
    );
    assert_eq!(count("SELECT COUNT(*) FROM pragma_foreign_key_check"), 0);
    assert_eq!(
        count("SELECT COUNT(*) FROM scans WHERE outcome = 'volume-offline'"),
        1
    );
    for (id, path) in &paths {
        let photo = photo(&library, &PhotoId::from_catalog(id.clone()));
        assert_eq!(photo.path, PathBuf::from(path), "paths are unchanged");
    }

    let volumes = library.volumes().expect("volumes");
    assert_eq!(volumes.len(), 3, "{volumes:?}");
    assert_eq!(volumes[0].kind, VolumeKind::System);
    assert_eq!(volumes[0].state, VolumeState::Online);
    assert_eq!(volumes[0].display_name(), "This Mac");
    let share_volume = volumes
        .iter()
        .find(|volume| volume.mount_path == share)
        .expect("share volume");
    assert_eq!(share_volume.kind, VolumeKind::Unknown);
    assert_eq!(share_volume.state, VolumeState::Offline);
    assert_eq!(
        share_volume.name,
        share.file_name().unwrap().to_str().unwrap()
    );
    assert!(volumes.iter().any(|volume| volume.mount_path == card));

    // Local: a deleted file is missing; the rest is as it was.
    assert_eq!(
        photo(&library, &local[0]).availability,
        Availability::Online
    );
    assert_eq!(photo(&library, &local[0]).culling.rating, 2);
    assert!(photo(&library, &local[0]).has_develop_state);
    assert_eq!(
        photo(&library, &local[1]).availability,
        Availability::Missing
    );
    // The share is offline as a whole; only "trashed" was really not found.
    for id in &shared {
        let photo = photo(&library, id);
        assert_eq!(photo.availability, Availability::Offline);
        assert_eq!(photo.volume, share_volume.id);
        assert_eq!(photo.culling.rating, 4);
    }
    assert!(!photo(&library, &shared[0]).missing_when_scanned);
    assert!(photo(&library, &shared[0]).has_develop_state);
    assert!(photo(&library, &shared[1]).missing_when_scanned);
    assert!(!photo(&library, &shared[2]).missing_when_scanned);
    // An empty scan of a stale mount point is not evidence.
    assert!(!photo(&library, &carded[0]).missing_when_scanned);
    let counts = library.volume_counts().expect("counts");
    assert_eq!(counts[&share_volume.id].photos, 3);
    assert_eq!(counts[&share_volume.id].missing, 1);

    // The share coming back writes only its state; the photos follow.
    let mut library = library;
    assert!(
        library
            .set_volume_state(share_volume.id, VolumeState::Online)
            .expect("online")
    );
    assert_eq!(
        photo(&library, &shared[0]).availability,
        Availability::Online
    );
    assert_eq!(
        photo(&library, &shared[1]).availability,
        Availability::Missing
    );
    let missing = library
        .photos_under(
            &share,
            &PhotoFilter {
                availability: Some(Availability::Missing),
                ..PhotoFilter::default()
            },
        )
        .expect("missing");
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].id, shared[1]);
}

#[test]
fn an_offline_volume_writes_nothing_and_a_remount_rewrites_derived_paths_only() {
    let workspace = Workspace::new("remount");
    let share = absent_volume("photo");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let path = share.join("2024/Rome/a.raf");
    let ids = scan(&mut library, &share.join("2024"), &[file(&path, 10)]);
    let root = library
        .find_root(&share.join("2024"))
        .expect("find")
        .expect("root");
    let volume = library
        .volume(root.volume)
        .expect("volume")
        .expect("exists");
    assert_eq!(volume.kind, VolumeKind::Unknown);
    assert_eq!(volume.state, VolumeState::Offline, "the path is not there");
    assert_eq!(photo(&library, &ids[0]).availability, Availability::Offline);

    // A scan of an offline volume writes no availability.
    let scan_id = library.begin_scan(root.id).expect("scan");
    assert!(
        library
            .finish_scan(scan_id, ScanOutcome::VolumeOffline)
            .expect("finish")
            .is_empty()
    );
    library
        .set_volume_state(volume.id, VolumeState::Online)
        .expect("online");
    assert_eq!(photo(&library, &ids[0]).availability, Availability::Online);
    library
        .set_rating(std::slice::from_ref(&ids[0]), 5)
        .expect("rate");

    let moved = PathBuf::from(format!("{}-1", share.display()));
    assert!(
        library
            .set_volume_mount(volume.id, &moved)
            .expect("remount")
    );
    assert!(!library.set_volume_mount(volume.id, &moved).expect("again"));
    let after = photo(&library, &ids[0]);
    assert_eq!(after.path, moved.join("2024/Rome/a.raf"));
    assert_eq!(after.culling.rating, 5);
    assert_eq!(after.availability, Availability::Online);
    let root = library.root(root.id).expect("root").expect("exists");
    assert_eq!(root.path, moved.join("2024"));
    assert!(
        library
            .find_root(&share.join("2024"))
            .expect("old")
            .is_none()
    );
    assert_eq!(
        library
            .find_root(&moved.join("2024"))
            .expect("new")
            .map(|found| found.id),
        Some(root.id)
    );
    assert_eq!(
        library
            .photos_under(&moved, &PhotoFilter::default())
            .expect("under")
            .len(),
        1
    );
    // Registering the same file at its new path keeps its id.
    let scan_id = library.begin_scan(root.id).expect("scan");
    let again = library
        .register(scan_id, &[file(&moved.join("2024/Rome/a.raf"), 10)])
        .expect("register");
    assert_eq!(again[0].photo.id, ids[0]);
    assert!(!again[0].needs_index);
}

#[test]
fn two_volumes_sharing_a_mount_path_do_not_clash() {
    let workspace = Workspace::new("shared-path");
    let mount = absent_volume("photo");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let path = mount.join("2024/a.raf");
    let nas = scan(&mut library, &mount, &[file(&path, 10)]);
    let nas_root = library.find_root(&mount).expect("find").expect("root");
    let nas_volume = nas_root.volume;
    library
        .bind_volume(
            nas_volume,
            &VolumeIdentity {
                kind: Some(VolumeKind::Network),
                share_url: Some("smb://nas/photo".to_owned()),
                ..VolumeIdentity::default()
            },
        )
        .expect("bind");
    assert_eq!(
        library.volume(nas_volume).unwrap().unwrap().display_name(),
        "photo on nas"
    );

    // A disk with the same name now holds the mount path.
    let disk = library
        .add_volume(
            &VolumeIdentity {
                kind: Some(VolumeKind::External),
                name: Some("photo".to_owned()),
                volume_uuid: Some("DISK-UUID".to_owned()),
                ..VolumeIdentity::default()
            },
            &mount,
            VolumeState::Online,
        )
        .expect("disk");
    let disk_root = library.add_root(disk, "").expect("disk root");
    assert_eq!(disk_root.path, mount);
    assert_ne!(disk_root.id, nas_root.id);
    assert_eq!(
        library.find_root(&mount).expect("find").map(|root| root.id),
        Some(disk_root.id),
        "the online volume's folder is preferred"
    );
    let scan_id = library.begin_scan(disk_root.id).expect("scan");
    let disk_photos = library
        .register(scan_id, &[file(&mount.join("other.raf"), 5)])
        .expect("register");
    library
        .finish_scan(scan_id, ScanOutcome::Completed)
        .expect("finish");
    assert_eq!(disk_photos[0].photo.volume, disk);
    // The share's photo at the same path is untouched: offline, not missing.
    let shared = photo(&library, &nas[0]);
    assert_eq!(shared.availability, Availability::Offline);
    assert!(!shared.missing_when_scanned);
    assert_eq!(
        library
            .photos_in_root(nas_root.id, &PhotoFilter::default())
            .expect("nas photos")
            .iter()
            .map(|photo| photo.id.clone())
            .collect::<Vec<_>>(),
        nas
    );
    assert_eq!(
        library
            .photos_under(&mount, &PhotoFilter::default())
            .expect("under")
            .len(),
        1,
        "the path reads as the online volume's"
    );
}

#[test]
fn identities_aliases_refusals_labels_and_probe_samples() {
    let workspace = Workspace::new("identity");
    let mount = absent_volume("photo");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let files: Vec<SourceFile> = (0..12)
        .map(|index| {
            file(
                &mount.join(format!("{}/p{index}.raf", index % 4)),
                index + 1,
            )
        })
        .collect();
    let ids = scan(&mut library, &mount, &files);
    let volume = photo(&library, &ids[0]).volume;
    library
        .bind_volume(
            volume,
            &VolumeIdentity {
                kind: Some(VolumeKind::Network),
                share_url: Some("smb://nas/photo".to_owned()),
                fs_type: Some("smbfs".to_owned()),
                ..VolumeIdentity::default()
            },
        )
        .expect("bind");
    library
        .add_volume_alias(volume, "smb://192.168.1.20/photo")
        .expect("alias");
    library
        .add_volume_alias(volume, "smb://192.168.1.20/photo")
        .expect("alias twice");
    library
        .add_volume_refusal(volume, "smb://other/photo")
        .expect("refuse");
    library
        .rename_volume(volume, Some("Home NAS"))
        .expect("rename");
    let bound = library.volume(volume).unwrap().unwrap();
    assert_eq!(bound.aliases, ["smb://192.168.1.20/photo"]);
    assert!(bound.answers_to("smb://nas/photo"));
    assert!(bound.answers_to("smb://192.168.1.20/photo"));
    assert!(!bound.answers_to("smb://other/photo"));
    assert!(bound.refuses("smb://other/photo"));
    assert_eq!(bound.display_name(), "Home NAS");
    assert_eq!(bound.fs_type.as_deref(), Some("smbfs"));
    library.rename_volume(volume, Some("  ")).expect("clear");
    assert_eq!(
        library.volume(volume).unwrap().unwrap().display_name(),
        "photo on nas"
    );

    let samples = library.probe_sample(volume, 8).expect("samples");
    assert_eq!(samples.len(), 8);
    let folders: std::collections::HashSet<&str> = samples
        .iter()
        .map(|sample| sample.relative_path.split('/').next().unwrap())
        .collect();
    assert_eq!(folders.len(), 4, "spread over the folders: {samples:?}");
    assert!(samples.iter().all(|sample| sample.fingerprint.is_some()));
    assert!(
        samples
            .iter()
            .all(|sample| mount.join(&sample.relative_path).starts_with(&mount))
    );
    assert!(library.probe_sample(volume, 0).expect("none").is_empty());
}

#[test]
fn a_folder_that_could_not_be_listed_makes_nothing_under_it_missing() {
    let workspace = Workspace::new("partial");
    let a = workspace.source("ok/a.raf");
    let b = workspace.source("locked/b.raf");
    let c = workspace.source("locked/deeper/c.raf");
    let root_path = workspace.0.join("photos");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let ids = scan(
        &mut library,
        &root_path,
        &[file(&a, 1), file(&b, 2), file(&c, 3)],
    );
    let root = library.open_root(&root_path).expect("root");
    let scan_id = library.begin_scan(root.id).expect("scan");
    library.register(scan_id, &[]).expect("register");
    let missing = library
        .finish_scan_skipping(scan_id, ScanOutcome::Partial, &[root_path.join("locked")])
        .expect("finish");
    assert_eq!(
        missing.iter().map(|photo| &photo.id).collect::<Vec<_>>(),
        [&ids[0]]
    );
    assert_eq!(photo(&library, &ids[1]).availability, Availability::Online);
    assert_eq!(photo(&library, &ids[2]).availability, Availability::Online);
    // No access and failures write nothing either.
    for outcome in [ScanOutcome::NoAccess, ScanOutcome::Failed] {
        let scan_id = library.begin_scan(root.id).expect("scan");
        assert!(
            library
                .finish_scan(scan_id, outcome)
                .expect("finish")
                .is_empty()
        );
    }
}
