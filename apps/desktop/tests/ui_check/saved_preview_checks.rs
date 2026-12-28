//! The saved preview of a photo on this Mac (#526): Develop's read of the
//! RAW makes it with the photo's look, an edit marks it stale and it is
//! made again after the edits stop, and Develop shows it at once when the
//! photo is opened again.

use super::*;
use catalog_sqlite::{Library, PreviewOrigin, StoredPreview};

#[test]
fn develop_makes_and_shows_the_saved_preview_of_the_photo_it_reads() {
    require_raw_fixtures!(@three);
    let Some(compositor) = headless_compositor() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let workspace =
        std::env::temp_dir().join(format!("desktop-saved-preview-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog_path = workspace.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog_path);
    ui.editor.develop.start_on(compositor);
    let library = test_library(
        &ui,
        library::LibraryPaths {
            catalog: catalog_path.clone(),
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
    let photo = grid_ids(&library).remove(1);
    let path = library
        .borrow()
        .photos()
        .iter()
        .find(|row| row.id == photo)
        .map(|row| row.path.clone())
        .expect("path");
    let catalog = Library::open(&catalog_path).expect("catalog");
    let stored = || catalog.stored_preview(&photo).expect("catalog");
    let pool = |ui: &Harness| ui.editor.develop.render_report().pool.expect("pool");

    // Pumps Develop and the Library until `done`.
    let wait = |ui: &Harness, what: &str, done: &dyn Fn(&Harness) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(300);
        while !done(ui) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            ui.editor.develop.pump();
            library.borrow_mut().drain();
            slint::platform::update_timers_and_animations();
            assert_eq!(*ui.editor.fatal_error.borrow(), None, "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let developed = |preview: &Option<StoredPreview>| {
        preview.as_ref().is_some_and(|preview| {
            preview.entry.origin == PreviewOrigin::Developed && !preview.stale
        })
    };

    // Opening it in Develop makes its saved preview from that read, with
    // its look and at the screen's size (2048 px without a screen).
    library.borrow_mut().select_id(&photo);
    ui.key('d');
    pump_develop(&ui, "open the photo");
    wait(&ui, "the developed preview", &|_| developed(&stored()));
    let first = stored().expect("stored");
    assert_eq!(first.entry.width.max(first.entry.height), 2048, "{first:?}");

    // An edit marks it stale; after the edits stop it is made again with
    // the new look.
    let exposure = ControlId::EXPOSURE.as_str();
    ui.app.invoke_control_changed(exposure.into(), 1.0);
    ui.app.invoke_control_released(exposure.into());
    wait(&ui, "the stale mark", &|_| {
        stored().is_some_and(|preview| preview.stale)
    });
    wait(&ui, "the preview made again", &|_| developed(&stored()));
    let again = stored().expect("stored");
    assert_ne!(again.entry.edit_revision, first.entry.edit_revision);

    // Stepping away and back shows the saved preview at once, not the
    // camera's preview.
    ui.press_key(Key::RightArrow);
    pump_develop(&ui, "the next photo");
    wait(&ui, "the saved preview loaded", &|ui| {
        ui.editor.develop.has_saved_standin(&path)
    });
    let reads = pool(&ui).raw_reads;
    ui.press_key(Key::LeftArrow);
    assert_eq!(
        ui.editor.develop.standin_source(),
        "saved developed preview"
    );
    pump_develop(&ui, "back to the photo");
    assert_eq!(pool(&ui).raw_reads, reads, "its read was kept (#529)");

    ui.editor.develop.shutdown();
    library.borrow_mut().shutdown();
    drop((library, ui, catalog));
    let _ = std::fs::remove_dir_all(&workspace);
}
