//! Reopening where the last session left off (#315): a relaunch comes back
//! to the view, source, filter and photo; a source whose volume went
//! offline, or a folder that is gone, gives way to All Photos with a note;
//! Settings › At Launch: Show the import screen opens the sheet instead.
//! Each relaunch runs on a thread of its own: Slint's platform is set once
//! per thread.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use catalog_sqlite::{Flag, PhotoId, VolumeKind, VolumeState};
use library_index::VolumeEvent;
use serde_json::{Value, json};
use slint::ComponentHandle;
use slint::winit_030::{
    EventResult,
    winit::{
        dpi::{PhysicalPosition, PhysicalSize},
        event::WindowEvent,
    },
};

use super::{Harness, three_fixtures, wait_for_grid};
use crate::library::{self, LibraryController, Source};
use crate::session::{self, Launched};
use crate::{
    Appearance, CompareState, DevelopInput, LibraryState, PreferencesState, browse, layout, motion,
    window_session,
};

#[test]
fn tracking_the_window_frame_still_syncs_reduce_motion_on_focus() {
    let scratch = workspace("motion-focus");
    let ui = Harness::start(&scratch.join("catalog.sqlite3"));
    motion::pin_appearance(false);
    let appearance = ui.app.global::<Appearance>();
    let reduced = motion::reduced();
    appearance.set_reduce_motion(!reduced);

    let captures = Rc::new(Cell::new(0));
    let track = Rc::clone(&captures);
    let handle = window_session::event_handler(&ui.app, move |_| track.set(track.get() + 1));
    for event in [
        WindowEvent::Moved(PhysicalPosition::new(10, 20)),
        WindowEvent::Resized(PhysicalSize::new(1000, 700)),
        WindowEvent::Focused(false),
    ] {
        assert!(matches!(handle(&event), EventResult::Propagate));
    }
    assert_eq!(captures.get(), 2);
    assert_eq!(appearance.get_reduce_motion(), !reduced);

    assert!(matches!(
        handle(&WindowEvent::Focused(true)),
        EventResult::Propagate
    ));
    assert_eq!(appearance.get_reduce_motion(), reduced);
    assert_eq!(captures.get(), 2);
    drop(ui);
    std::fs::remove_dir_all(scratch).expect("clean motion workspace");
}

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
    let library = super::test_library_with_mounts(&ui, Some(paths), mounts);
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    (ui, library)
}

/// Quits: keeps the session as `run_window` does after the event loop.
fn quit(ui: Harness, library: Rc<RefCell<LibraryController>>, catalog: &Path) {
    session::Keeper::new(Some(catalog), &Launched::Nothing)
        .save_at_quit(&ui.app, &library, &ui.editor);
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

fn open_three(
    ui: &mut Harness,
    library: &RefCell<LibraryController>,
    folder: &Path,
) -> Vec<PhotoId> {
    library.borrow_mut().open_folder(folder).expect("open");
    browse::show_grid(&ui.app, library);
    wait_for_grid(ui, library, 3);
    library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.id.clone())
        .collect()
}

#[test]
fn a_relaunch_compares_the_same_versions_and_keeps_the_survivor_if_one_is_deleted() {
    require_raw_fixtures!(@three);
    let workspace = workspace("session-compare");
    let catalog = workspace.join("catalog.sqlite3");
    let (mut ui, library) = launch(&catalog);
    let photo = open_three(&mut ui, &library, &three_fixtures()).remove(0);
    library.borrow_mut().select_id(&photo);
    for name in ["Warm", "Mono"] {
        ui.editor
            .commands
            .execute("library.versions.new", &json!({"name": name}))
            .expect("version");
    }
    let versions = catalog_sqlite::Library::open(&catalog)
        .unwrap()
        .versions(&photo)
        .unwrap();
    let original = versions[0].id.clone();
    let warm = versions[1].id.clone();
    browse::show_grid(&ui.app, &library);
    ui.key('s');
    library.borrow_mut().select_looks(&[
        (photo.clone(), original.clone()),
        (photo.clone(), warm.clone()),
    ]);
    ui.key('c');
    assert_eq!(layout::View::of(&ui.app), layout::View::Compare);
    quit(ui, library, &catalog);

    relaunched(|| {
        let (ui, library) = launch(&catalog);
        assert_eq!(
            session::launch(&ui.app, &library, &ui.editor, Some(&catalog)),
            Launched::Reopened(None)
        );
        assert_eq!(layout::View::of(&ui.app), layout::View::Compare);
        assert_eq!(ui.editor.edits.borrow().version().unwrap().id, original);
        assert!(
            ui.app
                .global::<CompareState>()
                .get_candidate_name()
                .ends_with(" (Warm)")
        );
        ui.press_key(slint::platform::Key::Escape);
        assert_eq!(
            library.borrow().selected_open_versions(),
            [original.clone(), warm.clone()]
        );
        ui.key('c');
        quit(ui, library, &catalog);
    });
    catalog_sqlite::Library::open(&catalog)
        .unwrap()
        .delete_version(&warm)
        .unwrap();
    relaunched(|| {
        let (ui, library) = launch(&catalog);
        session::launch(&ui.app, &library, &ui.editor, Some(&catalog));
        assert_eq!(layout::View::of(&ui.app), layout::View::Library);
        assert_eq!(
            library.borrow().selected_version().unwrap().unwrap().id,
            original
        );
        library.borrow_mut().shutdown();
    });
    std::fs::remove_dir_all(&workspace).unwrap();
}

