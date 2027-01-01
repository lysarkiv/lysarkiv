use super::*;

const SESSION_FIXTURES: [&str; 2] = [
    "pentax-k10d-iso100.pef",
    "fujifilm-x-pro2-iso500-compressed.raf",
];

/// A folder of `count` photos: hard links to (or copies of) the fixtures.
pub(super) fn many_photos(folder: &Path, count: usize) {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    std::fs::create_dir_all(folder).expect("folder");
    for index in 0..count {
        let source = fixtures.join(SESSION_FIXTURES[index % SESSION_FIXTURES.len()]);
        let extension = source.extension().expect("extension");
        let link = folder
            .join(format!("photo-{index:03}"))
            .with_extension(extension);
        if std::fs::hard_link(&source, &link).is_err() {
            std::fs::copy(&source, &link).expect("copy");
        }
    }
}

pub(super) fn library_round_trip_keeps_the_scroll_position_and_selection() {
    require_raw_fixtures!(SESSION_FIXTURES);
    let workspace =
        std::env::temp_dir().join(format!("desktop-library-scroll-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    let folder = workspace.join("photos");
    many_photos(&folder, 40);
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&folder).expect("open");
    browse::show_grid(&ui.app, &library);
    // Rows arrive as files are found; thumbnails may still be pending.
    let deadline = Instant::now() + Duration::from_secs(60);
    while library.borrow().photos().len() < 40 {
        library.borrow_mut().drain();
        ui.render();
        assert!(Instant::now() < deadline, "discovery timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    assert!(
        state.get_content_height() > HEIGHT as f32 + 400.0,
        "scrollable"
    );

    // Scroll the grid with the wheel, away from the selected first photo.
    for _ in 0..4 {
        ui.dispatch(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(400.0, 400.0),
            delta_x: 0.0,
            delta_y: -90.0,
        });
        ui.render();
    }
    let scrolled = state.get_viewport_y();
    assert!(scrolled < -300.0, "{scrolled}");
    let visible: Vec<LibraryTile> = state
        .get_tiles()
        .iter()
        .filter(|tile| {
            let top = tile.y + scrolled;
            tile.shown && top >= 0.0 && top + state.get_cell_height() <= 600.0
        })
        .collect();
    let target = visible[visible.len() / 2].index;
    assert!(target > 0, "a photo further down the grid: {target}");
    let id = library.borrow().photos()[target as usize].id.clone();

    // Double-click it into Develop, then come back with Esc.
    state.invoke_tile_activated(target);
    ui.render();
    assert_eq!(
        state.get_viewport_y(),
        scrolled,
        "a visible photo opens in place"
    );
    assert!(!state.get_active());
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&id));
    for _ in 0..3 {
        library.borrow_mut().drain();
        ui.render();
    }
    ui.press_key(Key::Escape);
    ui.render();
    assert!(state.get_active());
    assert_eq!(state.get_viewport_y(), scrolled, "same scroll position");
    assert_eq!(library.borrow().selected_id(), Some(&id));
    assert_eq!(selected_tile(&ui.app), Some(target));
    ui.snapshot("library-3-returned");

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

const SESSION_PHOTOS: usize = 120;

