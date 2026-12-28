//! Volumes (#227) on the real window, catalog and Library: offline photos
//! grey without a catalog write, a trashed photo says missing, the
//! content-probe question and the `library.volume.*` commands. The
//! monitor's events are injected where a test cannot unplug a disk; the
//! end-to-end volume logic is checked in `library-index`'s tests.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use catalog_sqlite::{Availability, Library, PhotoFilter, VolumeId, VolumeState};
use library_index::{VolumeEvent, VolumeQuestion};
use serde_json::{Value, json};
use slint::platform::Key;
use slint::{ComponentHandle, Model};

use super::{Harness, wait_for_grid};
use crate::control::widgets;
use crate::library::{self, LibraryController};
use crate::{LibraryState, TileState, VolumeQuestionState, install_library};

const ORIGINALS: [&str; 3] = [
    "fujifilm-gfx-50r-iso100-compressed.raf",
    "fujifilm-x-pro2-iso500-compressed.raf",
    "pentax-k10d-iso100.pef",
];

fn tile_states(ui: &Harness) -> Vec<TileState> {
    ui.app
        .global::<LibraryState>()
        .get_tiles()
        .iter()
        .filter(|tile| tile.shown)
        .map(|tile| tile.state)
        .collect()
}

/// Drains until `done` holds.
fn wait_until(
    ui: &mut Harness,
    library: &RefCell<LibraryController>,
    what: &str,
    done: impl Fn(&LibraryController) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        library.borrow_mut().drain();
        ui.render();
        if done(&library.borrow()) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The monitor's last report with `volume`'s state (and mount path) set.
fn reported(
    library: &RefCell<LibraryController>,
    volume: VolumeId,
    state: VolumeState,
    mount_path: Option<&Path>,
) -> Vec<library_index::VolumeStatus> {
    let mut statuses = library.borrow().volume_statuses().to_vec();
    let status = statuses
        .iter_mut()
        .find(|status| status.volume.id == volume)
        .expect("the folder's volume is reported");
    status.volume.state = state;
    if let Some(path) = mount_path {
        status.volume.mount_path = path.to_path_buf();
    }
    statuses
}

#[test]
fn offline_greys_without_a_write_missing_is_missing_and_the_question_is_asked() {
    require_raw_fixtures!(ORIGINALS);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace =
        std::env::temp_dir().join(format!("lysarkiv227-volumes-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    let folder = workspace.join("photos");
    std::fs::create_dir_all(&folder).expect("workspace");
    for name in ORIGINALS {
        let (source, target) = (fixtures.join(name), folder.join(name));
        if std::fs::hard_link(&source, &target).is_err() {
            std::fs::copy(&source, &target).expect("copy fixture");
        }
    }
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    let _installed = install_library(&ui.app, &library, &ui.editor);
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let status = || app.global::<LibraryState>().get_status_label().to_string();
    let question = app.global::<VolumeQuestionState>();

    // Every command is listed.
    let listed = commands.describe();
    for id in [
        "library.volume.connect",
        "library.volume.rename",
        "library.volume.identify",
        "library.volume.refresh",
    ] {
        assert!(
            listed
                .as_array()
                .expect("list")
                .iter()
                .any(|command| command["id"] == id),
            "{id}"
        );
    }

    run("library.open_folder", json!({ "path": folder })).expect("open folder");
    wait_for_grid(&mut ui, &library, 3);
    wait_until(
        &mut ui,
        &library,
        "the monitor's counts after the scan",
        |library| {
            library.folder().is_some_and(|(_, volume)| {
                volume.is_some_and(|volume| {
                    library
                        .volume_statuses()
                        .iter()
                        .any(|status| status.volume.id == volume && status.counts.photos >= 3)
                })
            })
        },
    );
    let volume = library
        .borrow()
        .folder()
        .and_then(|(_, volume)| volume)
        .expect("volume");
    // The scan's snapshot gave the canonical path (temp dirs are symlinked
    // on macOS).
    let canonical = std::fs::canonicalize(&folder).expect("canonical");
    assert_eq!(
        library
            .borrow()
            .folder()
            .map(|(path, _)| path.to_path_buf()),
        Some(canonical.clone())
    );
    let report = library.borrow().volumes_report();
    let entry = report["volumes"]
        .as_array()
        .expect("volumes")
        .iter()
        .find(|entry| entry["id"] == volume.value())
        .cloned()
        .expect("the folder's volume is listed");
    assert_eq!(entry["kind"], "system", "{entry}");
    assert_eq!(entry["name"], "This Mac", "{entry}");
    assert_eq!(entry["state"], "online", "{entry}");
    assert!(entry["photos"].as_u64().unwrap_or(0) >= 3, "{entry}");
    assert_eq!(report["availability"]["online"], 3, "{report}");

    // Unplugged: the photos grey and say offline; nothing is written.
    let volumes = reported(&library, volume, VolumeState::Offline, None);
    library
        .borrow_mut()
        .inject_volume_events(vec![VolumeEvent::Volumes {
            volumes,
            came_online: Vec::new(),
            went_offline: vec![volume],
        }]);
    ui.render();
    assert_eq!(tile_states(&ui), vec![TileState::Offline; 3]);
    assert!(
        status().contains("This Mac is not connected: showing cached photos"),
        "{}",
        status()
    );
    assert!(status().contains("3 offline"), "{}", status());
    let first = library.borrow().photos()[0].clone();
    // It opens read-only from what is kept (#227 step 3), but does not
    // export.
    assert_eq!(
        LibraryController::develop_blocker(&first),
        None,
        "{first:?}"
    );
    assert!(
        LibraryController::export_blocker(&first).is_some_and(|text| text.contains("offline")),
        "{first:?}"
    );
    assert_eq!(
        library.borrow().volumes_report()["availability"]["offline"],
        3
    );
    ui.snapshot("volumes-1-offline");
    let stored = Library::open(&catalog)
        .expect("catalog")
        .photos_under(&canonical, &PhotoFilter::default())
        .expect("photos");
    assert!(
        stored
            .iter()
            .all(|photo| photo.availability == Availability::Online),
        "going offline wrote no photo rows"
    );

    // Back: the folder is scanned again.
    let volumes = reported(&library, volume, VolumeState::Online, None);
    library
        .borrow_mut()
        .inject_volume_events(vec![VolumeEvent::Volumes {
            volumes,
            came_online: vec![volume],
            went_offline: Vec::new(),
        }]);
    assert!(!library.borrow().is_idle(), "scanning again");
    wait_for_grid(&mut ui, &library, 3);
    assert_eq!(tile_states(&ui), vec![TileState::Ready; 3]);

    // Trashed: missing, not offline.
    std::fs::remove_file(folder.join(ORIGINALS[1])).expect("trash one");
    run("library.open_folder", json!({ "path": folder })).expect("rescan");
    wait_for_grid(&mut ui, &library, 2);
    let states = tile_states(&ui);
    assert_eq!(
        states
            .iter()
            .filter(|state| **state == TileState::Missing)
            .count(),
        1,
        "{states:?}"
    );
    assert!(status().contains("1 missing"), "{}", status());
    assert!(!status().contains("offline"), "{}", status());
    let gone = library
        .borrow()
        .photos()
        .into_iter()
        .find(|photo| photo.file_name() == ORIGINALS[1])
        .cloned()
        .expect("still listed");
    assert_eq!(gone.availability, Availability::Missing);
    assert!(
        LibraryController::develop_blocker(&gone).is_some_and(|text| text.contains("missing")),
        "{gone:?}"
    );
    assert_eq!(
        library.borrow().volumes_report()["availability"]["missing"],
        1
    );
    wait_until(&mut ui, &library, "the volume's missing count", |library| {
        library
            .volume_statuses()
            .iter()
            .any(|status| status.volume.id == volume && status.counts.missing == 1)
    });
    ui.snapshot("volumes-2-missing");

    // The content-probe question.
    library
        .borrow_mut()
        .inject_volume_events(vec![VolumeEvent::Question(VolumeQuestion {
            volume,
            known: "photo on nas".to_owned(),
            found: "photo on 192.168.1.20".to_owned(),
            identity: "smb://192.168.1.20/photo".to_owned(),
            mount_path: PathBuf::from("/Volumes/photo-1"),
            sampled: 8,
            matched: 8,
            photos: 47_772,
        })]);
    ui.render();
    assert!(question.get_open());
    assert_eq!(
        question.get_title(),
        r#"Is "photo on 192.168.1.20" the same as "photo on nas"?"#
    );
    let detail = question.get_detail().to_string();
    assert!(detail.contains("8 of 8 sampled photos"), "{detail}");
    assert!(
        detail.contains(r#"47,772 photos in this archive are on "photo on nas""#),
        "{detail}"
    );
    assert_eq!(question.get_accept_label(), r#"Use It for "photo on nas""#);
    ui.snapshot("volumes-3-question");
    // Both answers fit on a 13" screen.
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    for id in ["volume.keep_separate", "volume.use_it"] {
        let (left, top, width, height) = widgets::find(&ui.app, id).expect(id).rect();
        assert!(
            left >= 0.0 && top >= 0.0 && left + width <= 1440.0 && top + height <= 891.0,
            "{id} at {left},{top} {width}x{height}"
        );
    }
    ui.app
        .window()
        .set_size(slint::PhysicalSize::new(super::WIDTH, super::HEIGHT));
    ui.render();
    // Esc puts it away unanswered.
    ui.press_key(Key::Escape);
    ui.render();
    assert!(!question.get_open());
    assert_eq!(
        library.borrow().volumes_report()["question"]["found"],
        "photo on 192.168.1.20"
    );
    // The answer goes to the monitor, which had not asked (injected).
    run(
        "library.volume.identify",
        json!({ "volume": volume.value(), "accept": false }),
    )
    .expect("answer");
    assert_eq!(library.borrow().volumes_report()["question"], Value::Null);
    // A volume's failure is a message (#411).
    wait_until(&mut ui, &library, "the monitor's reply", |library| {
        library
            .inspect_messages()
            .to_string()
            .contains("no question is open")
    });
    assert!(
        run(
            "library.volume.identify",
            json!({ "volume": volume.value(), "accept": true }),
        )
        .is_err(),
        "no question now"
    );

    // Connect is for shares; rename names a volume.
    assert!(
        run(
            "library.volume.connect",
            json!({ "volume": volume.value() })
        )
        .is_err()
    );
    assert!(
        run(
            "library.volume.rename",
            json!({ "volume": 999_999, "label": "x" })
        )
        .is_err()
    );
    run(
        "library.volume.rename",
        json!({ "volume": volume.value(), "label": "Studio" }),
    )
    .expect("rename");
    wait_until(&mut ui, &library, "the new name", |library| {
        library
            .volume_statuses()
            .iter()
            .any(|status| status.volume.id == volume && status.volume.display_name() == "Studio")
    });
    run(
        "library.volume.rename",
        json!({ "volume": volume.value(), "label": "" }),
    )
    .expect("clear the name");
    wait_until(&mut ui, &library, "the name back", |library| {
        library
            .volume_statuses()
            .iter()
            .any(|status| status.volume.id == volume && status.volume.display_name() == "This Mac")
    });
    run("library.volume.refresh", Value::Null).expect("refresh");

    // Remounted elsewhere: the folder and its rows follow the volume.
    let moved = PathBuf::from("/Volumes/lysarkiv227-renamed");
    let before = library
        .borrow()
        .volume_statuses()
        .iter()
        .find(|status| status.volume.id == volume)
        .map(|status| status.volume.mount_path.clone())
        .expect("mount path");
    let volumes = reported(&library, volume, VolumeState::Online, Some(&moved));
    library
        .borrow_mut()
        .inject_volume_events(vec![VolumeEvent::Volumes {
            volumes,
            came_online: Vec::new(),
            went_offline: Vec::new(),
        }]);
    let expected = moved.join(canonical.strip_prefix(&before).expect("under the mount"));
    assert_eq!(
        library
            .borrow()
            .folder()
            .map(|(path, _)| path.to_path_buf()),
        Some(expected.clone())
    );
    assert!(
        library
            .borrow()
            .photos()
            .iter()
            .all(|photo| photo.path.starts_with(&expected)),
        "rows follow the volume"
    );

    library.borrow_mut().shutdown();
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
