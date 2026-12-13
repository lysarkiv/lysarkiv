use super::*;

pub(super) fn library_indexes_navigates_opens_develop_and_returns_by_id() {
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-library-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);

    // Headless there is no event loop to wake, so pump like the timer would.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        library.borrow_mut().drain();
        ui.render();
        if library.borrow().is_idle() && ready_tiles(&ui.app).len() == 3 {
            break;
        }
        assert!(Instant::now() < deadline, "indexing the fixtures timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
    ui.snapshot("library-1-grid");
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    assert!(state.get_active());
    assert!(state.get_has_source());
    assert_eq!(state.get_empty_label(), "");
    assert!(state.get_cell_width() > 0.0, "the grid saw its viewport");
    let ids: Vec<PhotoId> = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.id.clone())
        .collect();
    assert_eq!(ids.len(), 3);
    assert!(library.borrow().first_thumbnail_latency().is_some());

    // The first photo starts selected; the arrows, End and Home move it.
    assert_eq!(library.borrow().selected_id(), Some(&ids[0]));
    assert_eq!(selected_tile(&ui.app), Some(0));
    ui.press_key(Key::RightArrow);
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]));
    ui.press_key(Key::End);
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));
    ui.press_key(Key::Home);
    assert_eq!(library.borrow().selected_id(), Some(&ids[0]));
    ui.press_key(Key::RightArrow);
    ui.render();
    assert_eq!(selected_tile(&ui.app), Some(1));
    let chosen = ids[1].clone();
    let chosen_path = library.borrow().photos()[1].path.clone();

    // D develops the selected photo with its catalog edits (Enter opens
    // the Loupe, #190).
    ui.key('d');
    ui.render();
    assert!(!state.get_active(), "Develop is showing");
    assert_eq!(ui.editor.photo().as_deref(), Some(chosen_path.as_path()));
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&chosen));
    assert_eq!(ui.app.get_file_label(), chosen_path.display().to_string());
    ui.snapshot("library-2-develop");

    // Right and Left step through the grid's order (#52), keeping the
    // grid selection on the open photo. The stand-in shows at once: the
    // grid thumbnail until the embedded preview is decoded.
    ui.app
        .invoke_control_changed(ControlId::EXPOSURE.as_str().into(), 1.0);
    ui.app
        .invoke_control_released(ControlId::EXPOSURE.as_str().into());
    assert_eq!(ui.exposure(), 1.0);
    ui.press_key(Key::RightArrow);
    ui.render();
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[2]));
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));
    assert!(ui.app.get_standin_visible(), "a stand-in shows at once");
    assert_eq!(ui.exposure(), 0.0, "edits are per photo");
    assert_eq!(ui.steps(), (0, 0), "so is undo history");
    ui.snapshot("library-3-stepped");
    // Past the end nothing happens.
    ui.press_key(Key::RightArrow);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[2]));
    ui.press_key(Key::LeftArrow);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&chosen));
    assert_eq!(ui.exposure(), 1.0, "the edit came back with its photo");
    assert_eq!(ui.steps(), (1, 1));
    ui.press_key(Key::LeftArrow);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[0]));
    ui.press_key(Key::LeftArrow);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[0]));
    ui.press_key(Key::RightArrow);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&chosen));
    assert_eq!(library.borrow().selected_id(), Some(&chosen));

    // Esc returns to the grid with the selection kept by id.
    ui.press_key(Key::Escape);
    ui.render();
    assert!(state.get_active(), "the grid is back");
    assert_eq!(library.borrow().selected_id(), Some(&chosen));
    assert_eq!(selected_tile(&ui.app), Some(1));

    // So does G, and the grid keeps keyboard focus after the round trip.
    ui.press_key(Key::RightArrow);
    let last = ids[2].clone();
    assert_eq!(library.borrow().selected_id(), Some(&last));
    ui.key('d');
    assert!(!state.get_active());
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&last));
    ui.dispatch(WindowEvent::KeyPressed { text: "g".into() });
    ui.dispatch(WindowEvent::KeyReleased { text: "g".into() });
    assert!(state.get_active());
    assert_eq!(library.borrow().selected_id(), Some(&last));

    // A rescan replaces every row but keeps the selection by id.
    library.borrow_mut().open_folder(&fixtures).expect("rescan");
    let deadline = Instant::now() + Duration::from_secs(60);
    while !library.borrow().is_idle() || ready_tiles(&ui.app).len() != 3 {
        library.borrow_mut().drain();
        ui.render();
        assert!(Instant::now() < deadline, "rescan timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(library.borrow().selected_id(), Some(&last));
    assert_eq!(selected_tile(&ui.app), Some(2));
    ui.key('d');
    assert_eq!(
        ui.editor.photo().as_deref(),
        Some(library.borrow().photos()[2].path.as_path())
    );

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The fixtures folder of every format (#274, #275, #279): the Library
/// indexes all nine photos, the Z 50's two NEFs among them, each with its
/// camera and lens and a thumbnail (bar the iPhone ProRAW DNG, which embeds
/// no preview); the Canon EOS 10D CRW and the ProRAW DNG, Opens-tier files,
/// say "Camera not validated" in Info and the validated bodies (the Canon
/// CR2s among them) say nothing; D opens the 14-bit NEF in Develop.
pub(super) fn the_library_indexes_every_fixture_format_nefs_included() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace =
        std::env::temp_dir().join(format!("desktop-library-formats-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    // Every tile shows a picture: the ProRAW DNG, which has no embedded
    // preview, its developed look (#291).
    wait_for_grid(&mut ui, &library, 9);
    let photos: Vec<catalog_sqlite::LibraryPhoto> =
        library.borrow().photos().into_iter().cloned().collect();
    let formats: Vec<&str> = photos.iter().map(|photo| photo.format.as_str()).collect();
    let expected = [
        // The fixtures the grid shows, in order (format-list: ok).
        "dng", "crw", "cr2", "cr2", "raf", "raf", "nef", "nef", "pef",
    ];
    assert_eq!(formats, expected);
    let support = |index: usize| {
        library
            .borrow_mut()
            .select_ids(std::slice::from_ref(&photos[index].id), &photos[index].id);
        library.borrow_mut().drain();
        let info = library.borrow().info_report().expect("info");
        info["sections"][0]["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .find(|row| row["label"] == "Support")
            .map(|row| row["value"].clone())
    };
    for (index, photo) in photos.iter().enumerate() {
        // The Opens-tier fixtures (format-list: ok).
        let opens = matches!(photo.format.as_str(), "crw" | "dng");
        let expected = opens.then(|| serde_json::json!("Camera not validated"));
        assert_eq!(support(index), expected, "{}", photo.file_name);
        assert_eq!(
            photo.index_state,
            catalog_sqlite::IndexState::Indexed,
            "{}",
            photo.file_name
        );
        let embeds_preview = photo.format != "dng";
        assert_eq!(
            photo.thumbnail.is_some(),
            embeds_preview,
            "{}",
            photo.file_name
        );
        let (look, shown) = library.borrow().tile_look(photo);
        let expected = if embeds_preview {
            "embedded"
        } else {
            "developed"
        };
        assert_eq!((look, shown), (Some(expected), true), "{}", photo.file_name);
    }
    for photo in photos.iter().filter(|photo| photo.format == "nef") {
        assert_eq!(
            photo.index_state,
            catalog_sqlite::IndexState::Indexed,
            "{}",
            photo.file_name
        );
        let metadata = photo.metadata.as_ref().expect("metadata");
        assert_eq!(
            metadata.model.as_deref(),
            Some("Z 50"),
            "{}",
            photo.file_name
        );
        assert_eq!(
            metadata.lens.as_deref(),
            Some("Nikon Nikkor Z DX 16-50mm f/3.5-6.3 VR"),
            "{}",
            photo.file_name
        );
        assert!(photo.thumbnail.is_some(), "{}", photo.file_name);
    }
    let nef = photos
        .iter()
        .position(|photo| photo.file_name.contains("14bit"))
        .expect("the 14-bit NEF");
    ui.press_key(Key::Home);
    for _ in 0..nef {
        ui.press_key(Key::RightArrow);
    }
    ui.key('d');
    ui.render();
    assert_eq!(
        ui.editor.photo().as_deref(),
        Some(photos[nef].path.as_path())
    );

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[cfg(unix)]
pub(super) fn same_file(a: &Path, b: &Path) -> std::io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let (a, b) = (std::fs::metadata(a)?, std::fs::metadata(b)?);
    Ok(a.dev() == b.dev() && a.ino() == b.ino())
}

#[cfg(not(unix))]
pub(super) fn same_file(_: &Path, _: &Path) -> std::io::Result<bool> {
    Ok(false)
}

pub(super) fn placing_a_fixture_never_writes_through_an_existing_link() {
    let workspace =
        std::env::temp_dir().join(format!("desktop-place-fixture-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(workspace.join("folder")).expect("workspace");
    let source = workspace.join("photo.raf");
    let dest = workspace.join("folder").join("photo.raf");
    std::fs::write(&source, b"committed fixture").expect("source");

    // The race of #276's review: another process linked it first.
    std::fs::hard_link(&source, &dest).expect("link");
    place_fixture(&source, &dest).expect("place over a link");
    assert_eq!(
        std::fs::read(&source).expect("source"),
        b"committed fixture"
    );
    assert_eq!(std::fs::read(&dest).expect("dest"), b"committed fixture");

    // A stale file of other contents is replaced, the source untouched.
    std::fs::remove_file(&dest).expect("unlink");
    std::fs::write(&dest, b"stale").expect("stale");
    place_fixture(&source, &dest).expect("place over a stale file");
    assert_eq!(
        std::fs::read(&source).expect("source"),
        b"committed fixture"
    );
    assert_eq!(std::fs::read(&dest).expect("dest"), b"committed fixture");

    // Placing again leaves no staging file behind.
    place_fixture(&source, &dest).expect("place again");
    assert_eq!(
        std::fs::read(&source).expect("source"),
        b"committed fixture"
    );
    let names: Vec<_> = std::fs::read_dir(workspace.join("folder"))
        .expect("folder")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(names, ["photo.raf"]);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// `count` indexed photos with a spread of culling, without files.
fn synthetic_photos(folder: &Path, count: usize) -> Vec<catalog_sqlite::LibraryPhoto> {
    let flags = [Flag::Unflagged, Flag::Picked, Flag::Rejected];
    (0..count)
        .map(|index| {
            let file_name = format!("IMG_{index:05}.RAF");
            catalog_sqlite::LibraryPhoto {
                id: PhotoId::from_catalog(format!("synthetic-{index}")),
                path: folder.join(&file_name),
                file_name,
                format: "raf".to_owned(),
                volume: catalog_sqlite::VolumeId::from_catalog(1),
                availability: catalog_sqlite::Availability::Online,
                missing_when_scanned: false,
                index_state: catalog_sqlite::IndexState::Indexed,
                index_message: None,
                identity: None,
                fingerprint: None,
                metadata: None,
                thumbnail: None,
                preview: None,
                culling: Culling {
                    flag: flags[index % 3],
                    rating: (index % 6) as u8,
                    color_label: ColorLabel::ALL[index % 5],
                    reviewed: index % 7 != 0,
                },
                has_develop_state: false,
                descriptive: None,
                keywords: Default::default(),
            }
        })
        .collect()
}

pub(super) fn filter_bar_filmstrip_and_filtered_sequence() {
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-filter-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(workspace.join("empty")).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    let strip = app.global::<FilmstripState>();
    let ids = grid_ids(&library);
    // As the chips and View > Filter do.
    let commands = app.global::<Commands>();
    let filter = |params: &str| commands.invoke_run("library.filter".into(), params.into());
    let status = || state.get_status_label().to_string();
    assert!(!state.get_filter().active);

    // Photo 0 picked, 3 stars, red; photo 1 rejected; photo 2 untouched.
    ui.key('p');
    ui.key('3');
    ui.key('6');
    ui.press_key(Key::RightArrow);
    ui.key('x');
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]));

    // Picked only: the current photo (rejected) gives way to the shown one.
    filter(r#"{"flag":"pick"}"#);
    ui.render();
    let bar = state.get_filter();
    assert!(bar.active && bar.picked && !bar.rejected);
    assert_eq!(grid_ids(&library), vec![ids[0].clone()]);
    assert!(status().contains("1 of 3 photos"), "{}", status());
    assert_eq!(library.borrow().selected_id(), Some(&ids[0]));
    assert_eq!(selected_tile(&ui.app), Some(0));
    assert_eq!(ready_tiles(&ui.app).len(), 1);
    ui.snapshot("filter-1-picked");
    // Flags combine with OR: picked or unflagged; the arrows stay inside.
    filter(r#"{"flag":"unflagged"}"#);
    assert_eq!(grid_ids(&library), vec![ids[0].clone(), ids[2].clone()]);
    ui.press_key(Key::RightArrow);
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));
    ui.press_key(Key::RightArrow);
    assert_eq!(
        library.borrow().selected_id(),
        Some(&ids[2]),
        "end of the set"
    );
    let sequence = library.borrow().sequence();
    assert_eq!(sequence.len(), 2);
    assert_eq!(sequence.get(1).map(|entry| &entry.id), Some(&ids[2]));
    // Groups combine with AND: also 3 stars or more, then red.
    filter(r#"{"rating":3}"#);
    assert_eq!(state.get_filter().min_rating, 3);
    assert_eq!(grid_ids(&library), vec![ids[0].clone()]);
    filter(r#"{"label":"red"}"#);
    assert!(state.get_filter().red);
    assert_eq!(grid_ids(&library), vec![ids[0].clone()]);
    // The same star again clears the minimum; Clear clears everything.
    filter(r#"{"rating":3}"#);
    assert_eq!(state.get_filter().min_rating, 0);
    filter(r#"{"clear":true}"#);
    assert!(!state.get_filter().active);
    assert_eq!(grid_ids(&library), ids);
    assert!(status().contains("3 photos"), "{}", status());
    filter(r#"{"unreviewed":true}"#);
    assert_eq!(grid_ids(&library), vec![ids[2].clone()]);

    // Culling the last shown photo out of the filter empties the grid,
    // with a way back.
    ui.key('u');
    ui.render();
    assert!(grid_ids(&library).is_empty());
    assert_eq!(state.get_empty_label(), "No photos match the filter");
    assert!(status().contains("0 of 3 photos"), "{}", status());
    ui.snapshot("filter-2-empty");
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(grid_ids(&library), vec![ids[2].clone()]);
    assert_eq!(state.get_empty_label(), "");

    // Rejected or unflagged: picking the current photo removes it and the
    // next shown photo becomes current.
    filter(r#"{"clear":true}"#);
    filter(r#"{"flag":"reject"}"#);
    filter(r#"{"flag":"unflagged"}"#);
    assert_eq!(grid_ids(&library), vec![ids[1].clone(), ids[2].clone()]);
    ui.press_key(Key::Home);
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]));
    ui.key('p');
    assert_eq!(grid_ids(&library), vec![ids[2].clone()]);
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(grid_ids(&library), vec![ids[1].clone(), ids[2].clone()]);

    // The filter is kept per folder for the session.
    let rejected_or_unflagged = library.borrow().filter().clone();
    library
        .borrow_mut()
        .open_folder(&workspace.join("empty"))
        .expect("open empty");
    assert!(library.borrow().filter().is_empty());
    assert!(!state.get_filter().active);
    library.borrow_mut().open_folder(&fixtures).expect("reopen");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 2);
    assert_eq!(library.borrow().filter(), &rejected_or_unflagged);
    assert!(state.get_filter().rejected && state.get_filter().unflagged);
    assert_eq!(grid_ids(&library), vec![ids[1].clone(), ids[2].clone()]);

    // Develop's filmstrip shows the same sequence and highlights the open
    // photo.
    ui.press_key(Key::Home);
    ui.key('d');
    ui.render();
    assert!(!state.get_active());
    assert!(strip.get_shown());
    let tiles = strip_tiles(&ui.app);
    assert_eq!(tiles.len(), 2, "one tile per photo of the sequence");
    assert!(tiles[0].current && !tiles[1].current);
    assert_eq!((tiles[0].flag, tiles[0].rating), (-1, 0));
    assert!(tiles[0].dimmed, "rejected photos are dimmed");
    assert_eq!(strip.get_label(), "1 of 2 · filtered");
    assert!(strip.get_content_width() > 2.0 * 56.0);
    ui.snapshot("filter-3-filmstrip");
    // A click on a strip tile opens that photo, as Enter would.
    let (x, y) = (
        tiles[1].x + 28.0,
        HEIGHT as f32 - FILMSTRIP_TILE_FROM_BOTTOM,
    );
    ui.click(x, y);
    ui.render();
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[2]));
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));
    assert_eq!(strip.get_label(), "2 of 2 · filtered");
    assert!(strip_tiles(&ui.app)[1].current);
    // Picking the open photo takes it out of the sequence but keeps it
    // open; Right steps on from where it would sit.
    strip.invoke_clicked(0);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[1]));
    ui.key('p');
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[1]));
    let tiles = strip_tiles(&ui.app);
    assert_eq!(tiles.len(), 1);
    assert!(!tiles[0].current);
    assert_eq!(strip.get_label(), "1 photo · filtered");
    ui.press_key(Key::RightArrow);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[2]));
    ui.shortcut(&[Key::Control, Key::Alt], 'z');
    assert_eq!(strip_tiles(&ui.app).len(), 2);
    // Auto-advance under a filter: picking the open photo moves on even
    // though it leaves the sequence.
    strip.invoke_clicked(0);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[1]));
    ui.shortcut(&[Key::Shift], 'P');
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[2]));
    assert_eq!(strip_tiles(&ui.app).len(), 1);
    // View > Show Filmstrip hides it.
    strip.set_shown(false);
    ui.render();
    ui.snapshot("filter-4-no-filmstrip");
    strip.set_shown(true);
    ui.press_key(Key::Escape);
    assert!(state.get_active());
    assert_eq!(selected_tile(&ui.app), Some(0));

    // 1,000 photos filter well within the 100 ms budget.
    let many = workspace.join("many");
    library
        .borrow_mut()
        .load_rows(&many, synthetic_photos(&many, 1_000));
    let filters = [
        r#"{"flag":"pick"}"#,
        r#"{"rating":2}"#,
        r#"{"label":"green"}"#,
        r#"{"unreviewed":true}"#,
        r#"{"clear":true}"#,
        r#"{"flag":"reject"}"#,
    ];
    for params in filters {
        let started = Instant::now();
        filter(params);
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(100),
            "{params} took {elapsed:?}"
        );
        let shown = grid_ids(&library).len();
        let expected = synthetic_photos(&many, 1_000)
            .iter()
            .filter(|photo| library.borrow().filter().matches(photo))
            .count();
        assert_eq!(shown, expected);
    }

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(library_grid_checks;
    library_indexes_navigates_opens_develop_and_returns_by_id,
    the_library_indexes_every_fixture_format_nefs_included,
    placing_a_fixture_never_writes_through_an_existing_link,
    filter_bar_filmstrip_and_filtered_sequence,
);
