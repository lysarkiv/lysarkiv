use super::*;

fn export_files(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .map(|entries| {
            entries
                .map(|entry| {
                    entry
                        .expect("entry")
                        .file_name()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn finish_export(ui: &mut Harness, export: &RefCell<export::ExportController>) {
    let deadline = Instant::now() + Duration::from_secs(600);
    while !export.borrow_mut().drain() {
        ui.render();
        assert!(Instant::now() < deadline, "the export timed out");
        std::thread::sleep(Duration::from_millis(20));
    }
    ui.render();
}

pub(super) fn export_dialog_validates_exports_in_the_background_and_remembers() {
    require_raw_fixtures!(@three);
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-export-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let out = workspace.join("out");

    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    let export = export::install(&ui.app, &library, &ui.editor);
    export.borrow_mut().run_at_normal_priority();
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let state = app.global::<ExportState>();
    let sources: Vec<PathBuf> = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.path.clone())
        .collect();
    let stem = |index: usize| {
        sources[index]
            .file_stem()
            .expect("stem")
            .to_string_lossy()
            .into_owned()
    };

    // Develop the first photo +1 EV; it is exported with that setting.
    ui.key('d');
    ui.app
        .invoke_control_changed(ControlId::EXPOSURE.as_str().into(), 1.0);
    ui.app
        .invoke_control_released(ControlId::EXPOSURE.as_str().into());
    assert_eq!(ui.exposure(), 1.0);

    // In Develop, File > Export… exports the open photo.
    ui.shortcut(&[Key::Control, Key::Shift], 'E');
    ui.render();
    assert!(state.get_dialog_open(), "Shift-Cmd-E opens the dialog");
    assert_eq!(state.get_title(), "Export 1 Photo");
    ui.press_key(Key::Escape);
    ui.render();
    assert!(!state.get_dialog_open(), "Esc closes it");
    assert!(
        !app.global::<LibraryState>().get_active(),
        "and stays in Develop"
    );

    // In the Library it exports the selection, with stored settings.
    ui.press_key(Key::Escape);
    ui.shortcut(&[Key::Control], 'a');
    let (jobs, left_out) = export::jobs(&ui.app, &library, &ui.editor);
    assert!(left_out.is_empty(), "{left_out:?}");
    let exposures: Vec<f32> = jobs.iter().map(|job| job.edits.exposure.stops()).collect();
    assert_eq!(exposures, [1.0, 0.0, 0.0]);
    // File names use the capture time and camera the catalog keeps, read
    // with the photos' whole rows or on their own (#520).
    let photos: Vec<catalog_sqlite::LibraryPhoto> = library
        .borrow()
        .whole_photos()
        .into_iter()
        .map(std::borrow::Cow::into_owned)
        .collect();
    let ids: Vec<_> = photos.iter().map(|photo| photo.id.clone()).collect();
    let read = catalog_sqlite::Library::open(&catalog)
        .unwrap()
        .capture_facts(&ids)
        .unwrap();
    for (job, photo) in jobs.iter().zip(&photos) {
        let metadata = photo.metadata.as_ref().expect("metadata");
        let naming = job.naming.as_ref().expect("naming facts");
        assert!(metadata.capture_time.is_some() && metadata.model.is_some());
        assert_eq!(naming.capture_time, metadata.capture_time);
        assert_eq!(naming.camera, metadata.model);
        let facts = &read[&photo.id];
        assert_eq!(facts.capture_time, metadata.capture_time);
        assert_eq!(facts.camera, metadata.model);
    }

    // The Library export reads the current named version without changing it.
    {
        let mut edits = catalog_sqlite::EditCatalog::open(&catalog).unwrap();
        let photo = edits.photo_for_source(&sources[0]).unwrap();
        let original = edits.current_version(&photo).unwrap();
        let mut archive = catalog_sqlite::Library::open(&catalog).unwrap();
        let bright = archive
            .create_version(&original.id, Some("Bright"))
            .unwrap()
            .version;
        let mut document = edits.load_version(&bright.id).unwrap();
        let exposure = develop_settings::control(ControlId::EXPOSURE.as_str()).unwrap();
        document.preview(exposure, 2.0).unwrap();
        assert!(document.commit_control(exposure));
        edits.save_version(&bright.id, &document).unwrap();

        let (jobs, left_out) = export::jobs(&ui.app, &library, &ui.editor);
        assert!(left_out.is_empty(), "{left_out:?}");
        assert_eq!(jobs[0].version.as_deref(), Some("Bright"));
        assert_eq!(jobs[0].edits.exposure.stops(), 2.0);
        assert_eq!(edits.current_version(&photo).unwrap().id, bright.id);
        assert_eq!(edits.load_version(&bright.id).unwrap(), document);
        archive.make_current(&original.id).unwrap();
    }

    ui.shortcut(&[Key::Control, Key::Shift], 'E');
    ui.render();
    assert!(state.get_dialog_open());
    assert_eq!(state.get_title(), "Export 3 Photos");
    assert_eq!(state.get_note(), "");
    assert_eq!(state.get_problem(), "Choose a destination folder.");
    ui.snapshot("export-1-dialog");

    // The picker cannot run headless: choose the folder as it would.
    export.borrow_mut().set_folder(out.clone());
    assert_eq!(state.get_problem(), "");
    state.set_size_mode(1);
    state.set_long_edge("zero".into());
    state.invoke_edited();
    assert!(
        state.get_problem().contains("long edge"),
        "{}",
        state.get_problem()
    );
    state.set_long_edge("256".into());
    state.set_template("../{original}".into());
    state.invoke_edited();
    assert!(
        state.get_problem().contains("File name"),
        "{}",
        state.get_problem()
    );
    state.set_template("{original}-web".into());
    state.set_quality(80);
    state.invoke_edited();
    assert_eq!(state.get_problem(), "");
    assert_eq!(state.get_example(), format!("{}-web.jpg", stem(0)));

    // Export runs in the background; the strip shows progress. Background
    // indexing waits while it runs, as it reads originals too.
    let scans = library.borrow().scan_gate().expect("an index");
    assert!(!scans.busy());
    state.invoke_start();
    ui.render();
    assert!(!state.get_dialog_open());
    assert!(state.get_running() && state.get_status_visible());
    assert!(export.borrow().is_running());
    assert!(scans.busy(), "indexing waits during an export");
    finish_export(&mut ui, &export);
    assert!(!scans.busy(), "and goes on after it");
    assert!(!state.get_running());
    assert_eq!(state.get_progress_label(), "Exported 3 photos to out");
    ui.snapshot("export-2-done");
    let expected: Vec<String> = {
        let mut names: Vec<String> = (0..3)
            .map(|index| format!("{}-web.jpg", stem(index)))
            .collect();
        names.sort();
        names
    };
    assert_eq!(export_files(&out), expected);
    for name in &expected {
        let image = image::open(out.join(name)).expect("jpeg");
        assert_eq!(image.width().max(image.height()), 256, "{name}");
    }
    state.invoke_dismiss_status();
    assert!(!state.get_status_visible());

    // The choices are remembered, also by the next launch.
    let remembered = export::ExportSettings {
        folder: Some(out.clone()),
        size: render_core::export::ExportSize::LongEdge(256),
        quality: 80,
        template: "{original}-web".to_owned(),
        policy: render_core::export::OverwritePolicy::Number,
        metadata: render_core::export::MetadataMode::All,
        keywords: render_core::export::KeywordExport::WithHierarchy,
        sharpening: render_core::export::OutputSharpening::OFF,
        colour_space: render_core::OutputSpace::Srgb,
    };
    assert_eq!(export.borrow().settings(), &remembered);
    assert_eq!(
        export::ExportController::new(&ui.app, Some(&catalog)).settings(),
        &remembered
    );

    // Skip keeps the existing files.
    state.invoke_open();
    assert_eq!(state.get_long_edge(), "256");
    assert_eq!(state.get_template(), "{original}-web");
    state.set_policy(0);
    state.invoke_start();
    finish_export(&mut ui, &export);
    assert!(
        state.get_progress_label().contains("3 skipped"),
        "{}",
        state.get_progress_label()
    );
    assert_eq!(export_files(&out), expected);

    // Cancel stops the batch and leaves no partial file behind.
    state.invoke_open();
    state.set_policy(1);
    state.invoke_start();
    state.invoke_cancel_export();
    finish_export(&mut ui, &export);
    assert!(!scans.busy(), "a cancelled export lets indexing go on");
    assert!(
        state.get_progress_label().starts_with("Export cancelled"),
        "{}",
        state.get_progress_label()
    );
    let files = export_files(&out);
    assert!(
        files
            .iter()
            .all(|name| !name.starts_with(render_core::export::TEMP_PREFIX)),
        "{files:?}"
    );
    assert!(files.len() < 6, "{files:?}");

    export.borrow_mut().shutdown();
    library.borrow_mut().shutdown();
    drop(export);
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Export profiles, path templates and File ▸ Export with (#298): saving
/// "Web & sharing" in the dialog with a live example, editing, renaming
/// and deleting profiles, exporting two photos with the profile from the
/// menu without the dialog (`YYYYMMDD-<stem>.jpg`, long edge 2000), and a
/// missing or read-only folder opening the dialog with the problem shown.
/// "Web & sharing" sharpens for Screen at Standard (#300), whose Custom
/// sliders show only for Custom.
pub(super) fn export_profiles_and_export_with() {
    require_raw_fixtures!(@three);
    use crate::control::widgets;
    use i_slint_core::window::WindowInner;
    use serde_json::json;
    use slint::Model;

    let fixtures = three_fixtures();
    let workspace = std::env::temp_dir().join(format!(
        "desktop-export-profiles-check-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let data = workspace.join("data");
    let web = workspace.join("Pictures").join("Web");
    std::fs::create_dir_all(&web).expect("folder");

    let mut ui = Harness::start(&catalog);
    ui.editor.presets.borrow_mut().set_root(Some(&data));
    let library = super::test_library(&ui, paths);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    let export = export::install(&ui.app, &library, &ui.editor);
    export.borrow_mut().run_at_normal_priority();
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let state = app.global::<ExportState>();
    let commands = Rc::clone(&ui.editor.commands);
    let names = |state: &ExportState| -> Vec<String> {
        state
            .get_profile_names()
            .iter()
            .map(|name| name.to_string())
            .collect()
    };
    // Each photo's stem and capture date from the catalog, as `{date}`
    // reads it: YYYYMMDD in the camera's own time.
    let photos: Vec<(PhotoId, String, String)> = library
        .borrow()
        .whole_photos()
        .iter()
        .map(|photo| {
            let capture = photo
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.capture_time.clone())
                .expect("the fixtures have capture times");
            let digits: String = capture.chars().filter(char::is_ascii_digit).collect();
            let stem = photo.path.file_stem().expect("stem").to_string_lossy();
            (photo.id.clone(), stem.into_owned(), digits[..8].to_owned())
        })
        .collect();
    let named = |index: usize| format!("{}-{}.jpg", photos[index].2, photos[index].1);

    // No profiles yet: File ▸ Export with shows a disabled hint.
    assert!(names(&state).is_empty());
    assert!(!commands.is_enabled("export.with_profile"));
    let _ = submenu_item(
        &mut ui,
        "File",
        "Export with",
        "Save a profile in File ▸ Export…",
    );
    WindowInner::from_pub(app.window()).close_all_popups();
    ui.render();

    // Two photos selected; the dialog has the profile row and the
    // template field with its live example.
    library
        .borrow_mut()
        .select_ids(&[photos[0].0.clone(), photos[1].0.clone()], &photos[0].0);
    ui.render();
    ui.shortcut(&[Key::Control, Key::Shift], 'E');
    ui.render();
    assert!(state.get_dialog_open());
    assert_eq!(state.get_title(), "Export 2 Photos");
    assert!(state.get_profiles_available());
    assert_eq!(state.get_profile_index(), 0);
    assert_eq!(state.get_template(), "{original}");
    assert_eq!(state.get_example(), format!("{}.jpg", photos[0].1));
    export.borrow_mut().set_folder(web.clone());
    state.set_size_mode(1);
    state.set_long_edge("2000".into());
    state.set_metadata_index(1);
    for (template, problem) in [
        ("../{original}", "'..'"),
        ("/tmp/{original}", "start with '/'"),
        ("{YYYY}//{original}", "empty"),
        ("{YYYY}/.cache/{original}", "start with '.'"),
        ("{nope}-{original}", "{nope} is not a token"),
        ("{original", "not matched"),
    ] {
        state.set_template(template.into());
        state.invoke_edited();
        let shown = state.get_problem();
        assert!(
            shown.starts_with("File name:") && shown.contains(problem),
            "{template}: {shown}"
        );
    }
    let (year, month) = (&photos[0].2[..4], &photos[0].2[4..6]);
    state.set_template("{YYYY}/{YYYY}-{MM}/{date}-{original}".into());
    state.invoke_edited();
    assert_eq!(state.get_problem(), "");
    assert_eq!(
        state.get_example(),
        format!("{year}/{year}-{month}/{}", named(0))
    );
    state.set_template("{date}-{original}".into());
    state.invoke_edited();
    assert_eq!(state.get_example(), named(0));

    // Save As… names a new profile in place of the menu, and chooses it.
    let click = |ui: &mut Harness, id: &str| {
        let widget = widgets::find(&app, id).unwrap_or_else(|error| panic!("{id}: {error}"));
        let at = widget.point(0.5, 0.5);
        ui.click(at.x, at.y);
        ui.render();
    };
    let problems = widgets::unlabelled(&app);
    assert!(problems.is_empty(), "{problems:#?}");
    for id in [
        "export.profile",
        "export.profile.save",
        "export.profile.update",
        "export.profile.rename",
        "export.profile.delete",
        "export.template",
    ] {
        assert!(widgets::find(&app, id).is_ok(), "{id}");
    }

    // Sharpening (#300): Off, and its level waits; for Screen at
    // Standard, Custom shows the sliders, starting from Standard's values.
    assert_eq!(state.get_sharpen_mode(), 0);
    assert!(widgets::find(&app, "slider.export.sharpen_amount").is_err());
    click(&mut ui, "export.sharpen");
    click(&mut ui, "export.sharpen.1");
    assert_eq!(state.get_sharpen_mode(), 1);
    assert_eq!(state.get_sharpen_level(), 1);
    ui.snapshot("export-sharpening");
    click(&mut ui, "export.sharpen_level");
    click(&mut ui, "export.sharpen_level.3");
    assert_eq!(state.get_sharpen_level(), 3);
    for id in [
        "slider.export.sharpen_amount",
        "slider.export.sharpen_radius",
        "slider.export.sharpen_threshold",
    ] {
        assert!(widgets::find(&app, id).is_ok(), "{id}");
    }
    assert_eq!(
        (
            state.get_sharpen_amount(),
            state.get_sharpen_radius(),
            state.get_sharpen_threshold()
        ),
        (70.0, 0.7, 2.0)
    );
    let problems = widgets::unlabelled(&app);
    assert!(problems.is_empty(), "{problems:#?}");
    ui.snapshot("export-sharpening-custom");
    // Back to Standard: its fixed values, and no sliders.
    state.set_sharpen_amount(120.0);
    state.invoke_choose_sharpen_level(1);
    ui.render();
    assert_eq!(state.get_sharpen_amount(), 70.0);
    assert!(widgets::find(&app, "slider.export.sharpen_amount").is_err());

    click(&mut ui, "export.profile.save");
    assert_eq!(state.get_naming_profile(), 1);
    assert!(widgets::find(&app, "export.profile").is_err());
    type_text(&ui, "Web & sharing");
    ui.press_key(Key::Return);
    ui.render();
    assert!(state.get_dialog_open(), "Return saves, and does not export");
    assert_eq!(state.get_naming_profile(), 0);
    assert_eq!(names(&state), ["Web & sharing"]);
    assert_eq!(state.get_profile_index(), 1);
    assert!(!state.get_profile_modified());
    assert_eq!(state.get_profile_note(), "");
    ui.snapshot("export-profile-dialog");
    let saved = export::profiles::Profiles::load(&data.join(export::profiles::FILE_NAME));
    let profile = &saved.list()[0];
    assert_eq!(profile.name, "Web & sharing");
    assert_eq!(
        profile.settings,
        export::ExportSettings {
            folder: Some(web.clone()),
            size: render_core::export::ExportSize::LongEdge(2000),
            template: "{date}-{original}".to_owned(),
            metadata: render_core::export::MetadataMode::AllExceptLocation,
            sharpening: render_core::export::OutputSharpening::screen(
                render_core::export::SharpenLevel::Standard
            ),
            ..export::ExportSettings::default()
        }
    );
    assert_eq!(
        state.get_profile_summary(),
        "2000 px, JPEG 90, Sharpen for Screen (Standard)"
    );

    // Custom values from a command choose Custom, from the level before.
    commands
        .execute("export.profile.update", &json!({ "sharpen_amount": 90 }))
        .expect("update");
    assert_eq!(state.get_sharpen_level(), 3);
    assert_eq!(
        (
            state.get_sharpen_amount(),
            state.get_sharpen_radius(),
            state.get_sharpen_threshold()
        ),
        (90.0, 0.7, 2.0)
    );
    assert_eq!(
        state.get_profile_summary(),
        "2000 px, JPEG 90, Sharpen for Screen (Custom 90%, 0.7 px, 2)"
    );
    // A Custom value with `sharpen` `off` is refused before any choice
    // changes.
    let fields = |state: &ExportState| {
        (
            state.get_size_mode(),
            state.get_long_edge(),
            state.get_template(),
            state.get_metadata_index(),
            state.get_keywords_mode(),
            (state.get_sharpen_mode(), state.get_sharpen_level()),
            state.get_example(),
            state.get_profile_modified(),
        )
    };
    let before = fields(&state);
    assert!(
        commands
            .execute(
                "export.start",
                &json!({
                    "size": "1000",
                    "template": "{original}-small",
                    "metadata": false,
                    "strip_gps": false,
                    "keywords": "leaves",
                    "sharpen": "off",
                    "sharpen_radius": 1.0,
                })
            )
            .is_err()
    );
    assert_eq!(fields(&state), before, "nothing changed");
    assert!(!export.borrow().is_running());
    commands
        .execute(
            "export.profile.update",
            &json!({ "sharpen": "screen", "sharpen_level": "standard" }),
        )
        .expect("update");
    assert_eq!(state.get_sharpen_level(), 1);
    assert_eq!(state.get_sharpen_amount(), 70.0);

    // Edited fields no longer match it until it is updated.
    state.set_quality(80);
    state.invoke_edited();
    assert!(state.get_profile_modified());
    ui.snapshot("export-profile-edited");
    assert_eq!(state.invoke_update_profile(), "");
    assert!(!state.get_profile_modified());
    state.set_quality(90);
    state.invoke_edited();
    assert!(state.get_profile_modified());
    commands
        .execute("export.profile.update", &json!({}))
        .expect("update");
    assert!(!state.get_profile_modified());

    // A second profile: names are unique, it renames, choosing one fills
    // the fields, and deleting keeps them.
    assert!(
        commands
            .execute("export.profile.save", &json!({ "name": "web & SHARING" }))
            .is_err()
    );
    assert!(state.get_profile_note().contains("already"));
    commands
        .execute("export.start", &json!({ "size": "64" }))
        .expect("start");
    finish_export(&mut ui, &export);
    state.invoke_dismiss_status();
    state.invoke_open();
    assert_eq!(
        state.get_profile_index(),
        1,
        "the profile last exported with"
    );
    assert_eq!(state.get_long_edge(), "64");
    assert!(
        state.get_profile_modified(),
        "remembered with a 64-pixel edge"
    );
    state.set_size_mode(0);
    commands
        .execute(
            "export.profile.save",
            &json!({ "name": "Print", "sharpen": "off" }),
        )
        .expect("save");
    assert_eq!(
        state.get_profile_summary(),
        "Original size, JPEG 90, No output sharpening"
    );
    commands
        .execute("export.profile.rename", &json!({ "name": "Print shop" }))
        .expect("rename");
    assert_eq!(names(&state), ["Web & sharing", "Print shop"]);
    click(&mut ui, "export.profile");
    ui.snapshot("export-profile-chooser");
    WindowInner::from_pub(app.window()).close_all_popups();
    ui.render();
    assert!(state.get_dialog_open());
    commands
        .execute("export.profile.choose", &json!({ "name": "web & sharing" }))
        .expect("choose");
    assert_eq!(state.get_size_mode(), 1);
    assert_eq!(state.get_long_edge(), "2000");
    assert_eq!(state.get_template(), "{date}-{original}");
    assert_eq!(
        (state.get_sharpen_mode(), state.get_sharpen_level()),
        (1, 1)
    );
    commands
        .execute("export.profile.choose", &json!({ "name": "Print shop" }))
        .expect("choose");
    assert_eq!(state.get_size_mode(), 0);
    assert_eq!(state.get_sharpen_mode(), 0);
    commands
        .execute("export.profile.delete", &json!({}))
        .expect("delete");
    assert_eq!(names(&state), ["Web & sharing"]);
    assert_eq!(state.get_profile_index(), 0);
    assert_eq!(state.get_size_mode(), 0, "the fields stay");
    ui.press_key(Key::Escape);
    ui.render();
    assert!(!state.get_dialog_open());
    for file in std::fs::read_dir(&web).expect("folder").flatten() {
        std::fs::remove_file(file.path()).expect("clean");
    }
    let remembered = export.borrow().settings().clone();

    // File ▸ Export with ▸ Web & sharing exports at once, no dialog.
    assert!(commands.is_enabled("export.with_profile"));
    let (at, _) = submenu_item(&mut ui, "File", "Export with", "Web & sharing");
    ui.snapshot("export-with-menu");
    ui.click(at.x, at.y);
    ui.render();
    assert!(!state.get_dialog_open());
    assert!(export.borrow().is_running());
    finish_export(&mut ui, &export);
    assert_eq!(
        state.get_progress_label(),
        "Exported 2 photos with “Web & sharing” to Web"
    );
    let mut expected = vec![named(0), named(1)];
    expected.sort();
    assert_eq!(export_files(&web), expected);
    for name in &expected {
        let image = image::open(web.join(name)).expect("jpeg");
        assert_eq!(image.width().max(image.height()), 2000, "{name}");
    }
    assert_eq!(
        export.borrow().settings(),
        &remembered,
        "Export with leaves the dialog's remembered choices"
    );
    state.invoke_dismiss_status();

    // A missing folder opens the dialog with the profile and the problem;
    // its Export creates the folder.
    std::fs::remove_dir_all(&web).expect("remove");
    commands
        .execute("export.with_profile", &json!({ "name": "Web & sharing" }))
        .expect("export with");
    ui.render();
    assert!(state.get_dialog_open());
    assert!(!export.borrow().is_running());
    assert_eq!(state.get_profile_index(), 1);
    assert!(!state.get_profile_modified());
    assert_eq!(state.get_problem(), "");
    assert!(
        state.get_folder_note().contains("“Web” is missing"),
        "{}",
        state.get_folder_note()
    );
    ui.snapshot("export-with-missing-folder");
    state.invoke_start();
    finish_export(&mut ui, &export);
    assert_eq!(export_files(&web), expected);
    state.invoke_dismiss_status();

    // A folder that cannot be written to is a problem that disables
    // Export.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let locked = workspace.join("Locked");
        std::fs::create_dir_all(&locked).expect("folder");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).expect("lock");
        let mut profiles =
            export::profiles::Profiles::load(&data.join(export::profiles::FILE_NAME));
        let mut settings = profiles.list()[0].settings.clone();
        settings.folder = Some(locked.clone());
        profiles.add("Locked", settings).expect("add");
        profiles
            .save(&data.join(export::profiles::FILE_NAME))
            .expect("save");
        export.borrow_mut().reload_profiles();
        if export::check_folder(&locked) != export::FolderCheck::Ready {
            commands
                .execute("export.with_profile", &json!({ "index": 1 }))
                .expect("export with");
            assert!(state.get_dialog_open());
            assert_eq!(state.get_profile_index(), 2);
            assert!(
                state.get_problem().contains("cannot be written"),
                "{}",
                state.get_problem()
            );
            assert!(!commands.is_enabled("export.start"));
            ui.press_key(Key::Escape);
        }
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("unlock");
    }

    // The file changed on disk since the menu was built: Export with goes
    // by the name the menu shows, never by its old position, and a
    // profile that is gone exports nothing.
    let profiles_path = data.join(export::profiles::FILE_NAME);
    let web_settings = export::profiles::Profiles::load(&profiles_path)
        .list()
        .iter()
        .find(|profile| profile.name == "Web & sharing")
        .expect("Web & sharing")
        .settings
        .clone();
    let decoy = workspace.join("Decoy");
    std::fs::create_dir_all(&decoy).expect("folder");
    let mut decoy_settings = web_settings.clone();
    decoy_settings.folder = Some(decoy.clone());
    decoy_settings.template = "decoy-{original}".to_owned();
    let mut edited = export::profiles::Profiles::default();
    edited.add("Decoy", decoy_settings).expect("add");
    edited.add("Web & sharing", web_settings).expect("add");
    edited.save(&profiles_path).expect("save");
    assert_eq!(
        names(&state)[0],
        "Web & sharing",
        "the menu is not read again yet"
    );
    for file in std::fs::read_dir(&web).expect("folder").flatten() {
        std::fs::remove_file(file.path()).expect("clean");
    }
    commands
        .execute("export.with_profile", &json!({ "index": 0 }))
        .expect("export with");
    ui.render();
    assert!(!state.get_dialog_open());
    finish_export(&mut ui, &export);
    assert_eq!(
        state.get_progress_label(),
        "Exported 2 photos with “Web & sharing” to Web"
    );
    assert_eq!(export_files(&web), expected);
    assert!(export_files(&decoy).is_empty(), "never the decoy");
    assert_eq!(names(&state), ["Decoy", "Web & sharing"], "read again");
    state.invoke_dismiss_status();
    let mut gone = export::profiles::Profiles::default();
    gone.add(
        "Decoy",
        export::profiles::Profiles::load(&profiles_path).list()[0]
            .settings
            .clone(),
    )
    .expect("add");
    gone.save(&profiles_path).expect("save");
    commands
        .execute("export.with_profile", &json!({ "index": 1 }))
        .expect("export with");
    ui.render();
    assert!(!state.get_dialog_open());
    assert!(!export.borrow().is_running());
    assert_eq!(
        state.get_progress_label(),
        "The export profile “Web & sharing” no longer exists"
    );
    assert!(export_files(&decoy).is_empty(), "nothing exported");
    assert_eq!(names(&state), ["Decoy"]);
    state.invoke_dismiss_status();

    // A file from a newer version is used but not changed.
    std::fs::write(
        data.join(export::profiles::FILE_NAME),
        r#"{"version": 2, "profiles": [{"name": "Web & sharing", "size": 2000, "format": "avif"}]}"#,
    )
    .expect("write");
    state.invoke_open();
    assert_eq!(names(&state), ["Web & sharing"]);
    assert!(state.get_profiles_read_only());
    assert!(state.get_profile_note().contains("newer"));
    assert!(
        commands
            .execute("export.profile.save", &json!({ "name": "Other" }))
            .is_err()
    );
    let kept = std::fs::read_to_string(data.join(export::profiles::FILE_NAME)).expect("read");
    assert!(kept.contains("avif"));
    ui.press_key(Key::Escape);

    export.borrow_mut().shutdown();
    library.borrow_mut().shutdown();
    drop(export);
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// One tag of an exported file as exiftool reads it, list items split;
/// `None` when exiftool is not installed.
fn exiftool_list(path: &Path, tag: &str) -> Option<Vec<String>> {
    let output = std::process::Command::new("exiftool")
        .args(["-s3", "-sep", "␞", "-charset", "iptc=UTF8"])
        .arg(format!("-{tag}"))
        .arg(path)
        .output()
        .ok()?;
    assert!(output.status.success(), "exiftool on {}", path.display());
    let text = String::from_utf8(output.stdout).expect("UTF-8");
    let text = text.trim_end_matches('\n');
    Some(if text.is_empty() {
        Vec::new()
    } else {
        text.split('␞').map(str::to_owned).collect()
    })
}

/// Export with the keyword hierarchy (#228, step 3): a Lightroom-style
/// tree, `Places › Denmark › Copenhagen` with Denmark left out of exports
/// and København a synonym, and a private `to print`, exports as the
/// design says with each Keywords choice, read back with `raw-loader` and
/// (when installed) exiftool; the choice is remembered and fits the
/// dialog.
pub(super) fn export_writes_keywords_with_their_hierarchy_or_leaves_only() {
    require_raw_fixtures!(@three);
    use serde_json::json;

    let fixtures = three_fixtures();
    let workspace = std::env::temp_dir().join(format!(
        "desktop-export-keywords-check-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    let export = export::install(&ui.app, &library, &ui.editor);
    export.borrow_mut().run_at_normal_priority();
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let state = app.global::<ExportState>();
    let commands = Rc::clone(&ui.editor.commands);
    let id = |path: &str| -> i64 {
        library
            .borrow()
            .keyword_named(path)
            .unwrap_or_else(|error| panic!("{error}"))
            .value()
    };

    ui.press_key(Key::Home);
    commands
        .execute(
            "library.keyword.assign",
            &json!({ "keywords": "Places > Denmark > Copenhagen, to print" }),
        )
        .expect("assign");
    for edit in [
        json!({ "keyword": id("Denmark"), "export": false }),
        json!({ "keyword": id("to print"), "export": false }),
        json!({ "keyword": id("Copenhagen"), "synonyms": "København" }),
    ] {
        commands
            .execute("library.keyword.edit", &edit)
            .expect("edit");
    }

    // The dialog's Keywords choice: With hierarchy by default, inside the
    // window.
    ui.shortcut(&[Key::Control, Key::Shift], 'E');
    ui.render();
    assert!(state.get_dialog_open());
    assert_eq!(state.get_title(), "Export 1 Photo");
    assert_eq!(state.get_keywords_mode(), 0);
    let choice = crate::control::widgets::find(&app, "export.keywords").expect("Keywords");
    let start = crate::control::widgets::find(&app, "export.start").expect("Export");
    let (_, y, _, height) = start.rect();
    assert!(
        y + height <= HEIGHT as f32,
        "the dialog fits: {y} + {height}"
    );
    assert!(choice.rect().1 < y);
    ui.snapshot("export-keywords-dialog");
    let out = workspace.join("out");
    export.borrow_mut().set_folder(out.clone());
    state.set_size_mode(1);
    state.set_long_edge("64".into());
    state.invoke_edited();
    state.invoke_start();
    finish_export(&mut ui, &export);
    let files = export_files(&out);
    assert_eq!(files.len(), 1, "{files:?}");
    let hierarchy = out.join(&files[0]);

    // Leaves only, from the control channel; remembered.
    state.invoke_dismiss_status();
    state.invoke_open();
    let leaves_out = workspace.join("leaves");
    std::fs::create_dir_all(&leaves_out).expect("folder");
    commands
        .execute(
            "export.choose_folder",
            &json!({ "path": leaves_out.display().to_string() }),
        )
        .expect("folder");
    assert!(
        commands
            .execute("export.start", &json!({ "keywords": "all" }))
            .is_err(),
        "an unknown choice is refused"
    );
    commands
        .execute("export.start", &json!({ "keywords": "leaves" }))
        .expect("start");
    finish_export(&mut ui, &export);
    let files = export_files(&leaves_out);
    assert_eq!(files.len(), 1, "{files:?}");
    let leaves = leaves_out.join(&files[0]);
    assert_eq!(
        export.borrow().settings().keywords,
        render_core::export::KeywordExport::LeavesOnly
    );
    assert_eq!(
        export::ExportController::new(&ui.app, Some(&catalog))
            .settings()
            .keywords,
        render_core::export::KeywordExport::LeavesOnly
    );

    for (file, subjects, paths) in [
        (
            &hierarchy,
            &["Copenhagen", "Places", "København"][..],
            &["Places"][..],
        ),
        (&leaves, &["Copenhagen"][..], &[][..]),
    ] {
        let bytes = std::fs::read(file).expect("exported");
        let read = raw_loader::read_jpeg_metadata(&bytes).embedded;
        assert_eq!(read.keywords, subjects, "{}", file.display());
        assert_eq!(read.hierarchical_keywords, paths, "{}", file.display());
        for private in [&b"Denmark"[..], b"to print"] {
            assert!(
                !bytes.windows(private.len()).any(|window| window == private),
                "{} holds {}",
                file.display(),
                String::from_utf8_lossy(private)
            );
        }
        for (tag, expected) in [
            ("XMP-dc:Subject", subjects),
            ("XMP-lr:HierarchicalSubject", paths),
            ("IPTC:Keywords", subjects),
        ] {
            match exiftool_list(file, tag) {
                Some(found) => assert_eq!(found, expected, "exiftool {tag} {}", file.display()),
                None => eprintln!("SKIPPED: exiftool is not installed"),
            }
        }
    }

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(export_checks;
    export_dialog_validates_exports_in_the_background_and_remembers,
    export_profiles_and_export_with,
    export_writes_keywords_with_their_hierarchy_or_leaves_only,
);