/// A long Library session holds no more than [`open_files::BUDGET`]
/// descriptors and lets go of them all at the end (#180):
/// [`long_library_session`], in a process of its own so the count is the
/// session's alone.
///
/// [`open_files::BUDGET`]: crate::open_files::BUDGET
pub(super) fn a_long_library_session_stays_within_the_open_file_budget() {
    require_raw_fixtures!(SESSION_FIXTURES);
    let mut command = std::process::Command::new(std::env::current_exe().expect("the test binary"));
    command.args([
        "ui_check::long_library_session",
        "--exact",
        "--ignored",
        "--test-threads=1",
        "--nocapture",
    ]);
    let output = run_within(command, SESSION_LIMIT).unwrap_or_else(|failed| panic!("{failed}"));
    let (stdout, stderr) = (
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(output.status.success(), "{stdout}\n{stderr}");
    assert!(stdout.contains("1 passed"), "the session ran: {stdout}");
    for line in stderr
        .lines()
        .filter(|line| line.starts_with("open files:"))
    {
        eprintln!("{line}");
    }
}

/// How long the long session may take before it counts as hung (#309); it
/// takes well under a minute on a quiet machine.
const SESSION_LIMIT: Duration = Duration::from_secs(900);

/// Runs `command` to completion, or for at most `limit`: past it the child
/// is killed and the error holds what it wrote so far. The child is not
/// waited for after the kill (it may be stuck in the kernel), only polled
/// briefly.
fn run_within(
    mut command: std::process::Command,
    limit: Duration,
) -> Result<std::process::Output, String> {
    use std::io::Read;
    use std::process::Stdio;
    use std::sync::Mutex;

    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("could not start {command:?}: {error}"))?;
    let collect = |pipe: Option<Box<dyn Read + Send>>| {
        let written = Arc::new(Mutex::new(Vec::new()));
        let reader = pipe.map(|mut pipe| {
            let written = Arc::clone(&written);
            std::thread::spawn(move || {
                let mut chunk = [0u8; 8192];
                while let Ok(read @ 1..) = pipe.read(&mut chunk) {
                    written.lock().unwrap().extend_from_slice(&chunk[..read]);
                }
            })
        });
        (written, reader)
    };
    let (stdout, stdout_reader) = collect(
        child
            .stdout
            .take()
            .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
    );
    let (stderr, stderr_reader) = collect(
        child
            .stderr
            .take()
            .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
    );
    let written = |buffer: &Mutex<Vec<u8>>| buffer.lock().unwrap().clone();

    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                for reader in [stdout_reader, stderr_reader].into_iter().flatten() {
                    let _ = reader.join();
                }
                return Ok(std::process::Output {
                    status,
                    stdout: written(&stdout),
                    stderr: written(&stderr),
                });
            }
            Ok(None) if started.elapsed() < limit => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) => break,
            Err(error) => return Err(format!("could not wait for {command:?}: {error}")),
        }
    }
    let killed = child.kill();
    let gone = Instant::now() + Duration::from_secs(2);
    while Instant::now() < gone && matches!(child.try_wait(), Ok(None)) {
        std::thread::sleep(Duration::from_millis(20));
    }
    // Whatever was in flight when it died.
    std::thread::sleep(Duration::from_millis(100));
    Err(format!(
        "{command:?} ran past {limit:?} and was killed ({killed:?})\n\
         --- stdout ---\n{}\n--- stderr ---\n{}",
        String::from_utf8_lossy(&written(&stdout)),
        String::from_utf8_lossy(&written(&stderr)),
    ))
}

pub(super) fn a_hanging_child_fails_within_its_limit() {
    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", "echo started; echo trouble >&2; exec sleep 60"]);
    let started = Instant::now();
    let failed = run_within(command, Duration::from_secs(1)).expect_err("the child hangs");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
    assert!(failed.contains("ran past"), "{failed}");
    assert!(failed.contains("started"), "its stdout: {failed}");
    assert!(failed.contains("trouble"), "its stderr: {failed}");

    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", "echo done"]);
    let output = run_within(command, Duration::from_secs(30)).expect("a quick child");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "done\n");
}

