use super::*;

/// Developed thumbnails (#108): an edit in Develop, a paste onto the
/// selection, its undo and redo, and Reset All each change the grid's
/// thumbnails; an edited one matches render-core's exact render at the same
/// size, and an unedited one is the embedded thumbnail, byte for byte.
pub(super) fn developed_thumbnails_follow_edits_paste_undo_and_reset() {
    require_raw_fixtures!(@three);
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-developed-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let developed_dir = workspace.join("cache/thumbnails/developed");

    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    settings_sync::install(&ui.app, &library, &ui.editor);
    let opened = Instant::now();
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let unedited_after = opened.elapsed();
    let app = ui.app.clone_strong();
    let ids = grid_ids(&library);
    let stored = |index: usize| {
        catalog_sqlite::EditCatalog::open(&catalog)
            .expect("catalog")
            .load(&ids[index])
            .expect("load")
            .committed()
            .clone()
    };
    let unedited: Vec<_> = (0..3).map(|index| tile_pixels(&app, index)).collect();
    assert_eq!(library.borrow().developed_count(), 0, "nothing developed");
    assert!(!developed_dir.exists());
    eprintln!(
        "developed thumbnails: 3 unedited thumbnails in {} ms",
        unedited_after.as_millis()
    );

    // A strong edit in Develop: warm white balance, +1 EV, saturation
    // -100 (black and white).
    ui.press_key(Key::Home);
    ui.key('d');
    ui.app.set_controls_enabled(true);
    ui.app.set_loading(false);
    ui.app.invoke_focus_current();
    for (control, value) in [
        (ControlId::TEMPERATURE, 8000.0),
        (ControlId::EXPOSURE, 1.0),
        (ControlId::SATURATION, -100.0),
    ] {
        app.invoke_control_changed(control.as_str().into(), value);
        app.invoke_control_released(control.as_str().into());
    }
    let edit = stored(0);
    assert_eq!(edit.adjustments.color.saturation, -100.0);
    assert!(library_index::shows_develop_edits(&edit));
    ui.press_key(Key::Escape);
    assert!(app.global::<LibraryState>().get_active());
    wait_for(&mut ui, &library, "photo 0 developed", |ui, library| {
        library.developed_count() >= 1 && tile_pixels(&ui.app, 0) != unedited[0]
    });
    let (size, developed) = tile_pixels(&app, 0);
    let grey = developed
        .chunks_exact(4)
        .map(|pixel| u32::from(pixel[0].abs_diff(pixel[1]).max(pixel[1].abs_diff(pixel[2]))))
        .sum::<u32>() as f64
        / f64::from(size.0 * size.1);
    assert!(grey < 2.0, "saturation -100 is grey: {grey}");
    let (standin, standin_developed) = library.borrow_mut().thumbnail(&ids[0]).expect("stand-in");
    assert!(standin_developed);
    assert_eq!((standin.size().width, standin.size().height), size);

    // It is the exact render (a downscaled export), within the JPEG and
    // binned source's tolerance.
    let photo_path = library.borrow().photos()[0].path.clone();
    let exact = render_core::render(
        &photo_path,
        &render_core::RenderRequest {
            long_edge: Some(library_index::THUMBNAIL_LONG_EDGE),
            ..render_core::RenderRequest::for_settings(&edit).expect("valid")
        },
    )
    .expect("exact render");
    let exact_size = (exact.dimensions.width(), exact.dimensions.height());
    assert!(
        exact_size.0.abs_diff(size.0) <= 1 && exact_size.1.abs_diff(size.1) <= 1,
        "{exact_size:?} vs {size:?}"
    );
    let (mean, max) = coarse_difference(&developed, size, &exact.rgb, exact_size);
    eprintln!("developed thumbnails: vs the exact render: mean {mean:.2}, max {max:.2}");
    assert!(mean < 2.0 && max < 12.0, "mean {mean}, max {max}");
    let (_, embedded) = &unedited[0];
    let (mean, _) = coarse_difference(developed.as_slice(), size, embedded, unedited[0].0);
    assert!(mean > 10.0, "the edit shows: {mean}");

    // Paste it onto every photo: each is developed, in the background.
    ui.shortcut(&[Key::Control, Key::Shift], 'c');
    ui.press_key(Key::Return);
    ui.shortcut(&[Key::Control], 'a');
    let pasted = Instant::now();
    ui.shortcut(&[Key::Control, Key::Shift], 'v');
    let paste_returned = pasted.elapsed();
    wait_for(&mut ui, &library, "the paste developed", |ui, library| {
        library.is_idle()
            && (1..3).all(|index| tile_pixels(&ui.app, index) != unedited[index as usize])
    });
    eprintln!(
        "developed thumbnails: paste onto 2 photos returned in {} ms; thumbnails updated after {} ms",
        paste_returned.as_millis(),
        pasted.elapsed().as_millis()
    );
    assert_eq!(library.borrow().developed_count(), 3);
    let after_paste: Vec<_> = (0..3).map(|index| tile_pixels(&app, index)).collect();

    // Undo brings back the embedded thumbnails, byte for byte; redo the
    // developed ones, rendered once.
    ui.shortcut(&[Key::Control], 'z');
    wait_for(&mut ui, &library, "the undo", |ui, _| {
        (1..3).all(|index| tile_pixels(&ui.app, index) == unedited[index as usize])
    });
    assert_eq!(
        tile_pixels(&app, 0),
        after_paste[0],
        "photo 0 kept its edit"
    );
    ui.shortcut(&[Key::Control, Key::Shift], 'z');
    wait_for(&mut ui, &library, "the redo", |ui, _| {
        (0..3).all(|index| tile_pixels(&ui.app, index) == after_paste[index as usize])
    });
    assert_eq!(
        library.borrow().developed_count(),
        3,
        "nothing rendered again"
    );

    // A new controller (a relaunch) reads them from the cache.
    library.borrow_mut().shutdown();
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    settings_sync::install(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for(&mut ui, &library, "the cached thumbnails", |ui, library| {
        library.is_idle()
            && (0..3).all(|index| tile_pixels(&ui.app, index) == after_paste[index as usize])
    });
    assert_eq!(library.borrow().developed_count(), 0, "read from the cache");
    let cached = std::fs::read_dir(&developed_dir)
        .map(|shards| shards.count())
        .unwrap_or_default();
    assert!(cached > 0);

    // Reset All: every photo is unedited again, byte for byte.
    ui.shortcut(&[Key::Control], 'a');
    ui.shortcut(&[Key::Control, Key::Shift], 'r');
    wait_for(&mut ui, &library, "Reset All", |ui, _| {
        (0..3).all(|index| tile_pixels(&ui.app, index) == unedited[index as usize])
    });

    // A keystone alone is the framed embedded thumbnail (#87), not
    // developed.
    let mut keystone = develop_settings::Adjustments::default();
    keystone.geometry.perspective_vertical = -40.0;
    let transfer =
        develop_settings::SettingsTransfer::new(keystone, [develop_settings::Section::Geometry]);
    library
        .borrow_mut()
        .paste_settings(&ids[..1], &transfer, "Paste Settings")
        .expect("paste");
    wait_for(&mut ui, &library, "the keystone", |ui, library| {
        library.is_idle() && tile_pixels(&ui.app, 0) != unedited[0]
    });
    assert_eq!(
        library.borrow().developed_count(),
        0,
        "framed, not developed"
    );

    // Sharpening alone (#127) is a develop edit: the thumbnail is developed.
    let before_sharpen = tile_pixels(&app, 1);
    let mut sharpen = develop_settings::Adjustments::default();
    sharpen.detail.sharpen_amount = 100.0;
    let transfer =
        develop_settings::SettingsTransfer::new(sharpen, [develop_settings::Section::Detail]);
    library
        .borrow_mut()
        .paste_settings(&ids[1..2], &transfer, "Paste Settings")
        .expect("paste");
    wait_for(&mut ui, &library, "the sharpening", |_, library| {
        library.is_idle() && library.developed_count() == 1
    });
    assert_ne!(tile_pixels(&app, 1), before_sharpen, "sharpened");
    assert!(
        library
            .borrow_mut()
            .thumbnail(&ids[1])
            .expect("thumbnail")
            .1
    );

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The system may empty the thumbnail cache at any time: an archive
/// reopened without it fills its grid again from the originals, with no
/// folder scan, while a thumbnail file that is there but corrupt still
/// shows as unreadable.
#[test]
fn missing_thumbnails_are_made_again_without_a_scan() {
    require_raw_fixtures!(@three);
    crate::assert_test_mode();
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-rebuild-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let cache = workspace.join("cache");
    let paths = || library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: cache.clone(),
    };

    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths());
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let before: Vec<_> = (0..3).map(|index| tile_pixels(&ui.app, index)).collect();
    let store = library_index::ThumbnailStore::new(&cache);
    let files: Vec<PathBuf> = library
        .borrow()
        .whole_photos()
        .iter()
        .map(|photo| store.entry_path(photo.thumbnail.as_ref().expect("a thumbnail")))
        .collect();
    library.borrow_mut().shutdown();
    drop(library);

    // The cache is emptied, but for one file that is there and corrupt.
    let corrupt = std::fs::read(&files[2]).expect("thumbnail");
    std::fs::remove_dir_all(&cache).expect("empty the cache");
    std::fs::create_dir_all(files[2].parent().unwrap()).expect("shard");
    std::fs::write(&files[2], vec![0xA5; corrupt.len()]).expect("corrupt");

    let library = super::test_library(&ui, paths());
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library
        .borrow_mut()
        .show_source(library::Source::All)
        .expect("All Photos");
    browse::show_grid(&ui.app, &library);
    wait_for(
        &mut ui,
        &library,
        "the thumbnails made again",
        |ui, library| {
            library.is_idle()
                && (0..2).all(|index| tile_pixels(&ui.app, index) == before[index as usize])
        },
    );
    assert!(files[..2].iter().all(|file| file.is_file()));
    assert!(
        !tile_at(&ui.app, 2).has_image,
        "a corrupt file is not made again"
    );
    assert_eq!(
        std::fs::read(&files[2]).expect("left alone"),
        vec![0xA5; corrupt.len()]
    );
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Thumbnails gone from the cache are made again for photos that are not on
/// screen too (#520), while their files can be read.
#[test]
fn missing_thumbnails_off_screen_are_made_again() {
    require_raw_fixtures!(@three);
    crate::assert_test_mode();
    let fixtures = three_fixtures();
    let workspace = std::env::temp_dir().join(format!(
        "desktop-rebuild-off-screen-check-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let cache = workspace.join("cache");
    let paths = || library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: cache.clone(),
    };

    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths());
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let store = library_index::ThumbnailStore::new(&cache);
    let files: Vec<PathBuf> = library
        .borrow()
        .whole_photos()
        .iter()
        .map(|photo| store.entry_path(photo.thumbnail.as_ref().expect("a thumbnail")))
        .collect();
    library.borrow_mut().shutdown();
    drop(library);
    std::fs::remove_dir_all(&cache).expect("empty the cache");

    // No grid on screen: no cell asks for a thumbnail.
    let library = super::test_library(&ui, paths());
    library
        .borrow_mut()
        .show_source(library::Source::All)
        .expect("All Photos");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !files.iter().all(|file| file.is_file()) {
        assert!(
            std::time::Instant::now() < deadline,
            "thumbnails off screen were not made again"
        );
        library.borrow_mut().drain();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// A thumbnail found gone while its photo's drive is away is not shown
/// unreadable for good: once the drive is back, it is made again.
#[test]
fn a_missing_thumbnail_is_made_once_its_drive_is_back() {
    require_raw_fixtures!(@three);
    crate::assert_test_mode();
    let workspace =
        std::env::temp_dir().join(format!("desktop-rebuild-away-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    // A folder of its own: the shared fixtures stay where other checks
    // read them while this one is "unplugged".
    let fixtures = own_fixtures(&workspace);
    let catalog = workspace.join("catalog.sqlite3");
    let cache = workspace.join("cache");
    let paths = || library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: cache.clone(),
    };

    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths());
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let before: Vec<_> = (0..3).map(|index| tile_pixels(&ui.app, index)).collect();
    let volume = library.borrow().photos()[0].volume;
    library.borrow_mut().shutdown();
    drop(library);

    // The cache is emptied while the drive is away (not yet noticed).
    std::fs::remove_dir_all(&cache).expect("empty the cache");
    let away = fixtures.with_extension("away");
    std::fs::rename(&fixtures, &away).expect("unplug");
    let library = super::test_library(&ui, paths());
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library
        .borrow_mut()
        .show_source(library::Source::All)
        .expect("All Photos");
    browse::show_grid(&ui.app, &library);
    wait_for(&mut ui, &library, "the drive's volume", |_, library| {
        library.is_idle()
            && library
                .volume_statuses()
                .iter()
                .any(|status| status.volume.id == volume)
    });
    assert!(
        (0..3).all(|index| !tile_at(&ui.app, index).has_image),
        "nothing to show while the drive is away"
    );

    // The drive goes away and comes back.
    std::fs::rename(&away, &fixtures).expect("plug in");
    for state in [
        catalog_sqlite::VolumeState::Offline,
        catalog_sqlite::VolumeState::Online,
    ] {
        let mut volumes = library.borrow().volume_statuses().to_vec();
        for status in &mut volumes {
            if status.volume.id == volume {
                status.volume.state = state;
            }
        }
        let online = state == catalog_sqlite::VolumeState::Online;
        library
            .borrow_mut()
            .inject_volume_events(vec![library_index::VolumeEvent::Volumes {
                volumes,
                came_online: if online { vec![volume] } else { Vec::new() },
                went_offline: if online { Vec::new() } else { vec![volume] },
            }]);
        ui.render();
    }
    wait_for(&mut ui, &library, "the thumbnails back", |ui, library| {
        library.is_idle()
            && (0..3).all(|index| tile_pixels(&ui.app, index) == before[index as usize])
    });
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Opening an indexed folder whose thumbnails are all there never holds
/// developed thumbnails back: only thumbnails being made hold them.
#[test]
fn an_indexed_folder_with_its_thumbnails_never_holds_developed_looks() {
    require_raw_fixtures!(@three);
    crate::assert_test_mode();
    let workspace = std::env::temp_dir().join(format!("desktop-hold-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    // Copies of its own: a link another check makes to the shared files
    // changes them (their ctime), so they would be indexed again.
    let fixtures = own_fixtures(&workspace);
    let catalog = workspace.join("catalog.sqlite3");
    let paths = || library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths());
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let ids = grid_ids(&library);
    let mut edit = develop_settings::Adjustments::default();
    edit.light.exposure_ev = 0.7;
    let transfer =
        develop_settings::SettingsTransfer::new(edit, [develop_settings::Section::Light]);
    library
        .borrow_mut()
        .paste_settings(&ids, &transfer, "Paste Settings")
        .expect("paste");
    wait_for(
        &mut ui,
        &library,
        "the developed thumbnails",
        |_, library| library.is_idle() && library.developed_count() == 3,
    );
    library.borrow_mut().shutdown();
    drop(library);

    let library = super::test_library(&ui, paths());
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    browse::show_grid(&ui.app, &library);
    let held = std::cell::Cell::new(false);
    let opened = Instant::now();
    library
        .borrow_mut()
        .open_folder(&fixtures)
        .expect("open again");
    wait_for(&mut ui, &library, "the folder shown", |ui, library| {
        held.set(held.get() || library.holds_developed());
        library.is_idle()
            && opened.elapsed() > Duration::from_millis(300)
            && (0..3).all(|index| tile_at(&ui.app, index).has_image)
    });
    assert!(!held.get(), "developed thumbnails were held back");
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Copies of the three fixtures in `workspace/photos` (clones where the
/// file system can, never links).
fn own_fixtures(workspace: &Path) -> PathBuf {
    let fixtures = workspace.join("photos");
    std::fs::create_dir_all(&fixtures).expect("workspace");
    for entry in std::fs::read_dir(three_fixtures()).expect("fixtures") {
        let path = entry.expect("fixture").path();
        std::fs::copy(&path, fixtures.join(path.file_name().expect("a name")))
            .expect("copy a fixture");
    }
    fixtures
}

/// The mean and largest difference of 16 × 16 cell averages of two images
/// (RGBA or RGB, of about the same size), per channel in 8-bit steps.
fn coarse_difference(a: &[u8], a_size: (u32, u32), b: &[u8], b_size: (u32, u32)) -> (f64, f64) {
    const CELLS: u32 = 16;
    let cells = |pixels: &[u8], (width, height): (u32, u32)| {
        let channels = pixels.len() / (width * height) as usize;
        let mut sums = vec![[0.0_f64; 4]; (CELLS * CELLS) as usize];
        for y in 0..height {
            for x in 0..width {
                let cell = ((y * CELLS / height) * CELLS + x * CELLS / width) as usize;
                let at = (y * width + x) as usize * channels;
                for channel in 0..3 {
                    sums[cell][channel] += f64::from(pixels[at + channel]);
                }
                sums[cell][3] += 1.0;
            }
        }
        sums.into_iter()
            .map(|sum| [sum[0] / sum[3], sum[1] / sum[3], sum[2] / sum[3]])
            .collect::<Vec<_>>()
    };
    let (a, b) = (cells(a, a_size), cells(b, b_size));
    let differences: Vec<f64> = a
        .iter()
        .zip(&b)
        .flat_map(|(a, b)| (0..3).map(move |channel| (a[channel] - b[channel]).abs()))
        .collect();
    let mean = differences.iter().sum::<f64>() / differences.len() as f64;
    (mean, differences.into_iter().fold(0.0, f64::max))
}

legacy_checks!(thumbnail_checks;
    developed_thumbnails_follow_edits_paste_undo_and_reset,
);
