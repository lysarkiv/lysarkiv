use super::*;
use crate::library::Source;
use catalog_sqlite::CollectionKind;
use serde_json::json;

#[test]
fn archive_navigation_restores_the_grid_and_discards_the_forward_path() {
    require_raw_fixtures!([
        "pentax-k10d-iso100.pef",
        "fujifilm-x-pro2-iso500-compressed.raf"
    ]);
    let workspace = tempfile::tempdir().unwrap();
    let folder = workspace.path().join("photos");
    super::library_session_checks::many_photos(&folder, 40);
    let folder = folder.canonicalize().unwrap();
    let catalog = workspace.path().join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog);
    let library = test_library(
        &ui,
        library::LibraryPaths {
            catalog,
            cache_dir: workspace.path().join("cache"),
        },
    );
    let _installed = crate::install_library(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&folder).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        library.borrow_mut().drain();
        ui.render();
        if library.borrow().is_idle() && library.borrow().shown_count() == 40 {
            break;
        }
        assert!(Instant::now() < deadline, "indexing the photos timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
    let ids = grid_ids(&library);
    let quick = library.borrow().quick_collection().unwrap();
    library
        .borrow_mut()
        .add_to_collection(quick, &ids[12..14])
        .unwrap();
    let commands = Rc::clone(&ui.editor.commands);
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    assert!(!commands.is_enabled("library.back"));
    assert!(!commands.is_enabled("library.forward"));
    commands
        .execute("library.filter", &json!({"text": "photo"}))
        .unwrap();
    library.borrow_mut().select_ids(&ids[12..14], &ids[13]);
    ui.dispatch(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(400.0, 400.0),
        delta_x: 0.0,
        delta_y: -270.0,
    });
    ui.render();
    let place = library.borrow().grid_place().unwrap();
    assert_ne!(place.top.as_ref(), ids.first(), "the grid scrolled");
    assert_eq!(place.selection.len(), 2);

    click_id(&mut ui, "sidebar.quick");
    assert_eq!(library.borrow().source(), Some(&Source::Collection(quick)));
    library.borrow_mut().select_id(&ids[12]);
    commands.execute("view.loupe", &json!({})).unwrap();
    ui.render();
    assert!(!state.get_active());
    ui.shortcut(&[Key::Control, Key::Alt], Key::LeftArrow.into());
    ui.render();
    assert!(state.get_active());
    assert_eq!(library.borrow().grid_place().unwrap(), place);
    assert!(!commands.is_enabled("library.back"));

    click_id(&mut ui, "header.forward");
    assert_eq!(library.borrow().source(), Some(&Source::Collection(quick)));
    assert_eq!(library.borrow().selected_id(), Some(&ids[12]));
    assert!(!commands.is_enabled("library.forward"));
    click_id(&mut ui, "header.back");
    assert_eq!(
        library.borrow().source(),
        Some(&Source::Folder(folder.clone()))
    );

    commands
        .execute("library.source", &json!({"kind": "folder", "path": folder}))
        .unwrap();
    assert!(
        !commands.is_enabled("library.back"),
        "same source is not a step"
    );
    assert!(commands.is_enabled("library.forward"));
    click_id(&mut ui, "sidebar.all");
    assert_eq!(library.borrow().source(), Some(&Source::All));
    assert!(
        !commands.is_enabled("library.forward"),
        "a new path replaces Forward"
    );
    library.borrow_mut().shutdown();
}

#[test]
fn archive_navigation_skips_a_deleted_collection() {
    let workspace = tempfile::tempdir().unwrap();
    let catalog = workspace.path().join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog);
    let library = test_library(
        &ui,
        library::LibraryPaths {
            catalog,
            cache_dir: workspace.path().join("cache"),
        },
    );
    let _installed = crate::install_library(&ui.app, &library, &ui.editor);
    let (id, _) = library
        .borrow_mut()
        .create_collection(CollectionKind::Collection, "Trip", None, &[], false, false)
        .unwrap();
    let quick = library.borrow().quick_collection().unwrap();
    let commands = Rc::clone(&ui.editor.commands);
    for source in [
        json!({"kind": "all"}),
        json!({"kind": "collection", "id": id.value()}),
        json!({"kind": "quick"}),
    ] {
        commands.execute("library.source", &source).unwrap();
    }
    library.borrow_mut().delete_collection(id).unwrap();
    ui.render();
    click_id(&mut ui, "header.back");
    assert_eq!(library.borrow().source(), Some(&Source::All));
    assert!(!commands.is_enabled("library.back"));
    ui.shortcut(&[Key::Control, Key::Alt], Key::RightArrow.into());
    assert_eq!(library.borrow().source(), Some(&Source::Collection(quick)));
    library.borrow_mut().shutdown();
}
