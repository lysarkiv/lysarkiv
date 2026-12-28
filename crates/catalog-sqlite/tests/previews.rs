//! Offline previews in the catalog, the library v10 migration (#227,
//! step 3) and the v21 one (#526: *As viewed* by default).

mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use catalog_sqlite::{
    CacheEntry, CollectionKind, DEFAULT_PREVIEW_BUDGET, FileIdentity, Flag, IndexOutcome,
    IndexedPhoto, LIBRARY_COMPONENT_VERSION, Library, OfflineMark, PhotoId, PhotoMetadata,
    PreviewKind, PreviewNeed, PreviewOrigin, PreviewPolicy, PreviewRules, PreviewScope,
    ScanOutcome, SourceFile, Storage, ThumbnailKeeping, VolumeId, VolumeIdentity, VolumeKind,
    VolumeState,
};
use common::DOWNGRADE_TO_V9;
use rusqlite::Connection;

/// 2025-06-15T12:00:00Z.
const NOW_MS: i64 = 1_749_988_800_000;

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "catalog-previews-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("share")).expect("workspace");
        Self(fs::canonicalize(&path).expect("canonical workspace"))
    }

    fn catalog(&self) -> PathBuf {
        self.0.join("catalog.sqlite3")
    }

    fn share(&self) -> PathBuf {
        self.0.join("share")
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A photo to catalog: where it is (relative to the share) and when it was
/// captured.
struct Shot {
    relative: &'static str,
    captured: &'static str,
}

const SHOTS: [Shot; 5] = [
    Shot {
        relative: "2025/June/a.raf",
        captured: "2025-06-01T10:00:00",
    },
    Shot {
        relative: "2025/June/b.raf",
        captured: "2025-06-02T10:00:00",
    },
    Shot {
        relative: "2025/June/Rejects/c.raf",
        captured: "2025-06-03T10:00:00",
    },
    Shot {
        relative: "2019/d.raf",
        captured: "2019-05-01T10:00:00",
    },
    Shot {
        relative: "2019/e.raf",
        captured: "2019-05-02T10:00:00",
    },
];

/// A catalog with one network volume holding [`SHOTS`], indexed.
fn catalog(workspace: &Workspace) -> (Library, VolumeId, Vec<PhotoId>) {
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let volume = library
        .add_volume(
            &VolumeIdentity {
                kind: Some(VolumeKind::Network),
                name: Some("photo".to_owned()),
                share_url: Some("smb://nas/photo".to_owned()),
                ..VolumeIdentity::default()
            },
            &workspace.share(),
            VolumeState::Online,
        )
        .expect("volume");
    library
        .bind_volume(
            volume,
            &VolumeIdentity {
                kind: Some(VolumeKind::Network),
                ..VolumeIdentity::default()
            },
        )
        .expect("bind");
    let root = library.add_root(volume, "").expect("root");
    let files: Vec<SourceFile> = SHOTS
        .iter()
        .enumerate()
        .map(|(index, shot)| {
            let path = workspace.share().join(shot.relative);
            fs::create_dir_all(path.parent().expect("parent")).expect("folder");
            fs::write(&path, b"raw").expect("source");
            SourceFile {
                path,
                identity: identity(index as u64 + 10),
            }
        })
        .collect();
    let scan = library.begin_scan(root.id).expect("scan");
    let ids: Vec<PhotoId> = library
        .register(scan, &files)
        .expect("register")
        .into_iter()
        .map(|registered| registered.photo.id)
        .collect();
    library
        .record_indexed(
            scan,
            &ids.iter()
                .zip(&files)
                .zip(&SHOTS)
                .map(|((id, file), shot)| IndexedPhoto {
                    id: id.clone(),
                    identity: file.identity.clone(),
                    fingerprint: Some(fingerprint(file.identity.byte_size)),
                    outcome: IndexOutcome::Indexed {
                        extractor_version: 1,
                        metadata: Box::new(PhotoMetadata {
                            capture_time: Some(shot.captured.to_owned()),
                            orientation: 1,
                            ..PhotoMetadata::default()
                        }),
                        details: None,
                        thumbnail: Some(entry(
                            PreviewKind::Thumbnail,
                            &format!("thumb-{}", file.identity.byte_size),
                            &fingerprint(file.identity.byte_size),
                            10_000,
                        )),
                    },
                })
                .collect::<Vec<_>>(),
        )
        .expect("record");
    library
        .finish_scan(scan, ScanOutcome::Completed)
        .expect("finish");
    (library, volume, ids)
}

fn identity(size: u64) -> FileIdentity {
    FileIdentity {
        byte_size: size,
        modified_ns: 1,
        change_token: "ctime".to_owned(),
    }
}

fn fingerprint(size: u64) -> String {
    format!("fp-{size}")
}

fn entry(kind: PreviewKind, key: &str, fingerprint: &str, bytes: u64) -> CacheEntry {
    CacheEntry {
        kind,
        storage: Storage::Durable,
        cache_key: key.to_owned(),
        pipeline_version: 1,
        origin: PreviewOrigin::Embedded,
        width: 2048,
        height: 1365,
        byte_size: bytes,
        source_fingerprint: fingerprint.to_owned(),
        edit_revision: None,
    }
}

fn settings_of(library: &Library, volume: VolumeId) -> catalog_sqlite::VolumePreviews {
    library
        .volume_previews()
        .expect("settings")
        .into_iter()
        .find(|settings| settings.volume == volume)
        .expect("volume")
}

/// Each photo's need, in [`SHOTS`] order.
fn needs(library: &Library, volume: VolumeId, ids: &[PhotoId]) -> Vec<PreviewNeed> {
    let candidates = library
        .preview_candidates(volume, NOW_MS)
        .expect("candidates");
    assert_eq!(candidates.len(), ids.len());
    ids.iter()
        .map(|id| {
            candidates
                .iter()
                .find(|candidate| &candidate.id == id)
                .expect("candidate")
                .need
        })
        .collect()
}

use PreviewNeed::{Never, Pinned, Viewed};

/// A drive added since #526 keeps the previews of photos as they are
/// viewed; *Selected*'s rules still start with Picked for when it is
/// chosen. Drives added before move to it too unless they were changed
/// (see the v20 migration test).
#[test]
fn a_new_volume_keeps_viewed_photos_by_default() {
    let workspace = Workspace::new("defaults");
    let (mut library, volume, ids) = catalog(&workspace);
    let settings = settings_of(&library, volume);
    assert_eq!(settings.policy, PreviewPolicy::Viewed);
    assert_eq!(settings.rules, PreviewRules::default());
    assert!(settings.rules.picked);
    assert_eq!(library.preview_budget().unwrap(), DEFAULT_PREVIEW_BUDGET);
    assert_eq!(
        library.thumbnail_keeping().unwrap(),
        ThumbnailKeeping::Durable
    );

    assert_eq!(needs(&library, volume, &ids), [Viewed; 5]);
    library
        .set_flag(std::slice::from_ref(&ids[1]), Flag::Picked)
        .unwrap();
    assert_eq!(needs(&library, volume, &ids), [Viewed; 5]);
    library
        .set_preview_policy(volume, PreviewPolicy::Selected, None)
        .unwrap();
    assert_eq!(
        needs(&library, volume, &ids),
        [Viewed, Pinned, Viewed, Viewed, Viewed]
    );
    // Unpicking unpins.
    library
        .set_flag(std::slice::from_ref(&ids[1]), Flag::Unflagged)
        .unwrap();
    assert_eq!(needs(&library, volume, &ids), [Viewed; 5]);
}

#[test]
fn each_policy_and_rule_decides_what_is_pinned() {
    let workspace = Workspace::new("rules");
    let (mut library, volume, ids) = catalog(&workspace);
    library
        .set_flag(std::slice::from_ref(&ids[0]), Flag::Picked)
        .unwrap();
    library
        .set_rating(std::slice::from_ref(&ids[3]), 4)
        .unwrap();
    library
        .set_rating(std::slice::from_ref(&ids[4]), 2)
        .unwrap();

    library
        .set_preview_policy(volume, PreviewPolicy::All, None)
        .unwrap();
    assert_eq!(needs(&library, volume, &ids), [Pinned; 5]);
    library
        .set_preview_policy(volume, PreviewPolicy::None, None)
        .unwrap();
    assert_eq!(needs(&library, volume, &ids), [Never; 5]);
    library
        .set_preview_policy(volume, PreviewPolicy::Viewed, None)
        .unwrap();
    assert_eq!(needs(&library, volume, &ids), [Viewed; 5]);

    // Rating ≥ 3 and the last 12 months; picked off.
    let rules = PreviewRules {
        picked: false,
        min_rating: Some(3),
        recent_months: Some(12),
        in_collection: false,
    };
    library
        .set_preview_policy(volume, PreviewPolicy::Selected, Some(&rules))
        .unwrap();
    assert_eq!(settings_of(&library, volume).rules, rules);
    assert_eq!(
        needs(&library, volume, &ids),
        [Pinned, Pinned, Pinned, Pinned, Viewed]
    );

    // In a collection: an ordinary collection counts, the Quick
    // Collection does not.
    let rules = PreviewRules {
        picked: false,
        min_rating: None,
        recent_months: None,
        in_collection: true,
    };
    library
        .set_preview_policy(volume, PreviewPolicy::Selected, Some(&rules))
        .unwrap();
    let trip = library
        .create_collection(CollectionKind::Collection, "Trip", None)
        .unwrap();
    library
        .add_to_collection(trip.id, std::slice::from_ref(&ids[2]))
        .unwrap();
    let quick = library.quick_collection().unwrap();
    library
        .add_to_collection(quick, std::slice::from_ref(&ids[3]))
        .unwrap();
    assert_eq!(
        needs(&library, volume, &ids),
        [Viewed, Viewed, Pinned, Viewed, Viewed]
    );

    // What each choice would pin, for the cost table.
    let candidates = library.preview_candidates(volume, NOW_MS).unwrap();
    let pinned_under = |policy: PreviewPolicy| {
        let index = PreviewPolicy::ALL
            .iter()
            .position(|candidate| *candidate == policy)
            .unwrap();
        candidates
            .iter()
            .filter(|candidate| candidate.pinned_under[index])
            .count()
    };
    assert_eq!(pinned_under(PreviewPolicy::None), 0);
    assert_eq!(pinned_under(PreviewPolicy::Viewed), 0);
    assert_eq!(pinned_under(PreviewPolicy::Selected), 1);
    assert_eq!(pinned_under(PreviewPolicy::All), 5);

    assert!(
        library
            .set_preview_policy(VolumeId::from_catalog(99), PreviewPolicy::All, None)
            .is_err()
    );
}

#[test]
fn folder_marks_override_the_policy_and_the_nearest_wins() {
    let workspace = Workspace::new("folders");
    let (mut library, volume, ids) = catalog(&workspace);
    library
        .set_preview_policy(volume, PreviewPolicy::None, None)
        .unwrap();
    library
        .set_folder_offline(volume, "2025/June", Some(OfflineMark::Pin))
        .unwrap();
    library
        .set_folder_offline(volume, "2025/June/Rejects", Some(OfflineMark::Exclude))
        .unwrap();
    assert_eq!(
        needs(&library, volume, &ids),
        [Pinned, Pinned, Never, Never, Never]
    );
    let mut marks = library.folder_marks().unwrap();
    marks.sort_by(|a, b| a.1.cmp(&b.1));
    assert_eq!(
        marks,
        [
            (volume, "2025/June".to_owned(), OfflineMark::Pin),
            (volume, "2025/June/Rejects".to_owned(), OfflineMark::Exclude),
        ]
    );

    // A folder no photo is in directly can be marked; its subfolders
    // follow.
    library
        .set_folder_offline(volume, "/2019/", Some(OfflineMark::Pin))
        .unwrap();
    library
        .set_folder_offline(volume, "2025/June/Rejects", None)
        .unwrap();
    assert_eq!(needs(&library, volume, &ids), [Pinned; 5]);

    // Not Offline on the top excludes what has no nearer mark.
    library
        .set_preview_policy(volume, PreviewPolicy::All, None)
        .unwrap();
    library.set_folder_offline(volume, "2019", None).unwrap();
    library
        .set_folder_offline(volume, "", Some(OfflineMark::Exclude))
        .unwrap();
    assert_eq!(
        needs(&library, volume, &ids),
        [Pinned, Pinned, Pinned, Never, Never]
    );
}

#[test]
fn an_offline_collection_or_set_pins_its_photos() {
    let workspace = Workspace::new("collections");
    let (mut library, volume, ids) = catalog(&workspace);
    library
        .set_preview_policy(volume, PreviewPolicy::None, None)
        .unwrap();
    library
        .set_folder_offline(volume, "2019", Some(OfflineMark::Exclude))
        .unwrap();
    let travel = library
        .create_collection(CollectionKind::Set, "Travel", None)
        .unwrap();
    let rome = library
        .create_collection(CollectionKind::Collection, "Rome", Some(travel.id))
        .unwrap();
    library
        .add_to_collection(rome.id, &[ids[0].clone(), ids[3].clone()])
        .unwrap();

    library.set_collection_offline(rome.id, true).unwrap();
    // An offline collection beats Not Offline on the folder.
    assert_eq!(
        needs(&library, volume, &ids),
        [Pinned, Never, Never, Pinned, Never]
    );
    library.set_collection_offline(rome.id, false).unwrap();
    library.set_collection_offline(travel.id, true).unwrap();
    assert_eq!(
        library.offline_collections().unwrap(),
        [travel.id].into_iter().collect()
    );
    assert_eq!(
        needs(&library, volume, &ids),
        [Pinned, Never, Never, Pinned, Never]
    );
    library.set_collection_offline(travel.id, false).unwrap();
    assert_eq!(needs(&library, volume, &ids), [Never; 5]);

    let quick = library.quick_collection().unwrap();
    assert!(library.set_collection_offline(quick, true).is_err());
}

#[test]
fn previews_are_recorded_shown_counted_and_discarded() {
    let workspace = Workspace::new("records");
    let (mut library, volume, ids) = catalog(&workspace);
    let preview = |index: usize| {
        entry(
            PreviewKind::Preview,
            &format!("preview-{index}"),
            &fingerprint(index as u64 + 10),
            800_000,
        )
    };
    library.record_preview(&ids[0], &preview(0), false).unwrap();
    library.record_preview(&ids[3], &preview(3), true).unwrap();
    // A thumbnail is not a preview.
    assert!(
        library
            .record_preview(&ids[1], &entry(PreviewKind::Thumbnail, "t", "fp", 1), false)
            .is_err()
    );

    let first = library.stored_preview(&ids[0]).unwrap().expect("first");
    assert_eq!(first.entry, preview(0));
    assert_eq!(first.last_shown_unix_ms, None);
    assert_eq!(first.last_used_unix_ms(), first.created_unix_ms);
    assert!(!first.stale);
    assert!(
        library
            .stored_preview(&ids[3])
            .unwrap()
            .expect("shown")
            .last_shown_unix_ms
            .is_some()
    );
    library
        .mark_previews_shown(std::slice::from_ref(&ids[0]), 42)
        .unwrap();
    library
        .set_previews_stale(&[(ids[0].clone(), true)])
        .unwrap();
    let first = library.stored_preview(&ids[0]).unwrap().expect("first");
    assert_eq!(first.last_used_unix_ms(), 42);
    assert!(first.stale);
    // The Library's tiles and filter read every preview at once; a
    // thumbnail is not one.
    let flags = library.preview_flags().unwrap();
    assert_eq!(flags.len(), 2);
    assert_eq!(flags.get(&ids[0]), Some(&true));
    assert_eq!(flags.get(&ids[3]), Some(&false));
    // Re-recording keeps when it was shown and is current again.
    library.record_preview(&ids[0], &preview(0), false).unwrap();
    let first = library.stored_preview(&ids[0]).unwrap().expect("first");
    assert_eq!(first.last_shown_unix_ms, Some(42));
    assert!(!first.stale);

    let usage = library.preview_usage().unwrap();
    let usage = usage.get(&volume).expect("usage");
    assert_eq!(usage.previews, 2);
    assert_eq!(usage.preview_bytes, 1_600_000);
    assert_eq!(usage.durable_thumbnails, 5);
    assert_eq!(usage.cached_thumbnails, 0);

    let in_scope = |library: &Library, scope: PreviewScope| {
        let mut found: Vec<PhotoId> = library
            .previews_in(&scope)
            .unwrap()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        found.sort();
        found
    };
    let mut both = vec![ids[0].clone(), ids[3].clone()];
    both.sort();
    assert_eq!(in_scope(&library, PreviewScope::Volume(volume)), both);
    assert_eq!(
        in_scope(&library, PreviewScope::Folder(volume, String::new())),
        both
    );
    assert_eq!(
        in_scope(&library, PreviewScope::Folder(volume, "2025".to_owned())),
        [ids[0].clone()]
    );
    // A prefix of a folder's name is not its parent.
    assert!(in_scope(&library, PreviewScope::Folder(volume, "201".to_owned())).is_empty());
    let set = library
        .create_collection(CollectionKind::Set, "Old", None)
        .unwrap();
    let old = library
        .create_collection(CollectionKind::Collection, "2019", Some(set.id))
        .unwrap();
    library
        .add_to_collection(old.id, std::slice::from_ref(&ids[3]))
        .unwrap();
    assert_eq!(
        in_scope(&library, PreviewScope::Collection(set.id)),
        [ids[3].clone()]
    );

    // Removal is keyed: a newer preview made meanwhile stays.
    assert_eq!(
        library
            .remove_previews(&[(ids[0].clone(), "preview-old".to_owned())])
            .unwrap(),
        0
    );
    assert_eq!(
        library
            .remove_previews(&[(ids[0].clone(), "preview-0".to_owned())])
            .unwrap(),
        1
    );
    assert!(library.stored_preview(&ids[0]).unwrap().is_none());

    // The preview shows on the photo and as its candidate's.
    let photo = library.photo(&ids[3]).unwrap().expect("photo");
    assert_eq!(photo.preview, Some(preview(3)));
    let (found_volume, candidate) = library
        .preview_candidate(&ids[3], NOW_MS)
        .unwrap()
        .expect("candidate");
    assert_eq!(found_volume, volume);
    assert_eq!(
        candidate.preview.map(|stored| stored.entry),
        Some(preview(3))
    );
    assert_eq!(
        library
            .photo_at_path(&workspace.share().join(SHOTS[3].relative))
            .unwrap()
            .map(|photo| photo.id),
        Some(ids[3].clone())
    );
}

#[test]
fn thumbnails_move_between_the_stores() {
    let workspace = Workspace::new("thumbnails");
    let (mut library, volume, _) = catalog(&workspace);
    assert!(
        library
            .thumbnails_to_move(volume, Storage::Durable, 10)
            .unwrap()
            .is_empty()
    );
    let moving = library
        .thumbnails_to_move(volume, Storage::Cache, 3)
        .unwrap();
    assert_eq!(moving.len(), 3);
    library
        .set_thumbnail_storage(
            &moving
                .iter()
                .map(|(id, entry)| (id.clone(), entry.cache_key.clone()))
                .collect::<Vec<_>>(),
            Storage::Cache,
        )
        .unwrap();
    let usage = library.preview_usage().unwrap();
    assert_eq!(usage[&volume].durable_thumbnails, 2);
    assert_eq!(usage[&volume].cached_thumbnails, 3);
    library
        .set_thumbnail_keeping(ThumbnailKeeping::Cache)
        .unwrap();
    library.set_preview_budget(5_000_000_000).unwrap();
    drop(library);
    let library = Library::open(&workspace.catalog()).unwrap();
    assert_eq!(
        library.thumbnail_keeping().unwrap(),
        ThumbnailKeeping::Cache
    );
    assert_eq!(library.preview_budget().unwrap(), 5_000_000_000);
}

#[test]
fn a_library_v9_catalog_gains_offline_previews() {
    let workspace = Workspace::new("v9");
    let (mut library, volume, ids) = catalog(&workspace);
    library
        .set_flag(std::slice::from_ref(&ids[0]), Flag::Picked)
        .unwrap();
    drop(library);
    let raw = Connection::open(workspace.catalog()).expect("raw");
    raw.execute_batch(DOWNGRADE_TO_V9).expect("downgrade");
    let columns: i64 = raw
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('volumes') WHERE name = 'preview_policy'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(columns, 0);
    drop(raw);

    let library = Library::open(&workspace.catalog()).expect("migrate");
    assert_eq!(
        library.library_component_version().unwrap(),
        LIBRARY_COMPONENT_VERSION
    );
    // v10's trial default, Selected with Picked only, then v21's As
    // viewed (#526); the rules stay for when Selected is chosen.
    let settings = settings_of(&library, volume);
    assert_eq!(settings.policy, PreviewPolicy::Viewed);
    assert_eq!(settings.rules, PreviewRules::default());
    // Thumbnails made before stay where they were: in the cache.
    let usage = library.preview_usage().unwrap();
    assert_eq!(usage[&volume].cached_thumbnails, 5);
    assert_eq!(usage[&volume].durable_thumbnails, 0);
    assert_eq!(needs(&library, volume, &ids), [Viewed; 5]);
    assert!(library.folder_marks().unwrap().is_empty());
}

/// Library v21 (#526): a drive still on the trial default, *Selected* with
/// its rules never changed, moves to *As viewed*. A drive whose rules were
/// changed in the sheet, or whose policy is another one, keeps it. Its
/// previews stay.
#[test]
fn a_library_v20_catalog_moves_untouched_drives_to_viewed() {
    let workspace = Workspace::new("v20");
    let (mut library, untouched, ids) = catalog(&workspace);
    let mut add = |name: &str| {
        let mount = workspace.0.join(name);
        fs::create_dir_all(&mount).expect("mount");
        library
            .add_volume(
                &VolumeIdentity {
                    kind: Some(VolumeKind::Network),
                    name: Some(name.to_owned()),
                    share_url: Some(format!("smb://nas/{name}")),
                    ..VolumeIdentity::default()
                },
                &mount,
                VolumeState::Online,
            )
            .expect("volume")
    };
    let (ruled, all, none) = (add("ruled"), add("all"), add("none"));
    let rated = PreviewRules {
        min_rating: Some(3),
        ..PreviewRules::default()
    };
    library
        .set_preview_policy(ruled, PreviewPolicy::Selected, Some(&rated))
        .unwrap();
    library
        .set_preview_policy(all, PreviewPolicy::All, None)
        .unwrap();
    library
        .set_preview_policy(none, PreviewPolicy::None, None)
        .unwrap();
    library
        .set_flag(std::slice::from_ref(&ids[0]), Flag::Picked)
        .unwrap();
    library
        .record_preview(
            &ids[0],
            &entry(PreviewKind::Preview, "kept", &fingerprint(10), 1_500_000),
            false,
        )
        .unwrap();
    drop(library);
    // Back to v20: the untouched drive on v10's trial default.
    let raw = Connection::open(workspace.catalog()).expect("raw");
    raw.execute(
        "UPDATE volumes SET preview_policy = 'selected', preview_rules_json = '{\"picked\":true}'
         WHERE id = ?1",
        [untouched.value()],
    )
    .expect("trial default");
    raw.execute_batch("UPDATE catalog_components SET version = 20 WHERE component = 'library';")
        .expect("downgrade");
    drop(raw);

    let library = Library::open(&workspace.catalog()).expect("migrate");
    assert_eq!(
        library.library_component_version().unwrap(),
        LIBRARY_COMPONENT_VERSION
    );
    let policy = |volume| settings_of(&library, volume).policy;
    assert_eq!(policy(untouched), PreviewPolicy::Viewed);
    assert_eq!(
        settings_of(&library, untouched).rules,
        PreviewRules::default()
    );
    assert_eq!(policy(ruled), PreviewPolicy::Selected);
    assert_eq!(settings_of(&library, ruled).rules, rated);
    assert_eq!(policy(all), PreviewPolicy::All);
    assert_eq!(policy(none), PreviewPolicy::None);
    // The picked photo's preview stays, now one the budget may evict.
    assert!(library.stored_preview(&ids[0]).unwrap().is_some());
    assert_eq!(needs(&library, untouched, &ids), [Viewed; 5]);
}
