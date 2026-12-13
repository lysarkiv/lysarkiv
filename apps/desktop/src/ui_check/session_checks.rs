//! Reopening where the last session left off (#315): a relaunch comes back
//! to the view, source, filter and photo; a source whose volume went
//! offline, or a folder that is gone, gives way to All Photos with a note;
//! Settings window’s At Launch: Show the import screen opens the sheet instead.
//! Each relaunch runs on a thread of its own: Slint's platform is set once
//! per thread.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use catalog_sqlite::{Flag, PhotoId, VolumeKind, VolumeState};
use library_index::VolumeEvent;
use serde_json::{Value, json};
use slint::ComponentHandle;

use super::{Harness, three_fixtures, wait_for_grid};
use crate::library::{self, LibraryController, Source};
use crate::session::{self, Launched};
use crate::{LibraryState, PreferencesState, browse, layout};

/// A window and Library on `catalog`, as `run_window` builds them before
/// it decides what to show.
fn launch(catalog: &Path) -> (Harness, Rc<RefCell<LibraryController>>) {
    launch_with(catalog, crate::ui_check::fake_mounts::fake_mounts())
}

/// [`launch`] with the mount table `mounts`.
fn launch_with(
    catalog: &Path,
    mounts: std::sync::Arc<dyn library_index::MountSource>,
) -> (Harness, Rc<RefCell<LibraryController>>) {
    let paths = library::LibraryPaths {
        catalog: catalog.to_path_buf(),
        cache_dir: catalog.with_extension("cache"),
    };
    let ui = Harness::start(catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        mounts,
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    (ui, library)
}

/// Quits: keeps the session as `run_window` does after the event loop.
fn quit(ui: Harness, library: Rc<RefCell<LibraryController>>, catalog: &Path) {
    session::Keeper::new(Some(catalog), &Launched::Nothing).save_at_quit(&ui.app, &library);
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
}

/// Runs `relaunch` as a new process would: on a thread of its own.
fn relaunched(relaunch: impl FnOnce() + Send) {
    std::thread::scope(|scope| {
        scope.spawn(relaunch).join().expect("relaunch");
    });
}

fn drain_until(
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

fn workspace(name: &str) -> PathBuf {
    let workspace = std::env::temp_dir().join(format!("desktop-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    workspace
}

#[test]
fn a_relaunch_reopens_develop_on_the_photo_in_the_filtered_collection() {
    let fixtures = three_fixtures();
    let workspace = workspace("session-reopen-check");
    let catalog = workspace.join("catalog.sqlite3");

    let (mut ui, library) = launch(&catalog);
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| {
        commands
            .execute(id, &params)
            .unwrap_or_else(|error| panic!("{id}: {error:?}"));
    };
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let ids: Vec<PhotoId> = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.id.clone())
        .collect();
    // A collection of the three, the last two picked, filtered on picks.
    library.borrow_mut().select_ids(&ids, &ids[0]);
    run(
        "library.collection.new",
        json!({ "name": "Rome", "add": "selection" }),
    );
    let collection = match library.borrow().source() {
        Some(Source::Collection(id)) => *id,
        other => {
            let report = library.borrow().inspect_collections();
            let id = report["collections"]
                .as_array()
                .and_then(|collections| {
                    collections
                        .iter()
                        .find(|collection| collection["name"] == "Rome")
                })
                .and_then(|collection| collection["id"].as_i64())
                .unwrap_or_else(|| panic!("no collection Rome ({other:?})"));
            library.borrow().known_collection(id).expect("collection")
        }
    };
    run(
        "library.source",
        json!({ "kind": "collection", "id": collection.value() }),
    );
    for id in &ids[1..] {
        library.borrow_mut().select_id(id);
        ui.key('p');
    }
    run("library.filter", json!({ "flag": "pick", "on": true }));
    ui.render();
    assert_eq!(library.borrow().shown_count(), 2);
    library.borrow_mut().select_id(&ids[2]);
    ui.key('d');
    ui.render();
    assert!(!ui.app.global::<LibraryState>().get_active(), "in Develop");
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[2]));
    quit(ui, library, &catalog);
    let saved = std::fs::read_to_string(session::path_for(&catalog)).expect("kept");
    assert!(saved.contains("\"develop\""), "{saved}");

    relaunched(|| {
        let (mut ui, library) = launch(&catalog);
        let launched = session::launch(&ui.app, &library, &ui.editor, Some(&catalog));
        ui.render();
        assert_eq!(launched, Launched::Reopened(None));
        assert!(
            !ui.app.global::<LibraryState>().get_active(),
            "back in Develop"
        );
        assert!(!crate::loupe::active(&ui.app));
        assert_eq!(
            library.borrow().source(),
            Some(&Source::Collection(collection))
        );
        assert_eq!(library.borrow().filter().flags, vec![Flag::Picked]);
        assert_eq!(library.borrow().shown_count(), 2);
        assert_eq!(library.borrow().selected_id(), Some(&ids[2]));
        assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[2]));
        assert_eq!(
            layout::inspect(&ui.app)["view"],
            "develop",
            "the layout follows"
        );

        // The photo was removed from the collection: the nearest one is
        // selected, in the grid.
        browse::show_grid(&ui.app, &library);
        library.borrow_mut().select_id(&ids[2]);
        quit(ui, library, &catalog);
    });
    let mut saved: Value =
        serde_json::from_str(&std::fs::read_to_string(session::path_for(&catalog)).expect("kept"))
            .expect("json");
    assert_eq!(saved["view"], "library");
    saved["grid"]["current"]["id"] = json!("gone");
    saved["grid"]["selection"] = json!(["gone"]);
    std::fs::write(session::path_for(&catalog), saved.to_string()).expect("write");
    relaunched(|| {
        let (mut ui, library) = launch(&catalog);
        let launched = session::launch(&ui.app, &library, &ui.editor, Some(&catalog));
        ui.render();
        assert_eq!(launched, Launched::Reopened(None));
        assert!(ui.app.global::<LibraryState>().get_active(), "the grid");
        assert_eq!(
            library.borrow().selected_id(),
            Some(&ids[2]),
            "the photo at the gone one's place"
        );
        library.borrow_mut().shutdown();
    });
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn a_relaunch_falls_back_to_all_photos_when_the_folder_is_offline_or_gone() {
    let workspace = workspace("session-offline-check");
    let folder = workspace.join("photos");
    std::fs::create_dir_all(&folder).expect("folder");
    for entry in std::fs::read_dir(three_fixtures()).expect("fixtures") {
        let source = entry.expect("fixture").path();
        let target = folder.join(source.file_name().expect("name"));
        if std::fs::hard_link(&source, &target).is_err() {
            std::fs::copy(&source, &target).expect("copy fixture");
        }
    }
    let catalog = workspace.join("catalog.sqlite3");

    let (mut ui, library) = launch(&catalog);
    library.borrow_mut().open_folder(&folder).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let second = library.borrow().photos()[1].id.clone();
    library.borrow_mut().select_id(&second);
    quit(ui, library, &catalog);
    let saved = || std::fs::read_to_string(session::path_for(&catalog)).expect("kept");
    let before = saved();
    assert!(before.contains("\"folder\""), "{before}");

    // The folder's volume is a share that went offline.
    relaunched(|| {
        let (mut ui, library) = launch(&catalog);
        drain_until(&mut ui, &library, "the monitor's report", |library| {
            !library.volume_statuses().is_empty()
        });
        let mut volumes = library.borrow().volume_statuses().to_vec();
        for status in &mut volumes {
            status.volume.kind = VolumeKind::Network;
            status.volume.label = Some("Studio NAS".to_owned());
            status.volume.state = VolumeState::Offline;
        }
        library
            .borrow_mut()
            .inject_volume_events(vec![VolumeEvent::Volumes {
                volumes,
                came_online: Vec::new(),
                went_offline: Vec::new(),
            }]);
        let launched = session::launch(&ui.app, &library, &ui.editor, Some(&catalog));
        ui.render();
        let Launched::Reopened(Some(note)) = &launched else {
            panic!("{launched:?}");
        };
        assert_eq!(
            note,
            "The folder photos is on Studio NAS, which is offline: showing All Photos"
        );
        assert_eq!(library.borrow().source(), Some(&Source::All));
        assert!(ui.app.global::<LibraryState>().get_active(), "the grid");
        let status = ui.app.global::<LibraryState>().get_status_label();
        assert!(status.contains(note.as_str()), "{status}");
        assert_eq!(
            library.borrow().selected_id(),
            Some(&second),
            "the photo is still selected"
        );
        // Until another source shows, the file keeps the folder, to come
        // back to once the share does.
        let keeper = session::Keeper::new(Some(&catalog), &launched);
        keeper.save(&ui.app, &library);
        assert_eq!(saved(), before);
        keeper.save_at_quit(&ui.app, &library);
        assert_eq!(saved(), before);
        library.borrow_mut().shutdown();
    });

    // The folder is gone (this Mac's own disk).
    std::fs::rename(&folder, workspace.join("moved")).expect("move the folder");
    relaunched(|| {
        let (mut ui, library) = launch(&catalog);
        let launched = session::launch(&ui.app, &library, &ui.editor, Some(&catalog));
        ui.render();
        assert_eq!(
            launched,
            Launched::Reopened(Some(
                "The folder photos is gone: showing All Photos".to_owned()
            ))
        );
        assert_eq!(library.borrow().source(), Some(&Source::All));
        library.borrow_mut().shutdown();
    });
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn a_relaunch_does_not_wait_on_a_folder_whose_disk_is_stuck() {
    let workspace = std::fs::canonicalize(workspace("session-stuck-check")).expect("workspace");
    let folder = workspace.join("photos");
    std::fs::create_dir_all(&folder).expect("folder");
    for entry in std::fs::read_dir(three_fixtures()).expect("fixtures") {
        let source = entry.expect("fixture").path();
        let target = folder.join(source.file_name().expect("name"));
        if std::fs::hard_link(&source, &target).is_err() {
            std::fs::copy(&source, &target).expect("copy fixture");
        }
    }
    let catalog = workspace.join("catalog.sqlite3");
    let (mut ui, library) = launch(&catalog);
    library.borrow_mut().open_folder(&folder).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    quit(ui, library, &catalog);

    // At the relaunch the folder is on a disk stuck in the kernel (#308):
    // asking whether it is still there would never return.
    let mounts = crate::ui_check::fake_mounts::fake_mounts();
    mounts.add_disk(&folder, false);
    mounts.hang(&folder);
    relaunched(|| {
        let (mut ui, library) = launch_with(&catalog, mounts.clone());
        let started = Instant::now();
        let launched = session::launch(&ui.app, &library, &ui.editor, Some(&catalog));
        ui.render();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the launch waited {:?}",
            started.elapsed()
        );
        assert_eq!(
            launched,
            Launched::Reopened(Some(
                "The folder photos is on photos, which is not responding: showing All Photos"
                    .to_owned()
            ))
        );
        assert_eq!(library.borrow().source(), Some(&Source::All));
        assert_eq!(mounts.touched(&folder), 1, "asked once");
        library.borrow_mut().shutdown();
    });
    mounts.release();
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn at_launch_show_the_import_sheet_opens_it_instead_and_is_remembered() {
    let workspace = workspace("session-import-check");
    let catalog = workspace.join("catalog.sqlite3");
    let checks = |ui: &mut Harness| {
        let import = ui.app.global::<PreferencesState>().get_launch_import();
        [!import, import]
    };
    let layout_file = || std::fs::read_to_string(catalog.with_extension("preferences"));

    let (mut ui, library) = launch(&catalog);
    library
        .borrow_mut()
        .show_source(Source::All)
        .expect("All Photos");
    browse::show_grid(&ui.app, &library);
    ui.render();
    assert_eq!(checks(&mut ui), [true, false], "reopening is the default");
    ui.editor
        .commands
        .execute("app.at_launch", &json!({"open":"import"}))
        .expect("at launch");
    ui.render();
    assert_eq!(checks(&mut ui), [false, true], "the menu follows");
    assert!(layout_file().expect("kept").contains("launch=import\n"));
    quit(ui, library, &catalog);
    assert!(session::path_for(&catalog).exists(), "a session to skip");

    relaunched(|| {
        let (mut ui, library) = launch(&catalog);
        assert!(ui.app.global::<PreferencesState>().get_launch_import());
        let launched = session::launch(&ui.app, &library, &ui.editor, Some(&catalog));
        ui.render();
        assert_eq!(launched, Launched::Import);
        library.borrow_mut().drain();
        assert_eq!(library.borrow().inspect_import()["sheet"]["open"], true);
        assert!(
            ui.app.global::<LibraryState>().get_active(),
            "over the grid"
        );
        assert_eq!(checks(&mut ui), [false, true]);

        // `app.at_launch` (and so the control channel) sets it back.
        ui.editor
            .commands
            .execute("app.at_launch", &json!({ "open": "reopen" }))
            .expect("at launch");
        ui.render();
        assert_eq!(checks(&mut ui), [true, false]);
        assert!(layout_file().expect("kept").contains("launch=reopen\n"));
        library.borrow_mut().shutdown();
    });
    let _ = std::fs::remove_dir_all(&workspace);
}
