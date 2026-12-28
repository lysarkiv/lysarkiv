//! When Develop and the Loupe read a photo's RAW (#526): Develop on a
//! network drive reads it only after a short pause on the photo, or at
//! once for a zoom; the Loupe never reads it early, edited or not, until a
//! zoom or Develop needs it.

use super::*;
use catalog_sqlite::{Library, VolumeIdentity, VolumeKind, VolumeState};
use library_index::VolumeEvent;
use lysarkiv::develop::NETWORK_PAUSE;
use lysarkiv::develop::{InputHost, install_input};
use serde_json::json;

struct Setup {
    ui: Harness,
    library: Rc<RefCell<LibraryController>>,
    ids: Vec<PhotoId>,
    catalog: PathBuf,
}

fn setup(workspace: &Path) -> Option<Setup> {
    let compositor = headless_compositor()?;
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog);
    ui.editor.develop.start_on(compositor);
    install_input(&ui.app, Rc::clone(&ui.editor.develop) as Rc<dyn InputHost>);
    let library = test_library(
        &ui,
        library::LibraryPaths {
            catalog: catalog.clone(),
            cache_dir: workspace.join("cache"),
        },
    );
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library
        .borrow_mut()
        .open_folder(&three_fixtures())
        .expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let ids = grid_ids(&library);
    Some(Setup {
        ui,
        library,
        ids,
        catalog,
    })
}

fn pool(ui: &Harness) -> preview_service::develop::PoolStats {
    ui.editor.develop.render_report().pool.expect("pool")
}