#[test]
fn a_relaunch_leaves_compare_when_the_saved_filter_hides_the_candidate() {
    require_raw_fixtures!(@three);
    let workspace = workspace("session-filtered-compare");
    let catalog = workspace.join("catalog.sqlite3");
    let (mut ui, library) = launch(&catalog);
    let ids = open_three(&mut ui, &library, &three_fixtures());
    library.borrow_mut().select_id(&ids[0]);
    ui.key('p');
    library.borrow_mut().select_ids(&ids[..2], &ids[0]);
    ui.key('c');
    assert_eq!(layout::View::of(&ui.app), layout::View::Compare);
    assert_eq!(ui.editor.candidate(), Some(ids[1].clone()));
    quit(ui, library, &catalog);

    let path = session::path_for(&catalog);
    let mut data: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    data["grid"]["filter"]["flags"] = json!(["pick"]);
    std::fs::write(path, serde_json::to_vec(&data).unwrap()).unwrap();
    relaunched(|| {
        let (ui, library) = launch(&catalog);
        session::launch(&ui.app, &library, &ui.editor, Some(&catalog));
        assert_eq!(layout::View::of(&ui.app), layout::View::Library);
        assert_eq!(library.borrow().selection_ids(), [ids[0].clone()]);
        library.borrow_mut().shutdown();
    });
    std::fs::remove_dir_all(&workspace).unwrap();
}

#[test]
fn a_relaunch_surveys_the_same_photos_and_preserves_the_others_if_one_is_gone() {
    require_raw_fixtures!(@three);
    let workspace = workspace("session-survey");
    let catalog = workspace.join("catalog.sqlite3");
    let folder = workspace.join("photos");
    std::fs::create_dir(&folder).unwrap();
    for fixture in std::fs::read_dir(three_fixtures()).unwrap() {
        let fixture = fixture.unwrap();
        super::place_fixture(&fixture.path(), &folder.join(fixture.file_name())).unwrap();
    }
    let (mut ui, library) = launch(&catalog);
    let ids = open_three(&mut ui, &library, &folder);
    let missing = library.borrow().photo(&ids[1]).unwrap().path.clone();
    library.borrow_mut().select_ids(&ids, &ids[0]);
    crate::survey::start(&ui.app, &library).unwrap();
    library.borrow_mut().survey_activate(1).unwrap();
    quit(ui, library, &catalog);

    relaunched(|| {
        let (ui, library) = launch(&catalog);
        session::launch(&ui.app, &library, &ui.editor, Some(&catalog));
        assert!(crate::survey::active(&ui.app));
        assert_eq!(library.borrow().survey_photos(), ids);
        assert_eq!(library.borrow().survey_active(), Some(ids[1].clone()));
        quit(ui, library, &catalog);
    });
    std::fs::remove_file(missing).unwrap();
    relaunched(|| {
        let (ui, library) = launch(&catalog);
        session::launch(&ui.app, &library, &ui.editor, Some(&catalog));
        assert_eq!(layout::View::of(&ui.app), layout::View::Library);
        assert_eq!(
            library.borrow().selection_ids(),
            [ids[0].clone(), ids[2].clone()]
        );
        library.borrow_mut().shutdown();
    });
    std::fs::remove_dir_all(&workspace).unwrap();
}

