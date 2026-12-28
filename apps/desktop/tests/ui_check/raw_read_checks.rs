//! When Develop and the Loupe read a photo's RAW (#526): Develop on a
//! network drive reads it only after a short pause on the photo, or at
//! once for a zoom; the Loupe reads it only for a zoom or Develop, or after
//! a pause on an edited photo it cannot show with its edits otherwise.

use super::*;
use catalog_sqlite::{Library, PreviewOrigin, VolumeIdentity, VolumeKind, VolumeState};
use library_index::VolumeEvent;
use lysarkiv::develop::{InputHost, install_input};
use lysarkiv::develop::{LOUPE_EDITS_PAUSE, NETWORK_PAUSE};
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
            .whole_photos()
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

/// The tile look of `photo` in the Library.
fn tile_look(library: &RefCell<LibraryController>, photo: &PhotoId) -> Option<&'static str> {
    let library = library.borrow();
    library
        .whole_photos()
        .iter()
        .find(|row| &row.id == photo)
        .and_then(|row| library.tile_look(row).0)
}

/// An edited photo with no saved preview and no developed thumbnail, and an
/// edited version that is not its photo's current one: the Loupe never
/// shows another look as theirs, and reads each after a short pause on it
/// so its edits show, which makes its saved preview too (#526).
#[test]
fn the_loupe_reads_an_edited_photo_without_its_edits_after_a_pause() {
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
    let saved = |photo: &PhotoId| {
        archive
            .stored_preview(photo)
            .expect("catalog")
            .is_some_and(|preview| {
                preview.entry.origin == PreviewOrigin::Developed && !preview.stale
            })
    };

    // The first photo, edited; its tile is still the camera's picture.
    let current = archive.current_version(&ids[0]).expect("version");
    edit_behind_the_library(&catalog, &current);
    assert_eq!(tile_look(&library, &ids[0]), Some("embedded"));
    assert!(!saved(&ids[0]));
    library.borrow_mut().select_id(&ids[0]);
    let opened = Instant::now();
    ui.key('e');
    assert!(lysarkiv::loupe::active(&ui.app));
    pump_for(&ui, &library, Duration::from_millis(20));
    let (source, held, stats) = (
        ui.editor.develop.standin_source(),
        ui.editor.develop.read_held(),
        pool(&ui),
    );
    // The pause began inside the key press: on a slow machine it may be
    // over already, and the read under way.
    if opened.elapsed() < LOUPE_EDITS_PAUSE {
        assert_eq!(source, "thumbnail");
        assert!(ui.editor.develop.edits_missing());
        assert!(held);
        assert_eq!(stats.raw_reads, 0, "{stats:?}");
        assert!(ui.editor.develop.wants_developed_tile());
    }
    // A developed tile is taken only while the pause runs: once it is
    // over the read is due, and a late tile does not stop it.
    std::thread::sleep(LOUPE_EDITS_PAUSE);
    assert!(!ui.editor.develop.wants_developed_tile());
    // After the pause it is read, without a zoom, and its saved preview
    // is made from that read.
    wait(&ui, &library, "the read after the pause", &|| {
        pool(&ui).raw_reads == 1
    });
    assert!(
        opened.elapsed() >= LOUPE_EDITS_PAUSE,
        "{:?}",
        opened.elapsed()
    );
    assert!(lysarkiv::loupe::active(&ui.app));
    pump_develop(&ui, "its first frame");
    wait(&ui, &library, "its saved preview", &|| saved(&ids[0]));
    assert_eq!(pool(&ui).raw_reads, 1, "{:?}", pool(&ui));

    // The second photo gets a version, Warm, which becomes current and is
    // edited, so its tile is developed. Its Original, edited otherwise
    // and no longer current, is opened from the stack.
    ui.key('g');
    library.borrow_mut().select_id(&ids[1]);
    let original = archive.current_version(&ids[1]).expect("version");
    run("library.versions.new", json!({"name": "Warm"}));
    run("view.grid", json!({}));
    let mut warm = develop_settings::Adjustments::default();
    warm.white_balance.mode = develop_settings::WhiteBalanceMode::Custom;
    warm.white_balance.temperature_k = 9000.0;
    let transfer =
        develop_settings::SettingsTransfer::new(warm, [develop_settings::Section::WhiteBalance]);
    library
        .borrow_mut()
        .paste_settings(std::slice::from_ref(&ids[1]), &transfer, "Paste Settings")
        .expect("paste");
    wait(&ui, &library, "Warm's developed tile", &|| {
        tile_look(&library, &ids[1]) == Some("developed")
            && library
                .borrow_mut()
                .thumbnail(&ids[1])
                .is_some_and(|tile| tile.1)
    });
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
    let (reads, opens) = (pool(&ui).raw_reads, pool(&ui).visible_opens);
    let opened = Instant::now();
    ui.key('e');
    assert!(lysarkiv::loupe::active(&ui.app));
    let open = ui.editor.edits.borrow().version().cloned().expect("open");
    assert_eq!(open.id, original);
    assert!(!open.current);
    pump_for(&ui, &library, Duration::from_millis(20));
    // Not Warm's developed tile, and not the camera's preview.
    let source = ui.editor.develop.standin_source();
    assert!(
        !matches!(source, "developed thumbnail" | "embedded preview"),
        "{source}"
    );
    assert!(ui.editor.develop.edits_missing());
    let (held, stats) = (ui.editor.develop.read_held(), pool(&ui));
    if opened.elapsed() < LOUPE_EDITS_PAUSE {
        assert!(held);
        assert_eq!(
            (stats.raw_reads, stats.visible_opens),
            (reads, opens),
            "{stats:?}"
        );
    }
    // Warm's RAW may still be held, which the Original shares: it opens
    // without a new read then.
    wait(
        &ui,
        &library,
        "the Original opened after the pause",
        &|| pool(&ui).visible_opens == opens + 1,
    );
    assert!(lysarkiv::loupe::active(&ui.app));

    // The third photo is edited in the Library, and opened before its
    // developed tile is done. Develop is not pumped and the pause is made
    // long enough for the tile, so no read starts: the tile arrives during
    // the pause, shows the edits, and the Loupe waits for a zoom again.
    ui.key('g');
    let mut edit = develop_settings::Adjustments::default();
    edit.light.exposure_ev = 1.0;
    let transfer =
        develop_settings::SettingsTransfer::new(edit, [develop_settings::Section::Light]);
    library
        .borrow_mut()
        .paste_settings(std::slice::from_ref(&ids[2]), &transfer, "Paste Settings")
        .expect("paste");
    library.borrow_mut().select_id(&ids[2]);
    let (reads, opens) = (pool(&ui).raw_reads, pool(&ui).visible_opens);
    ui.key('e');
    assert!(lysarkiv::loupe::active(&ui.app));
    ui.editor
        .develop
        .hold_read_until(Instant::now() + Duration::from_secs(300));
    if ui.editor.develop.standin_source() != "developed thumbnail" {
        assert!(ui.editor.develop.edits_missing());
        let deadline = Instant::now() + Duration::from_secs(300);
        while ui.editor.develop.standin_source() != "developed thumbnail" {
            assert!(Instant::now() < deadline, "timed out waiting for its tile");
            library.borrow_mut().drain();
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    assert!(!ui.editor.develop.edits_missing());
    pump_for(&ui, &library, Duration::from_millis(600));
    assert!(ui.editor.develop.read_held());
    let stats = pool(&ui);
    assert_eq!(
        (stats.raw_reads, stats.visible_opens),
        (reads, opens),
        "{stats:?}"
    );

    ui.editor.develop.shutdown();
    library.borrow_mut().shutdown();
    drop((library, ui, archive));
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The compare candidate follows the same rule (#526): an edited
/// candidate without a saved preview or a developed tile shows its own
/// tile, never its camera's preview, until its frame.
#[test]
fn an_edited_compare_candidate_never_shows_its_camera_preview() {
    require_raw_fixtures!(@three);
    let workspace =
        std::env::temp_dir().join(format!("desktop-compare-edited-{}", std::process::id()));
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
    let current = Library::open(&catalog)
        .expect("catalog")
        .current_version(&ids[1])
        .expect("version");
    edit_behind_the_library(&catalog, &current);
    assert_eq!(tile_look(&library, &ids[1]), Some("embedded"));

    // The first two compared: the second, edited, is the candidate.
    ui.press_key(Key::Home);
    ui.shortcut(&[Key::Shift], Key::RightArrow.into());
    ui.key('c');
    let compare = ui.app.global::<CompareState>();
    assert!(compare.get_active());
    assert_eq!(ui.editor.candidate(), Some(ids[1].clone()));
    wait(&ui, &library, "the candidate's frame", &|| {
        compare.get_candidate_ready()
    });
    let size = compare.get_candidate_standin().size();
    assert!(
        size.width.max(size.height) <= library_index::THUMBNAIL_LONG_EDGE,
        "the candidate's stand-in was its camera preview: {size:?}"
    );

    ui.editor.develop.shutdown();
    library.borrow_mut().shutdown();
    drop((library, ui));
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Render Previews for This Folder with the folder's last photo open in
/// the Loupe (#526): the Loupe holds its read, so the job doesn't wait for
/// one and reads the file itself; the Loupe still reads nothing.
#[test]
fn render_previews_for_this_folder_finishes_with_the_loupe_open() {
    require_raw_fixtures!(@three);
    let workspace =
        std::env::temp_dir().join(format!("desktop-render-loupe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let Some(Setup { ui, library, .. }) = setup(&workspace) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    // The job makes the photos in path order: the last one comes last.
    let last = library
        .borrow()
        .photos()
        .iter()
        .max_by(|a, b| a.path.cmp(&b.path))
        .map(|photo| photo.id.clone())
        .expect("photos");
    library.borrow_mut().select_id(&last);
    ui.key('e');
    assert!(lysarkiv::loupe::active(&ui.app));
    pump_for(&ui, &library, Duration::from_millis(300));
    assert!(ui.editor.develop.read_held());

    ui.editor
        .commands
        .execute("library.previews.render_folder", &serde_json::Value::Null)
        .expect("render");
    wait(&ui, &library, "the folder's previews", &|| {
        library.borrow().folder_render_report(&ui.app)["state"] == "finished"
    });
    let report = library.borrow().folder_render_report(&ui.app);
    assert_eq!(
        (report["made"].as_u64(), report["failed"].as_u64()),
        (Some(3), Some(0)),
        "{report}"
    );
    assert_eq!(
        report["develop_waits"], 0,
        "never waited on the Loupe: {report}"
    );
    assert!(ui.editor.develop.read_held());
    assert_eq!(pool(&ui).raw_reads, 0, "the Loupe read nothing");

    ui.editor.develop.shutdown();
    library.borrow_mut().shutdown();
    drop((library, ui));
    let _ = std::fs::remove_dir_all(&workspace);
}