/// Pumps Develop and the Library for `time`.
fn pump_for(ui: &Harness, library: &RefCell<LibraryController>, time: Duration) {
    let until = Instant::now() + time;
    while Instant::now() < until {
        ui.editor.develop.pump();
        library.borrow_mut().drain();
        slint::platform::update_timers_and_animations();
        assert_eq!(*ui.editor.fatal_error.borrow(), None);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn wait(ui: &Harness, library: &RefCell<LibraryController>, what: &str, done: &dyn Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(300);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        pump_for(ui, library, Duration::from_millis(5));
    }
}

/// Develop on a network drive: stepping through photos reads none of them,
/// a zoom reads the photo at once, and a photo stayed on is read after the
/// pause. Neighbours are prefetched only once the photo shown is read.
#[test]
fn develop_on_a_network_drive_reads_after_a_pause_or_a_zoom() {
    require_raw_fixtures!(@three);
    let workspace =
        std::env::temp_dir().join(format!("desktop-network-read-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let Some(Setup {
        ui,
        library,
        ids,
        catalog,
    }) = setup(&workspace)
    else {
        eprintln!("no GPU adapter; skipping");
        return;
    };

    // The fixtures' volume is a share, as the monitor would report it.
    let volume = library
        .borrow()
        .folder()
        .and_then(|(_, volume)| volume)
        .expect("volume");
    Library::open(&catalog)
        .expect("catalog")
        .bind_volume(
            volume,
            &VolumeIdentity {
                kind: Some(VolumeKind::Network),
                share_url: Some("smb://lysarkiv526/photos".to_owned()),
                ..VolumeIdentity::default()
            },
        )
        .expect("a share");
    let mut volumes = library.borrow().volume_statuses().to_vec();
    for status in &mut volumes {
        if status.volume.id == volume {
            status.volume.kind = VolumeKind::Network;
            status.volume.state = VolumeState::Online;
        }
    }
    library
        .borrow_mut()
        .inject_volume_events(vec![VolumeEvent::Volumes {
            volumes,
            came_online: Vec::new(),
            went_offline: Vec::new(),
        }]);
    library.borrow_mut().drain();
    assert!(
        library
            .borrow()
            .sequence()
            .entries()
            .iter()
            .all(|entry| entry.network)
    );

    // Stepping through all three: none is read.
    library.borrow_mut().select_id(&ids[0]);
    ui.key('d');
    pump_for(&ui, &library, Duration::from_millis(20));
    assert!(ui.editor.develop.read_held(), "{:?}", pool(&ui));
    for _ in 0..2 {
        ui.press_key(Key::RightArrow);
        pump_for(&ui, &library, Duration::from_millis(20));
        assert!(ui.editor.develop.read_held());
    }
    let last = library
        .borrow()
        .photos()
        .iter()
        .find(|photo| photo.id == ids[2])
        .map(|photo| photo.path.clone());
    assert_eq!(ui.editor.develop.path(), last);
    let stats = pool(&ui);
    assert_eq!((stats.raw_reads, stats.visible_opens), (0, 0), "{stats:?}");
    assert_eq!(stats.prefetch_opens, 0, "{stats:?}");

    // A zoom reads it at once.
    ui.app.global::<DevelopInput>().invoke_toggle_zoom();
    assert!(!ui.editor.develop.read_held());
    ui.editor.develop.pump();
    assert_eq!(pool(&ui).visible_opens, 1, "{:?}", pool(&ui));

    // Stayed on, the next photo is read once the pause is over.
    let stepped = Instant::now();
    ui.press_key(Key::LeftArrow);
    pump_for(&ui, &library, Duration::from_millis(20));
    assert!(ui.editor.develop.read_held());
    wait(&ui, &library, "the read after the pause", &|| {
        pool(&ui).visible_opens == 2
    });
    assert!(
        stepped.elapsed() >= NETWORK_PAUSE,
        "{:?}",
        stepped.elapsed()
    );

    ui.editor.develop.shutdown();
    library.borrow_mut().shutdown();
    drop((library, ui));
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The Loupe reads no RAW and prefetches no neighbour, however long a
/// photo shows, an edited one without a saved preview included; a zoom
/// reads it, and so does Develop when it takes over the photo.
#[test]
fn the_loupe_reads_no_raw_until_a_zoom() {
    require_raw_fixtures!(@three);
    let workspace = std::env::temp_dir().join(format!("desktop-loupe-read-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let Some(Setup {
        ui, library, ids, ..
    }) = setup(&workspace)
    else {
        eprintln!("no GPU adapter; skipping");
        return;
    };

    // The third photo is edited, and has no saved preview yet: only its
    // developed thumbnail shows it as it is.
    let mut edit = develop_settings::Adjustments::default();
    edit.light.exposure_ev = 1.0;
    let transfer =
        develop_settings::SettingsTransfer::new(edit, [develop_settings::Section::Light]);
    library
        .borrow_mut()
        .paste_settings(std::slice::from_ref(&ids[2]), &transfer, "Paste Settings")
        .expect("paste");
    wait(&ui, &library, "its developed thumbnail", &|| {
        let library = library.borrow();
        library
            .photos()
            .iter()
            .find(|photo| photo.id == ids[2])
            .is_some_and(|photo| library.tile_look(photo) == (Some("developed"), true))
    });

    // The Loupe on each: no RAW is read, not even for the edited photo
    // without a saved preview, however long it stays.
    library.borrow_mut().select_id(&ids[2]);
    ui.key('e');
    assert!(lysarkiv::loupe::active(&ui.app));
    pump_for(&ui, &library, Duration::from_millis(1000));
    assert_eq!(ui.editor.develop.standin_source(), "developed thumbnail");
    assert!(ui.editor.develop.read_held());
    assert_eq!(pool(&ui).raw_reads, 0, "{:?}", pool(&ui));
    ui.press_key(Key::LeftArrow);
    pump_for(&ui, &library, Duration::from_millis(600));
    assert!(ui.editor.develop.read_held());
    ui.press_key(Key::LeftArrow);
    pump_for(&ui, &library, Duration::from_millis(600));
    assert!(ui.editor.develop.read_held());
    let stats = pool(&ui);
    assert_eq!(stats.raw_reads, 0, "{stats:?}");
    assert_eq!(stats.prefetch_opens, 0, "{stats:?}");

    // A zoom reads it; still no neighbour.
    ui.app.global::<DevelopInput>().invoke_toggle_zoom();
    pump_develop(&ui, "the zoomed photo");
    pump_for(&ui, &library, Duration::from_millis(300));
    let stats = pool(&ui);
    assert_eq!(
        (stats.visible_opens, stats.prefetch_opens),
        (1, 0),
        "{stats:?}"
    );

    // Back to the other one: held again, until Develop takes it over.
    ui.press_key(Key::RightArrow);
    pump_for(&ui, &library, Duration::from_millis(300));
    assert!(ui.editor.develop.read_held());
    assert_eq!(pool(&ui).visible_opens, 1);
    ui.key('d');
    assert!(!lysarkiv::loupe::active(&ui.app));
    ui.editor.develop.pump();
    assert!(!ui.editor.develop.read_held());
    pump_develop(&ui, "Develop takes it over");
    assert_eq!(pool(&ui).visible_opens, 2);

    ui.editor.develop.shutdown();
    library.borrow_mut().shutdown();
    drop((library, ui));
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Saves +1 EV to `version` straight to the catalog, behind the Library's
/// back: it has no developed thumbnail and no saved preview of it.
fn edit_behind_the_library(catalog: &Path, version: &catalog_sqlite::VersionId) {
    let mut edits = catalog_sqlite::EditCatalog::open(catalog).expect("edits");
    let mut document = edits.load_version(version).expect("document");
    let exposure = develop_settings::control(ControlId::EXPOSURE.as_str()).expect("exposure");
    document.preview(exposure, 1.0).expect("preview");
    assert!(document.commit_control(exposure));
    edits.save_version(version, &document).expect("save");
}

/// An edited photo with no saved preview and no developed thumbnail, and an
/// edited version that is not its photo's current one: the Loupe never
/// shows them unedited from the camera's preview, and reads neither (#526).
#[test]
fn the_loupe_never_shows_an_edited_photo_unedited() {
    require_raw_fixtures!(@three);
    let workspace =
        std::env::temp_dir().join(format!("desktop-loupe-edited-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let Some(Setup {
        ui,
        library,
        ids,
        catalog,
    }) = setup(&workspace)
    else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let archive = Library::open(&catalog).expect("catalog");
    let editor = Rc::clone(&ui.editor);
    let run = |command, params| editor.commands.execute(command, &params).expect(command);

    // The first photo, edited.
    let current = archive.current_version(&ids[0]).expect("version");
    edit_behind_the_library(&catalog, &current);
    let look = {
        let library = library.borrow();
        library
            .photos()
            .iter()
            .find(|photo| photo.id == ids[0])
            .and_then(|photo| library.tile_look(photo).0)
    };
    assert_eq!(look, Some("embedded"), "no developed thumbnail");
    library.borrow_mut().select_id(&ids[0]);
    ui.key('e');
    assert!(lysarkiv::loupe::active(&ui.app));
    assert_eq!(ui.editor.develop.standin_source(), "thumbnail");
    pump_for(&ui, &library, Duration::from_millis(600));
    assert_eq!(ui.editor.develop.standin_source(), "thumbnail");
    assert!(ui.editor.develop.read_held());
    assert_eq!(pool(&ui).raw_reads, 0, "{:?}", pool(&ui));

    // The second photo gets a version, Warm, which becomes current; its
    // Original, no longer current, is edited and opened from the stack.
    ui.key('g');
    library.borrow_mut().select_id(&ids[1]);
    let original = archive.current_version(&ids[1]).expect("version");
    run("library.versions.new", json!({"name": "Warm"}));
    run("view.grid", json!({}));
    edit_behind_the_library(&catalog, &original);
    run("library.stack.toggle", json!({}));
    let cell = library
        .borrow()
        .sequence()
        .entries()
        .iter()
        .position(|entry| entry.version.as_ref() == Some(&original))
        .expect("the Original's cell");
    run("library.select", json!({ "index": cell }));
    ui.key('e');
    assert!(lysarkiv::loupe::active(&ui.app));
    let open = ui.editor.edits.borrow().version().cloned().expect("open");
    assert_eq!(open.id, original);
    assert!(!open.current);
    pump_for(&ui, &library, Duration::from_millis(600));
    assert_ne!(ui.editor.develop.standin_source(), "embedded preview");
    assert!(ui.editor.develop.read_held());
    assert_eq!(pool(&ui).raw_reads, 0, "{:?}", pool(&ui));

    ui.editor.develop.shutdown();
    library.borrow_mut().shutdown();
    drop((library, ui, archive));
    let _ = std::fs::remove_dir_all(&workspace);
}