#[test]
fn a_relaunch_restores_develop_zoom_only_for_the_same_photo_and_shape() {
    require_raw_fixtures!(@three);
    check_zoom_relaunch("develop", 'd');
}

#[test]
fn a_relaunch_restores_loupe_zoom_only_for_the_same_photo_and_shape() {
    require_raw_fixtures!(@three);
    check_zoom_relaunch("loupe", 'e');
}

fn check_zoom_relaunch(mode: &'static str, key: char) {
    use crate::develop::{TestPhoto, install_input};
    use develop_pyramid::Orientation;

    let photo = TestPhoto {
        stored: (5000, 3500),
        orientation: Orientation::NORMAL,
        default_crop: None,
        lens: None,
        dynamic_range: None,
        chromatic: false,
    };
    {
        let workspace = workspace(mode);
        let catalog = workspace.join("catalog.sqlite3");
        let (mut ui, library) = launch(&catalog);
        let ids = open_three(&mut ui, &library, &three_fixtures());
        library.borrow_mut().select_id(&ids[0]);
        ui.key(key);
        ui.render();
        install_input(&ui.app, ui.editor.develop.clone());
        ui.editor.develop.set_test_photo(photo);
        let input = ui.app.global::<DevelopInput>();
        input.invoke_preset("half".into());
        input.invoke_scroll(100.0, 100.0, 120.0, -80.0, false);
        let saved = ui.editor.develop.view_state().unwrap();
        assert_eq!(saved.zoom(), 0.5);
        assert_ne!(saved.center(), (2500.0, 1750.0));
        quit(ui, library, &catalog);

        for (changed_photo, stored) in [
            (false, photo.stored),
            (false, (3500, 5000)),
            (true, photo.stored),
        ] {
            if changed_photo {
                let path = session::path_for(&catalog);
                let mut data: Value =
                    serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                let other = catalog_sqlite::Library::open(&catalog)
                    .unwrap()
                    .photo(&ids[1])
                    .unwrap()
                    .unwrap();
                data["grid"]["current"] = json!({"id":ids[1].as_str(), "path":other.path});
                data["grid"]["selection"] = json!([ids[1].as_str()]);
                std::fs::write(path, serde_json::to_vec(&data).unwrap()).unwrap();
            }
            relaunched(|| {
                let (mut ui, library) = launch(&catalog);
                session::launch(&ui.app, &library, &ui.editor, Some(&catalog));
                ui.render();
                assert_eq!(crate::loupe::active(&ui.app), mode == "loupe");
                ui.editor
                    .develop
                    .set_test_photo(TestPhoto { stored, ..photo });
                let view = ui.editor.develop.view_state().unwrap();
                if changed_photo || stored != photo.stored {
                    assert!(view.is_fit(), "a different photo or shape opens at Fit");
                } else {
                    assert_eq!(view.zoom(), saved.zoom());
                    assert_eq!(view.center(), saved.center());
                }
                library.borrow_mut().shutdown();
            });
        }
        std::fs::remove_dir_all(&workspace).unwrap();
    }
}

#[test]
fn a_zoom_animation_does_not_replace_the_unzoomed_frame() {
    use crate::window_session::{Frame, SETTLED, Settle, State};
    let state = |width, zoomed| State {
        normal: Frame {
            x: 100.0,
            y: 100.0,
            width,
            height: 700.0,
        },
        screen: 1,
        zoomed,
        full_screen: false,
    };
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut settle = Settle::default();
    // Frames that AppKit doesn't yet call zoomed, each held briefly.
    for (ms, width) in [(0, 1100.0), (16, 1600.0), (32, 2400.0)] {
        assert_eq!(settle.offer(state(width, false), at(ms), false), None);
    }
    let zoomed = state(1040.0, true);
    assert_eq!(settle.offer(zoomed, at(48), false), None);
    assert_eq!(settle.offer(zoomed, at(48) + SETTLED, false), Some(zoomed));
}