/// [`SESSION_PHOTOS`] photos indexed, scrolled through, a run of them
/// opened in Develop and back, and an edit pasted onto them, which
/// develops their thumbnails; then the app shuts the Library down.
pub(super) fn long_library_session() {
    require_raw_fixtures!(SESSION_FIXTURES);
    use crate::open_files;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let Some(baseline) = open_files::count() else {
        eprintln!("open files: not counted on this platform");
        return;
    };
    let (peak, stop) = (
        Arc::new(AtomicUsize::new(baseline)),
        Arc::new(AtomicBool::new(false)),
    );
    let sampler = std::thread::spawn({
        let (peak, stop) = (peak.clone(), stop.clone());
        move || {
            while !stop.load(Ordering::Relaxed) {
                if let Some(count) = open_files::count() {
                    peak.fetch_max(count, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    });

    let workspace =
        std::env::temp_dir().join(format!("desktop-long-session-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    let folder = workspace.join("photos");
    many_photos(&folder, SESSION_PHOTOS);
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    settings_sync::install(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&folder).expect("open");
    browse::show_grid(&ui.app, &library);
    let settle = |ui: &mut Harness, what: &str, done: &dyn Fn(&LibraryController) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(300);
        loop {
            library.borrow_mut().drain();
            ui.render();
            if done(&library.borrow()) {
                return;
            }
            assert!(Instant::now() < deadline, "{what} timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    settle(&mut ui, "indexing", &|library| {
        library.photos().len() == SESSION_PHOTOS && library.is_idle()
    });
    let indexed = peak.load(Ordering::Relaxed);

    // Down the grid with the wheel, to the end.
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    for _ in 0..60 {
        ui.dispatch(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(400.0, 400.0),
            delta_x: 0.0,
            delta_y: -120.0,
        });
        library.borrow_mut().drain();
        ui.render();
    }
    assert!(state.get_viewport_y() < -1000.0, "scrolled down the grid");

    // A run of photos in Develop and back.
    for index in (0..SESSION_PHOTOS).step_by(10) {
        state.invoke_tile_activated(index as i32);
        ui.render();
        assert!(!state.get_active(), "photo {index} opens in Develop");
        for _ in 0..3 {
            library.borrow_mut().drain();
            ui.render();
        }
        ui.press_key(Key::Escape);
        ui.render();
        assert!(state.get_active(), "back to the grid");
    }

    // An edit pasted onto every photo (a dozen in an unoptimised build):
    // each thumbnail is developed, and the developed cache trimmed.
    let pasted = if cfg!(debug_assertions) {
        12
    } else {
        SESSION_PHOTOS
    };
    ui.press_key(Key::Home);
    ui.key('d');
    ui.app.set_controls_enabled(true);
    ui.app.set_loading(false);
    ui.app.invoke_focus_current();
    app.invoke_control_changed(ControlId::EXPOSURE.as_str().into(), 1.0);
    app.invoke_control_released(ControlId::EXPOSURE.as_str().into());
    ui.press_key(Key::Escape);
    ui.shortcut(&[Key::Control, Key::Shift], 'c');
    ui.press_key(Key::Return);
    let ids: Vec<_> = library.borrow().photos()[..pasted]
        .iter()
        .map(|photo| photo.id.clone())
        .collect();
    library.borrow_mut().select_ids(&ids, &ids[0]);
    ui.shortcut(&[Key::Control, Key::Shift], 'v');
    settle(&mut ui, "developing the pasted edit", &|library| {
        library.is_idle() && library.developed_count() == pasted
    });

    library.borrow_mut().shutdown();
    drop(state);
    drop((library, app, ui));
    let _ = std::fs::remove_dir_all(&workspace);
    stop.store(true, Ordering::Relaxed);
    sampler.join().expect("the sampler");
    let (peak, end) = (
        peak.load(Ordering::Relaxed),
        open_files::count().expect("the count"),
    );
    eprintln!(
        "open files: {baseline} at the start, {indexed} at most while indexing \
         {SESSION_PHOTOS} photos, {peak} at most in the whole session (budget {}), \
         {end} after shutdown",
        open_files::BUDGET
    );
    assert!(peak <= open_files::BUDGET, "peak {peak}");
    assert!(
        end <= baseline + 2,
        "held after shutdown: {end} vs {baseline}"
    );
}

/// Quitting while a folder is still indexing must not hang, and it must
/// leave the catalog consistent: every photo is either indexed, with its
/// thumbnail on disk, or still pending for the next scan.
pub(super) fn library_shutdown_during_indexing_joins_promptly_and_keeps_the_catalog_consistent() {
    require_raw_fixtures!([
        "fujifilm-gfx-50r-iso100-compressed.raf",
        "fujifilm-x-pro2-iso500-compressed.raf",
        "pentax-k10d-iso100.pef"
    ]);
    use catalog_sqlite::{Availability, IndexState, Library, PhotoFilter};

    const COPIES: usize = 16;
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace =
        std::env::temp_dir().join(format!("desktop-library-quit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    let folder = workspace.join("photos");
    std::fs::create_dir_all(&folder).expect("workspace");
    // Enough photos that the scan is still running at shutdown. Hard links
    // (or APFS clones) take no space and the indexer only reads them.
    let originals = [
        "fujifilm-gfx-50r-iso100-compressed.raf",
        "fujifilm-x-pro2-iso500-compressed.raf",
        "pentax-k10d-iso100.pef",
    ];
    for copy in 0..COPIES {
        for name in originals {
            let (source, target) = (
                fixtures.join(name),
                folder.join(format!("{copy:02}-{name}")),
            );
            if std::fs::hard_link(&source, &target).is_err() {
                std::fs::copy(&source, &target).expect("copy fixture");
            }
        }
    }
    let total = COPIES * originals.len();
    let catalog = workspace.join("catalog.sqlite3");
    let cache_dir = workspace.join("cache");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: cache_dir.clone(),
    };

    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&folder).expect("open");
    browse::show_grid(&ui.app, &library);
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        library.borrow_mut().drain();
        ui.render();
        let (count, indexed) = {
            let library = library.borrow();
            let photos = library.photos();
            let indexed = photos
                .iter()
                .any(|photo| photo.index_state == IndexState::Indexed);
            (photos.len(), indexed)
        };
        if indexed {
            assert_eq!(count, total, "the walk registered every photo");
            break;
        }
        assert!(Instant::now() < deadline, "indexing never started");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!library.borrow().is_idle(), "the scan is still running");

    // What the app does after its event loop returns.
    let started = Instant::now();
    library.borrow_mut().shutdown();
    let joined = started.elapsed();
    eprintln!("library shutdown during indexing joined in {joined:?}");
    // Each worker finishes the RAW it is on: ~0.1 s optimised, a few
    // seconds in an unoptimised test build.
    let budget = Duration::from_secs(if cfg!(debug_assertions) { 30 } else { 2 });
    assert!(joined < budget, "shutdown took {joined:?}");
    // Late wake-ups and drains after shutdown are harmless.
    library.borrow_mut().drain();
    ui.render();

    let reopened = Library::open(&catalog).expect("reopen the catalog");
    let root = reopened.recent_roots(1).expect("roots").remove(0);
    let photos = reopened
        .photos_under(&root.path, &PhotoFilter::default())
        .expect("photos");
    assert_eq!(photos.len(), total);
    let store = library_index::ThumbnailStore::new(&cache_dir);
    let (mut indexed, mut pending) = (0, 0);
    for photo in &photos {
        // A cancelled scan never takes photos offline.
        assert_eq!(photo.availability, Availability::Online, "{photo:?}");
        match photo.index_state {
            IndexState::Indexed => {
                indexed += 1;
                assert!(photo.metadata.is_some(), "{photo:?}");
                let thumbnail = photo.thumbnail.as_ref().expect("indexed with a thumbnail");
                assert!(store.contains(thumbnail), "{photo:?}");
            }
            IndexState::Pending => {
                pending += 1;
                assert!(photo.thumbnail.is_none(), "{photo:?}");
            }
            state => panic!("unexpected {state:?} for {}", photo.path.display()),
        }
    }
    eprintln!("at shutdown: {indexed} indexed, {pending} pending of {total}");
    assert!(
        indexed > 0 && pending > 0,
        "{indexed} indexed, {pending} pending"
    );
    // Thumbnails are written to a temporary file and renamed into place.
    let mut stack = vec![store.root().to_path_buf()];
    while let Some(directory) = stack.pop() {
        for entry in std::fs::read_dir(&directory).expect("cache dir") {
            let path = entry.expect("cache entry").path();
            if path.is_dir() {
                stack.push(path);
            } else {
                assert_ne!(
                    path.extension().and_then(|extension| extension.to_str()),
                    Some("tmp"),
                    "partial thumbnail {}",
                    path.display()
                );
            }
        }
    }

    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(library_session_checks;
    library_round_trip_keeps_the_scroll_position_and_selection,
    a_long_library_session_stays_within_the_open_file_budget,
    a_hanging_child_fails_within_its_limit,
    #[ignore = "run in a process of its own by a_long_library_session_stays_within_the_open_file_budget"]
    long_library_session,
    library_shutdown_during_indexing_joins_promptly_and_keeps_the_catalog_consistent,
);
