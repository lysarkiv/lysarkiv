use super::*;
use catalog_sqlite::{CollectionKind, EditCatalog, Library, PreviewOrigin};
use library_index::{OfflineConfig, OfflinePreviews, ThumbnailStore, WantedPreview};
use preview_service::standin::{StandinOrigin, StandinStore};
use serde_json::json;

#[test]
fn versions_open_compare_export_and_undo_delete_by_id() {
    require_raw_fixtures!(@three);
    let workspace = std::env::temp_dir().join(format!("desktop-versions-{}", std::process::id()));
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog_path = workspace.join("catalog.sqlite3");
    let cache_dir = workspace.join("cache");
    let mut ui = Harness::start(&catalog_path);
    let library = test_library(
        &ui,
        library::LibraryPaths {
            catalog: catalog_path.clone(),
            cache_dir: cache_dir.clone(),
        },
    );
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library
        .borrow_mut()
        .open_folder(&three_fixtures())
        .expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let photo = grid_ids(&library).remove(0);
    library.borrow_mut().select_id(&photo);
    let mut catalog = Library::open(&catalog_path).expect("catalog");
    let original = catalog.current_version(&photo).expect("original");
    let row = catalog.photo(&photo).expect("photo").expect("present");

    ui.render();
    assert!(ui.editor.commands.is_enabled("library.versions.new"));
    ui.shortcut(&[Key::Control], '\'');
    let copy = catalog.current_version(&photo).expect("copy");
    assert_ne!(copy, original);
    assert_eq!(ui.app.get_version_name(), "Version 2");
    let app = ui.app.clone_strong();
    let editor = Rc::clone(&ui.editor);
    let run = |command, params| editor.commands.execute(command, &params).expect(command);
    run("library.versions.rename", json!({"name": "Bright"}));
    app.invoke_control_changed(ControlId::EXPOSURE.as_str().into(), 1.5);
    app.invoke_control_released(ControlId::EXPOSURE.as_str().into());
    assert_eq!(ui.exposure(), 1.5);
    let (jobs, skipped) = export::jobs(&app, &library, &editor);
    assert!(skipped.is_empty());
    assert_eq!(jobs[0].version.as_deref(), Some("Bright"));
    assert_eq!(jobs[0].edits.exposure.stops(), 1.5);

    let collection = catalog
        .create_collection(CollectionKind::Collection, "Edits", None)
        .expect("collection")
        .id;
    catalog
        .add_to_collection(collection, std::slice::from_ref(&photo))
        .expect("place");
    let placement = catalog.collection_snapshot(collection).expect("snapshot");
    let edits = EditCatalog::open(&catalog_path).expect("edit catalog");
    let before_delete = edits.load_version(&copy).expect("saved copy");
    let fingerprint = row.fingerprint.as_deref().expect("indexed fingerprint");
    let camera = library_index::photo_camera(row.metadata.as_ref());
    let wanted = WantedPreview::of(
        &photo,
        fingerprint,
        Some(before_delete.committed()),
        camera.as_deref(),
        false,
    );
    let WantedPreview::Developed {
        key, render_key, ..
    } = wanted
    else {
        panic!("edited look wants a developed preview");
    };
    let store = ThumbnailStore::new(&cache_dir)
        .with_durable(&library_index::preview_store_dir(&catalog_path));
    let pixels = image::RgbImage::from_pixel(8, 8, image::Rgb([220, 40, 35]));
    let encoded = library_index::encode_preview(&pixels).expect("preview pixels");
    let unique = store
        .write_preview(
            &key,
            &encoded,
            PreviewOrigin::Developed,
            fingerprint,
            Some(render_key.to_string()),
        )
        .expect("write developed preview");
    catalog
        .record_preview(&photo, &unique, false)
        .expect("record copy preview");

    // The Original and another look refer to the same embedded preview.
    let alternate = catalog
        .create_version(&original, Some("Alternate"))
        .expect("alternate")
        .version;
    let shared = store
        .write_preview(
            &ThumbnailStore::preview_key(&photo, fingerprint),
            &encoded,
            PreviewOrigin::Embedded,
            fingerprint,
            None,
        )
        .expect("shared preview");
    catalog
        .record_preview(&photo, &shared, false)
        .expect("alternate preview");
    catalog.make_current(&original).expect("original current");
    catalog
        .record_preview(&photo, &shared, false)
        .expect("original preview");
    assert!(
        !catalog
            .record_current_preview(&photo, &copy, &unique, false)
            .expect("late render"),
        "a background preview planned before Make Current cannot overwrite the new current look"
    );

    // Fresh preview worker: read both versions' pixels from disk, even though
    // the grid only shows the Original.
    let reopened = Arc::new(
        OfflinePreviews::start(OfflineConfig::new(catalog_path.clone(), store.clone()))
            .expect("reopen preview worker"),
    );
    let slot = library::offline::StandinSlot::default();
    slot.set(Some(reopened));
    let cached = slot
        .stored_version(&row.path, copy.as_str())
        .expect("non-current preview");
    assert_eq!(cached.origin, StandinOrigin::DevelopedPreview);
    assert!(cached.framed);
    assert!(
        !slot
            .stored_version(&row.path, original.as_str())
            .expect("original preview")
            .framed
    );

    browse::show_photo(&app, &library, &editor, &row.path);
    assert_eq!(app.get_version_name(), "Original");
    assert_eq!(ui.exposure(), 0.0);
    let (jobs, _) = export::jobs(&app, &library, &editor);
    assert_eq!(jobs[0].version.as_deref(), Some("Original"));
    assert_eq!(jobs[0].edits.exposure.stops(), 0.0);
    run(
        "library.versions.compare",
        json!({"id": original.as_str(), "right": copy.as_str()}),
    );
    assert_eq!(layout::View::of(&app), layout::View::Compare);
    assert!(
        app.global::<CompareState>()
            .get_candidate_name()
            .ends_with(" (Bright)")
    );
    run("compare.swap", json!({}));
    assert_eq!(app.get_version_name(), "Bright");
    assert_eq!(ui.exposure(), 1.5);
    run("compare.switch", json!({"side": "left"}));
    run("compare.develop", json!({}));
    assert_eq!(app.get_version_name(), "Bright");
    assert_eq!(catalog.current_version(&photo).expect("current"), original);
    run("library.versions.current", json!({}));
    assert_eq!(catalog.current_version(&photo).expect("current"), copy);

    run("library.versions.delete", json!({}));
    assert_ne!(app.get_version_name(), "Bright");
    assert!(!store.entry_path(&unique).exists());
    assert!(store.entry_path(&shared).is_file() && row.path.is_file());
    assert!(
        catalog
            .collection_members(collection)
            .expect("members")
            .is_empty()
    );
    run("library.undo", json!({}));
    assert_eq!(
        catalog.current_version(&photo).expect("restored current"),
        copy
    );
    assert_eq!(
        edits.load_version(&copy).expect("restored document"),
        before_delete
    );
    assert_eq!(
        catalog
            .collection_snapshot(collection)
            .expect("restored place"),
        placement
    );
    assert!(
        !store.entry_path(&unique).exists(),
        "undo does not resurrect cache files"
    );
    catalog
        .make_current(&original)
        .expect("show the original in the grid");
    let thumb_key = library_index::developed_key(&photo, fingerprint, &render_key);
    store
        .write_developed(&thumb_key, &pixels)
        .expect("version thumbnail");
    let thumbnail = slot
        .stored_version(&row.path, copy.as_str())
        .expect("non-current version falls back to its own developed thumbnail");
    assert_eq!(thumbnail.origin, StandinOrigin::Thumbnail);
    assert!(thumbnail.framed);
    run("library.redo", json!({}));
    assert!(catalog.version(&copy).expect("read version").is_none());

    run(
        "library.versions.open",
        json!({"id": alternate.id.as_str()}),
    );
    run("library.versions.delete", json!({}));
    assert!(
        store.entry_path(&shared).is_file(),
        "the Original still uses the shared preview"
    );
    drop((slot, editor, library, ui, app, edits, catalog));
    std::fs::remove_dir_all(&workspace).expect("cleanup");
}