#[test]
fn a_quit_keeps_a_fresh_resize_but_not_a_zoom_in_progress() {
    use crate::window_session::{Frame, SETTLED, Settle, State};
    let state = |width, zoomed| State {
        normal: Frame {
            x: 100.0,
            y: 100.0,
            width,
            height: 700.0,
        },
        screen: 1,
        zoomed,
        full_screen: false,
    };
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let regular = state(1040.0, false);

    // Quit mid-zoom: AppKit doesn't call the window zoomed yet.
    let mut settle = Settle::default();
    let midway = state(1800.0, false);
    assert_eq!(settle.offer(midway, at(16), false), None);
    assert_eq!(settle.last(midway, false, Some(regular), at(32)), regular);

    // Quit mid-unzoom: the flag changes, the frame stays the saved one.
    let mut settle = Settle::default();
    let zoomed = state(1040.0, true);
    assert_eq!(settle.offer(midway, at(16), false), None);
    assert_eq!(settle.last(midway, false, Some(zoomed), at(32)), regular);

    // Quit within 0.5 s of a resize: kept, though the drag has ended.
    let mut settle = Settle::default();
    let resized = state(1200.0, false);
    assert_eq!(settle.offer(resized, at(16), true), None);
    assert_eq!(settle.last(resized, false, Some(regular), at(32)), resized);
    // And during it.
    assert_eq!(
        Settle::default().last(resized, true, Some(regular), at(32)),
        resized
    );

    // A move without the mouse (keyboard tiling, a display unplugged)
    // that has held 0.5 s, then a quit before the timer keeps it.
    let mut settle = Settle::default();
    let resized_away = State {
        screen: 2,
        ..resized
    };
    assert_eq!(settle.offer(resized_away, at(16), false), None);
    assert_eq!(
        settle.last(resized_away, false, Some(regular), at(16) + SETTLED),
        resized_away
    );
    // A move at once is kept too: a zoom always changes the size.
    let moved = State {
        normal: Frame {
            x: 400.0,
            ..regular.normal
        },
        screen: 2,
        ..regular
    };
    assert_eq!(settle.offer(moved, at(1000), false), None);
    assert_eq!(settle.last(moved, false, Some(regular), at(1016)), moved);
}

#[test]
fn window_state_round_trips_and_falls_back_on_the_primary_screen() {
    use crate::window_session::{self, Frame, State};
    use develop_settings::files::Flush;
    let workspace = workspace("window-session");
    let path = workspace.join("preferences.window");
    let rect = |x, y, width, height| Frame {
        x,
        y,
        width,
        height,
    };
    let primary = (7, rect(0.0, 0.0, 1600.0, 1000.0));
    let extra = (8, rect(-1600.0, 0.0, 1600.0, 1000.0));
    let screens = [primary, extra];
    assert_eq!(State::read(&path).unwrap(), None);
    let fallback = rect(80.0, 50.0, 1440.0, 900.0);
    assert_eq!(
        window_session::initial(None, &screens).unwrap().normal,
        fallback
    );
    let saved = State {
        normal: rect(-1500.0, 70.0, 1000.0, 640.0),
        screen: 8,
        zoomed: true,
        full_screen: true,
    };
    saved.write(&path, Flush::Durable).unwrap();
    let read = State::read(&path).unwrap();
    assert_eq!(read, Some(saved));
    assert_eq!(window_session::initial(read, &screens), read);
    assert_eq!(
        window_session::initial(read, &[primary]).unwrap().normal,
        fallback
    );
    for normal in [
        rect(-600.0, 100.0, 1000.0, 640.0),
        rect(-1500.0, 70.0, 899.0, 640.0),
    ] {
        assert_eq!(
            window_session::initial(Some(State { normal, ..saved }), &screens),
            Some(State {
                normal: fallback,
                screen: 7,
                ..saved
            })
        );
    }
    assert!(
        !window_session::enabled(false),
        "headless tests ignore user geometry"
    );
    assert!(
        !window_session::enabled(true),
        "control ignores user geometry"
    );
    std::fs::remove_dir_all(workspace).unwrap();
}

#[test]
fn a_relaunch_reopens_develop_on_the_photo_in_the_filtered_collection() {
    require_raw_fixtures!(@three);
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
    require_raw_fixtures!(@three);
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
        keeper.save(&ui.app, &library, &ui.editor);
        assert_eq!(saved(), before);
        keeper.save_at_quit(&ui.app, &library, &ui.editor);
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
    require_raw_fixtures!(@three);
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
