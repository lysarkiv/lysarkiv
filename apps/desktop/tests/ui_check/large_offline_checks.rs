//! A large Lightroom import on a share that is not mounted (#518): about
//! 105,000 offline photos in nested folders, plus a few on disk.
//! `large_offline_bench` measures the import, the background work after
//! it, and opening the big folder with its subfolders.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use lightroom_import::synthetic;
use serde_json::{Value, json};
use slint::ComponentHandle;

use super::Harness;
use crate::library::{self, LibraryController};
use crate::lightroom;
use crate::{LightroomState, install_library};

/// This process's CPU time so far, from `ps`.
fn cpu_time() -> Duration {
    let output = std::process::Command::new("ps")
        .args(["-o", "cputime=", "-p", &std::process::id().to_string()])
        .output()
        .expect("ps");
    let text = String::from_utf8_lossy(&output.stdout);
    let mut seconds = 0.0;
    for part in text.trim().split(':') {
        seconds = seconds * 60.0 + part.parse::<f64>().unwrap_or(0.0);
    }
    Duration::from_secs_f64(seconds)
}

/// The heap in use, in bytes: what is allocated now, not what the
/// allocator keeps for later.
fn heap_in_use() -> f64 {
    let mut stats = libc::malloc_statistics_t {
        blocks_in_use: 0,
        size_in_use: 0,
        max_size_in_use: 0,
        size_allocated: 0,
    };
    // SAFETY: a null zone asks for every zone's totals, written to `stats`.
    unsafe { libc::malloc_zone_statistics(std::ptr::null_mut(), &mut stats) };
    stats.size_in_use as f64
}

/// This process's memory: the heap in use and the resident size, in MB.
fn memory() -> String {
    let output = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .expect("ps");
    let rss: f64 = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .unwrap_or(0.0);
    format!(
        "heap in use {:.0} MB, resident {:.0} MB",
        heap_in_use() / 1e6,
        rss / 1e3
    )
}

fn sidebar_row(library: &LibraryController, kind: &str, name: &str) -> Option<Value> {
    library.inspect_collections()["sidebar"]["rows"]
        .as_array()?
        .iter()
        .find(|row| {
            row["kind"].as_str().is_some_and(|k| k.starts_with(kind)) && row["name"] == name
        })
        .cloned()
}

/// `cargo test --release -p lysarkiv --test checks large_offline_bench --
/// --ignored --nocapture`; `LYSARKIV_LARGE_OFFLINE` sets the photo count
/// and `LYSARKIV_LARGE_CAPTIONS=1` gives every photo its own caption.
#[test]
#[ignore = "a benchmark: about a minute"]
fn large_offline_bench() {
    let offline: usize = lysarkiv_env::var("LYSARKIV_LARGE_OFFLINE")
        .and_then(|value| value.parse().ok())
        .unwrap_or(105_000);
    let workspace = PathBuf::from("/tmp").join(format!("lysarkiv518-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let started = Instant::now();
    let fixture = synthetic::create_offline_large(&workspace.join("lightroom"), offline, 91)
        .expect("fixture");
    eprintln!(
        "bench518: fixture in {:.1} s",
        started.elapsed().as_secs_f64()
    );
    // LYSARKIV_LARGE_CAPTIONS=1: a different caption on every photo, as real
    // archives have more different descriptive metadata than the fixture's
    // few keywords.
    if lysarkiv_env::var("LYSARKIV_LARGE_CAPTIONS").is_some_and(|value| value == "1") {
        let raw = rusqlite::Connection::open(&fixture.catalog).expect("lrcat");
        raw.execute(
            "INSERT INTO AgLibraryIPTC (caption, copyright, image)
             SELECT 'Frame ' || id_local || ' of the harbour walk', 'Studio', id_local
             FROM Adobe_images",
            [],
        )
        .expect("captions");
    }

    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    let installed = install_library(&ui.app, &library, &ui.editor);
    let controller = Rc::clone(&installed.lightroom);
    let app = ui.app.clone_strong();
    let state = app.global::<LightroomState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let wait = |ui: &mut Harness| {
        let applied = controller.borrow_mut().wait();
        lightroom::finish(&controller, &library, applied);
        ui.render();
    };
    let started = Instant::now();
    run(
        "lightroom.open",
        json!({"path": fixture.catalog.display().to_string()}),
    )
    .expect("open the catalog");
    wait(&mut ui);
    assert!(state.get_has_report(), "{}", state.get_problem());
    eprintln!(
        "bench518: dry run in {:.1} s",
        started.elapsed().as_secs_f64()
    );
    let started = Instant::now();
    run("lightroom.import", Value::Null).expect("import");
    wait(&mut ui);
    eprintln!(
        "bench518: import in {:.1} s",
        started.elapsed().as_secs_f64()
    );

    // After the import: what keeps working, and for how long.
    let settle = |ui: &mut Harness, library: &RefCell<LibraryController>, seconds: u64| {
        let started = Instant::now();
        let cpu = cpu_time();
        let recounts = library.borrow().smart_recounts();
        let made = library
            .borrow()
            .lightroom_thumbnail_progress()
            .map_or(0, |progress| progress.made);
        let mut ui_time = Duration::ZERO;
        while started.elapsed() < Duration::from_secs(seconds) {
            let frame = Instant::now();
            library.borrow_mut().drain();
            ui.render();
            ui_time += frame.elapsed();
            std::thread::sleep(Duration::from_millis(16));
        }
        let progress = library.borrow().lightroom_thumbnail_progress();
        let cpu = (cpu_time() - cpu).as_secs_f64() / started.elapsed().as_secs_f64();
        eprintln!(
            "bench518: {seconds} s: app CPU {:.0} % of one core, {} smart recounts, {} thumbnails made ({:?}), UI thread busy {} ms, status {:?}, header {:?}",
            cpu * 100.0,
            library.borrow().smart_recounts() - recounts,
            progress.as_ref().map_or(0, |progress| progress.made) - made,
            progress,
            ui_time.as_millis(),
            app.global::<crate::LibraryState>().get_status_label(),
            app.global::<crate::LibraryState>().get_background_work(),
        );
    };
    settle(&mut ui, &library, 20);
    if let Some(keep) = lysarkiv_env::var_os("LYSARKIV_KEEP_CATALOG") {
        std::fs::copy(&catalog, keep).expect("keep the catalog");
    }

    // Open the big folder with its subfolders.
    let archive = sidebar_row(&library.borrow(), "folder", "Archive").expect("Archive");
    let key = archive["key"].as_str().expect("key").to_owned();
    let sampler = lysarkiv_env::var_os("LYSARKIV_SAMPLE").map(|out| {
        let child = std::process::Command::new("sample")
            .args([
                &std::process::id().to_string(),
                "4",
                "1",
                "-mayDie",
                "-file",
            ])
            .arg(out)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("sample");
        std::thread::sleep(Duration::from_millis(500));
        child
    });
    eprintln!("bench518: before opening Archive: {}", memory());
    let opened = Instant::now();
    super::click_id(&mut ui, &format!("sidebar.{key}"));
    let clicked = opened.elapsed();
    let mut first_tiles = None;
    let mut first_images = None;
    let deadline = opened + Duration::from_secs(60);
    while Instant::now() < deadline && first_images.is_none() {
        library.borrow_mut().drain();
        ui.render();
        let tiles = ui.app.global::<crate::LibraryState>().get_tiles();
        if first_tiles.is_none() && slint::Model::iter(&tiles).any(|tile| tile.shown) {
            first_tiles = Some(opened.elapsed());
        }
        if slint::Model::iter(&tiles).any(|tile| tile.shown && tile.has_image) {
            first_images = Some(opened.elapsed());
        }
        std::thread::sleep(Duration::from_millis(4));
    }
    eprintln!(
        "bench518: opened Archive ({} photos): click returned after {} ms, tiles after {:?}, first thumbnail after {:?}",
        library.borrow().photos().len(),
        clicked.as_millis(),
        first_tiles.map(|took| took.as_millis()),
        first_images.map(|took| took.as_millis()),
    );
    while Instant::now() < deadline && library.borrow().reading_folder() {
        library.borrow_mut().drain();
        ui.render();
        std::thread::sleep(Duration::from_millis(4));
    }
    eprintln!(
        "bench518: whole folder ({} photos) after {} ms, {}",
        library.borrow().photos().len(),
        opened.elapsed().as_millis(),
        memory()
    );
    if let Some(mut sampler) = sampler {
        let _ = sampler.wait();
    }
    settle(&mut ui, &library, 20);
    eprintln!("bench518: settled: {}", memory());

    // Scroll through the folder a screen at a time, then back to the top.
    let (width, height) = (1200.0, 800.0);
    let started = Instant::now();
    let mut ui_time = Duration::ZERO;
    let mut slowest = Duration::ZERO;
    let mut scroll = 0.0;
    let end = 1.0e9;
    let screens = 400;
    for step in 0..=screens {
        scroll = if step == screens {
            end
        } else {
            scroll + height
        };
        let frame = Instant::now();
        library.borrow_mut().viewport_changed(width, height, scroll);
        library.borrow_mut().drain();
        let took = frame.elapsed();
        ui_time += took;
        slowest = slowest.max(took);
    }
    eprintln!(
        "bench518: scrolled {screens} screens and to the end in {} ms (UI thread {} ms, slowest step {} ms): {}",
        started.elapsed().as_millis(),
        ui_time.as_millis(),
        slowest.as_millis(),
        memory()
    );
    let frame = Instant::now();
    library.borrow_mut().viewport_changed(width, height, 0.0);
    library.borrow_mut().drain();
    eprintln!(
        "bench518: back to the top in {} ms: {}",
        frame.elapsed().as_millis(),
        memory()
    );

    // Select all, then read what an export of them reads before its
    // dialog shows: their capture facts. Their whole rows for comparison.
    library.borrow_mut().select_all();
    let started = Instant::now();
    let ids: Vec<_> = library
        .borrow()
        .selected_cell_ids()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    let facts = library.borrow().capture_facts(&ids).len();
    eprintln!(
        "bench518: capture facts of {} selected photos ({facts} known) in {} ms",
        ids.len(),
        started.elapsed().as_millis()
    );
    let started = Instant::now();
    let whole = library.borrow().whole_photos().len();
    eprintln!(
        "bench518: whole rows of {whole} photos in {} ms",
        started.elapsed().as_millis()
    );

    // All the Lightroom thumbnail task holds, there since the import: its
    // queue, the preview index, its catalog connection and its sets (#520).
    let queued = library
        .borrow()
        .lightroom_thumbnail_progress()
        .map_or(0, |progress| progress.queued);
    let before = heap_in_use();
    library.borrow_mut().stop_lightroom_thumbnails();
    let held = before - heap_in_use();
    eprintln!(
        "bench518: Lightroom thumbnail task with {queued} queued held {:.1} MB",
        held / 1e6
    );

    installed.shutdown();
    library.borrow_mut().shutdown();

    // The Lightroom thumbnail task's work list and the preview index it
    // looks the photos up in (#520), read once every thread has stopped so
    // nothing else changes the heap. The smallest of three reads is kept.
    let db = catalog_sqlite::Library::open(&catalog).expect("catalog");
    let (mut work_bytes, mut index_bytes) = (f64::MAX, f64::MAX);
    let (mut photos, mut images) = (0, 0);
    for _ in 0..3 {
        let before = heap_in_use();
        let work = db.lightroom_thumbnail_work().expect("work");
        let listed = heap_in_use();
        let index = lightroom_import::previews::PreviewIndex::read(&fixture.catalog);
        work_bytes = work_bytes.min(listed - before);
        index_bytes = index_bytes.min(heap_in_use() - listed);
        (photos, images) = (work.len(), index.len());
    }
    eprintln!(
        "bench518: Lightroom thumbnail work list of {photos} photos {:.1} MB, preview index of {images} {:.1} MB",
        work_bytes / 1e6,
        index_bytes / 1e6,
    );
    // Each photo had its own copy of the catalog path: about 230 bytes a
    // photo. Small fixtures are left out, as fixed costs count too much
    // there. The index has no limit: the heap it shows moves by several MB
    // between reads of the same index (17 to 24 MB as a sorted list, 23 to
    // 26 MB as a map), more than the change.
    if offline >= 50_000 {
        let per_photo = work_bytes / photos as f64;
        assert!(
            per_photo < 185.0,
            "the Lightroom thumbnail work list holds {per_photo:.0} bytes a photo"
        );
    }
    drop(db);

    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Imports `offline` photos from the large fixture and waits until the
/// window is quiet but for the Lightroom thumbnails.
fn imported(
    name: &str,
    offline: usize,
) -> (
    Harness,
    Rc<RefCell<LibraryController>>,
    crate::Installed,
    synthetic::LargeOfflineFixture,
    PathBuf,
) {
    let workspace =
        PathBuf::from("/tmp").join(format!("lysarkiv518-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let fixture =
        synthetic::create_offline_large(&workspace.join("lightroom"), offline, 0).expect("fixture");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog,
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&paths.catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    let installed = install_library(&ui.app, &library, &ui.editor);
    let controller = Rc::clone(&installed.lightroom);
    let commands = Rc::clone(&ui.editor.commands);
    for (id, params) in [
        (
            "lightroom.open",
            json!({"path": fixture.catalog.display().to_string()}),
        ),
        ("lightroom.import", Value::Null),
    ] {
        commands.execute(id, &params).expect(id);
        let applied = controller.borrow_mut().wait();
        lightroom::finish(&controller, &library, applied);
        ui.render();
    }
    (ui, library, installed, fixture, workspace)
}

fn pump(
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

#[test]
fn lightroom_thumbnails_leave_smart_counts_alone_and_an_edit_counts_once() {
    let (mut ui, library, installed, _fixture, workspace) = imported("smart", 1_000);
    let made = |library: &LibraryController| {
        library
            .lightroom_thumbnail_progress()
            .map_or(0, |progress| progress.made)
    };
    // Quiet first: the import's own changes counted.
    let quiet_since = std::cell::Cell::new((Instant::now(), library.borrow().smart_recounts()));
    pump(&mut ui, &library, "quiet smart counts", |library| {
        let recounts = library.smart_recounts();
        if recounts != quiet_since.get().1 || !library.smart_counts_settled() {
            quiet_since.set((Instant::now(), recounts));
        }
        quiet_since.get().0.elapsed() > Duration::from_secs(1) && made(library) > 0
    });
    let (recounts, before) = (library.borrow().smart_recounts(), made(&library.borrow()));
    pump(&mut ui, &library, "several thumbnail batches", |library| {
        made(library) >= before + 64
    });
    // A poll and a recount gap later, still none.
    let waited = Instant::now();
    pump(&mut ui, &library, "a second", |_| {
        waited.elapsed() > Duration::from_secs(1)
    });
    assert_eq!(
        library.borrow().smart_recounts(),
        recounts,
        "thumbnails are no change to rules"
    );

    let archive = sidebar_row(&library.borrow(), "folder", "Archive").expect("Archive");
    super::click_id(
        &mut ui,
        &format!("sidebar.{}", archive["key"].as_str().expect("key")),
    );
    pump(&mut ui, &library, "the folder", |library| {
        !library.reading_folder()
    });
    let recounts = library.borrow().smart_recounts();
    ui.editor
        .commands
        .execute("cull.rate", &json!({"stars": 5}))
        .expect("rate");
    pump(&mut ui, &library, "the recount", |library| {
        library.smart_recounts() > recounts && library.smart_counts_settled()
    });
    let waited = Instant::now();
    pump(&mut ui, &library, "a second", |_| {
        waited.elapsed() > Duration::from_secs(1)
    });
    assert_eq!(library.borrow().smart_recounts(), recounts + 1);

    // The header says what keeps the computer busy.
    let work = |ui: &Harness| {
        ui.app
            .global::<crate::LibraryState>()
            .get_background_work()
            .to_string()
    };
    let shown = work(&ui);
    assert!(
        shown.starts_with("Making thumbnails from Lightroom previews: ")
            && shown.ends_with(" of 1,000"),
        "{shown}"
    );

    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn a_large_folder_shows_its_first_photos_and_a_newer_click_wins() {
    let (mut ui, library, installed, fixture, workspace) = imported("open", 1_000);
    let archive = PathBuf::from(fixture.offline_root.trim_end_matches('/'));
    let second = archive.join(&fixture.folders[1]);
    library.borrow_mut().browse_folder(&archive).expect("open");
    // At once: the first photos, the rest on their way.
    assert_eq!(library.borrow().photos().len(), 400);
    assert!(library.borrow().reading_folder());
    let status = ui.app.global::<crate::LibraryState>().get_status_label();
    assert!(status.starts_with("Reading photos…"), "{status}");
    // Another folder before the first is read: only its photos show.
    library
        .borrow_mut()
        .browse_folder(&second)
        .expect("open the second");
    pump(&mut ui, &library, "the second folder", |library| {
        !library.reading_folder() && library.is_idle()
    });
    let library_ref = library.borrow();
    let photos = library_ref.photos();
    assert_eq!(photos.len(), 400);
    assert!(photos.iter().all(|photo| photo.path.starts_with(&second)));
    drop(library_ref);
    // The whole folder, read in the background.
    library
        .borrow_mut()
        .browse_folder(&archive)
        .expect("open again");
    pump(&mut ui, &library, "the whole folder", |library| {
        !library.reading_folder() && library.is_idle()
    });
    assert_eq!(library.borrow().photos().len(), 1_000);

    // Back can restore a selection beyond the first batch, even offline.
    let late = library.borrow().photos()[900].id.clone();
    library.borrow_mut().select_id(&late);
    let before = library.borrow().grid_place().unwrap();
    let commands = std::rc::Rc::clone(&ui.editor.commands);
    commands
        .execute("library.source", &json!({"kind": "quick"}))
        .unwrap();
    commands.execute("library.back", &json!({})).unwrap();
    assert!(library.borrow().reading_folder());
    pump(&mut ui, &library, "the restored folder", |library| {
        !library.reading_folder()
    });
    let restored = library.borrow().grid_place().unwrap();
    assert_eq!(restored.current, before.current);
    assert_eq!(restored.selection, before.selection);
    assert_eq!(restored.top, before.top);

    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn the_header_says_thumbnails_are_being_made_until_they_are_done() {
    let (mut ui, library, installed, _fixture, workspace) = imported("work", 40);
    let work = |ui: &Harness| {
        ui.app
            .global::<crate::LibraryState>()
            .get_background_work()
            .to_string()
    };
    pump(&mut ui, &library, "the work", |library| {
        !library.background_work().is_empty()
    });
    let shown = work(&ui);
    assert!(
        shown.starts_with("Making thumbnails from Lightroom previews: ")
            && shown.ends_with(" of 40"),
        "{shown}"
    );
    pump(&mut ui, &library, "every thumbnail", |library| {
        library.background_work().is_empty()
    });
    // The work can end between the drain and the look above: the next
    // drain clears the header.
    pump(&mut ui, &library, "the header", |_| true);
    assert_eq!(work(&ui), "");

    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// While the grid scrolls, the offline photos one screen ahead of it get
/// their thumbnails from Lightroom's previews right after the ones on
/// screen, nearest first, in whichever direction it scrolls.
#[test]
fn thumbnails_are_made_a_little_ahead_of_scrolling() {
    let (mut ui, library, installed, fixture, workspace) = imported("ahead", 1_000);
    let archive = PathBuf::from(fixture.offline_root.trim_end_matches('/'));
    library.borrow_mut().browse_folder(&archive).expect("open");
    pump(&mut ui, &library, "the folder", |library| {
        !library.reading_folder() && library.is_idle()
    });
    // What was asked for, as grid positions, and the tiles on screen.
    let asked = |ui: &Harness| {
        let library = library.borrow();
        let photos = library.photos();
        let order: Vec<usize> = library
            .prioritized_photos()
            .iter()
            .map(|id| {
                photos
                    .iter()
                    .position(|photo| photo.id == *id)
                    .expect("in the grid")
            })
            .collect();
        let tiles = ui.app.global::<crate::LibraryState>().get_tiles();
        let shown: Vec<usize> = slint::Model::iter(&tiles)
            .filter(|tile| tile.shown)
            .map(|tile| tile.index as usize)
            .collect();
        let first = *shown.iter().min().expect("tiles");
        let last = *shown.iter().max().expect("tiles");
        (order, first..=last, shown.len())
    };
    library.borrow_mut().viewport_changed(1_120.0, 700.0, 0.0);
    library
        .borrow_mut()
        .viewport_changed(1_120.0, 700.0, 4_000.0);
    ui.render();
    let (order, shown, count) = asked(&ui);
    let ahead = order.iter().position(|index| !shown.contains(index));
    let ahead = ahead.expect("photos ahead");
    assert!(order[..ahead].iter().all(|index| shown.contains(index)));
    assert!(
        order[ahead..].iter().all(|index| index > shown.end()),
        "{order:?}"
    );
    assert!(order[ahead..].windows(2).all(|pair| pair[0] < pair[1]));
    assert!(order.len() - ahead <= count, "a screen at most: {order:?}");

    library
        .borrow_mut()
        .viewport_changed(1_120.0, 700.0, 2_000.0);
    ui.render();
    let (order, shown, count) = asked(&ui);
    let ahead = order.iter().position(|index| !shown.contains(index));
    let ahead = ahead.expect("photos ahead");
    assert!(order[..ahead].iter().all(|index| shown.contains(index)));
    assert!(
        order[ahead..].iter().all(|index| index < shown.start()),
        "{order:?}"
    );
    assert!(order[ahead..].windows(2).all(|pair| pair[0] > pair[1]));
    assert!(order.len() - ahead <= count, "a screen at most: {order:?}");

    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Holds the folder workers this thread starts after they have read,
/// until the guard goes.
struct HeldFolderReads(std::sync::Arc<crate::worker::Hooks>);

impl HeldFolderReads {
    fn new() -> Self {
        use std::sync::atomic::Ordering;
        let hooks = crate::worker::hooks();
        hooks.hold_from.store(1, Ordering::Release);
        hooks.hold.store(true, Ordering::Release);
        Self(hooks)
    }
}

impl Drop for HeldFolderReads {
    fn drop(&mut self) {
        self.0
            .hold
            .store(false, std::sync::atomic::Ordering::Release);
    }
}

/// A thumbnail from Lightroom's preview made while the folder's photos are
/// read is newer than the worker's copy of the row: it stays once the
/// worker's list comes in, rather than the tile going blank. (The scan's
/// snapshot keeps it the same way.)
#[test]
fn thumbnails_made_while_a_folder_is_read_stay() {
    let (mut ui, library, installed, fixture, workspace) = imported("fresh", 1_000);
    let archive = PathBuf::from(fixture.offline_root.trim_end_matches('/'));
    library.borrow_mut().viewport_changed(1_120.0, 700.0, 0.0);
    let held = HeldFolderReads::new();
    // The volume above the added folder opens without a scan: only the
    // worker's list comes.
    let volume = archive.parent().expect("volume");
    library.borrow_mut().browse_folder(volume).expect("open");
    assert_eq!(
        library.borrow().folder_mode(),
        Some(library::FolderMode::Catalog)
    );
    let without: Vec<_> = library
        .borrow()
        .whole_photos()
        .iter()
        .filter(|photo| photo.thumbnail.is_none())
        .map(|photo| photo.id.clone())
        .collect();
    let made = |library: &LibraryController| -> Vec<_> {
        library
            .whole_photos()
            .iter()
            .filter(|photo| photo.thumbnail.is_some() && without.contains(&photo.id))
            .map(|photo| photo.id.clone())
            .collect()
    };
    pump(&mut ui, &library, "thumbnails on screen", |library| {
        !made(library).is_empty()
    });
    assert!(library.borrow().reading_folder());
    let fresh = made(&library.borrow());
    drop(held);
    pump(&mut ui, &library, "the whole folder", |library| {
        !library.reading_folder() && library.is_idle()
    });
    let library_ref = library.borrow();
    assert_eq!(library_ref.photos().len(), 1_000);
    for id in &fresh {
        let photo = library_ref
            .whole_photos()
            .into_iter()
            .find(|photo| photo.id == *id);
        assert!(photo.expect("shown").thumbnail.is_some(), "{id:?}");
    }
    drop(library_ref);

    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// All Photos, like a big folder, keeps whole rows only near the screen
/// (#520).
#[test]
fn all_photos_keeps_whole_rows_only_near_the_screen() {
    let (mut ui, library, installed, _fixture, workspace) = imported("all", 3_000);
    library.borrow_mut().viewport_changed(1_120.0, 700.0, 0.0);
    library
        .borrow_mut()
        .show_source(library::Source::All)
        .expect("All Photos");
    pump(&mut ui, &library, "All Photos", LibraryController::is_idle);
    let library_ref = library.borrow();
    assert!(library_ref.photos().len() >= 3_000);
    let held = library_ref.details_held();
    assert!((1..1_000).contains(&held), "{held} whole rows held");
    drop(library_ref);

    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Photos added or changed while a big folder is read keep their values in
/// the metadata browser once the whole folder is in (#520): the read's
/// list is older than them.
#[test]
fn photos_changed_while_a_folder_is_read_keep_their_metadata() {
    let (mut ui, library, installed, fixture, workspace) = imported("gaps", 1_000);
    let archive = PathBuf::from(fixture.offline_root.trim_end_matches('/'));
    let catalog =
        catalog_sqlite::Library::open(&workspace.join("catalog.sqlite3")).expect("catalog");
    let photos = catalog
        .photos_under(&archive, &catalog_sqlite::PhotoFilter::default())
        .expect("photos");
    assert_eq!(photos.len(), 1_000);
    let with_camera = |mut photo: catalog_sqlite::LibraryPhoto, camera: &str| {
        photo.metadata.get_or_insert_with(Default::default).model = Some(camera.into());
        photo
    };
    // Past the first photos the grid shows at once.
    let updated = with_camera(photos[900].clone(), "Updated");
    let mut added = with_camera(photos[901].clone(), "Added");
    added.id = catalog_sqlite::PhotoId::from_catalog("added-520");
    added.path = added.path.with_file_name("ADDED_520.dng");
    added.file_name = "ADDED_520.dng".into();

    let held = HeldFolderReads::new();
    library.borrow_mut().browse_folder(&archive).expect("open");
    assert!(library.borrow().reading_folder());
    library
        .borrow_mut()
        .inject_updated_photos(vec![updated, added]);
    drop(held);
    pump(&mut ui, &library, "the whole folder", |library| {
        !library.reading_folder() && library.is_idle()
    });
    assert_eq!(library.borrow().photos().len(), 1_001);

    crate::browse::show_grid(&ui.app, &library);
    ui.render();
    ui.app
        .global::<crate::MetadataBrowserState>()
        .invoke_toggle();
    pump(
        &mut ui,
        &library,
        "metadata counts",
        LibraryController::is_idle,
    );
    let camera = slint::Model::iter(&ui.app.global::<crate::MetadataBrowserState>().get_columns())
        .find(|column| column.id == "camera")
        .expect("camera");
    let count = |label: &str| {
        slint::Model::iter(&camera.rows)
            .find(|row| row.label == label)
            .map(|row| row.count.to_string())
    };
    assert_eq!(count("Updated").as_deref(), Some("1"));
    assert_eq!(count("Added").as_deref(), Some("1"));
    assert_eq!(count("All").as_deref(), Some("1,001"));

    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Info edits reach every selected photo of a big folder, also those far
/// from the screen whose rows keep only what shows (#520): what the file
/// says and the earlier edits are read from the catalog and kept.
#[test]
fn info_edits_of_a_big_folder_keep_each_photos_own_metadata() {
    use photo_metadata::EditField;

    let (mut ui, library, installed, fixture, workspace) = imported("info", 3_000);
    let archive = PathBuf::from(fixture.offline_root.trim_end_matches('/'));
    library.borrow_mut().viewport_changed(1_120.0, 700.0, 0.0);
    library.borrow_mut().browse_folder(&archive).expect("open");
    pump(&mut ui, &library, "the whole folder", |library| {
        !library.reading_folder() && library.is_idle()
    });
    let last = library.borrow().photos().last().expect("photos").id.clone();
    assert!(!library.borrow().row(&last).expect("row").has_details());
    let catalog =
        catalog_sqlite::Library::open(&workspace.join("catalog.sqlite3")).expect("catalog");
    let record = |id| {
        catalog
            .photo(id)
            .expect("read")
            .and_then(|photo| photo.descriptive)
            .expect("record")
    };
    let before = record(&last);

    library.borrow_mut().select_all();
    for (field, text) in [(EditField::Title, "Harbour"), (EditField::Caption, "Tram")] {
        library
            .borrow_mut()
            .edit_descriptive(field, text)
            .expect("edit")
            .expect("changed");
    }
    let after = record(&last);
    assert_eq!(after.file(), before.file());
    assert_eq!(after.edits().title.as_deref(), Some("Harbour"));
    assert_eq!(after.edits().caption.as_deref(), Some("Tram"));
    assert_eq!(after.effective().creators, before.effective().creators);
    let library_ref = library.borrow();
    let shown = library_ref.row(&last).expect("row").descriptive.clone();
    assert_eq!(shown.as_deref(), Some(after.effective()));
    drop(library_ref);

    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// An Info edit made while a big folder is read stays once the whole
/// folder is in (#520): the read's list is older than the edit.
#[test]
fn info_edits_while_a_folder_is_read_stay() {
    use photo_metadata::EditField;

    let (mut ui, library, installed, fixture, workspace) = imported("edit-load", 1_000);
    let archive = PathBuf::from(fixture.offline_root.trim_end_matches('/'));
    let held = HeldFolderReads::new();
    // The volume above opens without a scan: only the worker's list comes.
    let volume = archive.parent().expect("volume");
    library.borrow_mut().browse_folder(volume).expect("open");
    assert!(library.borrow().reading_folder());
    // Time for the worker to read the folder and wait, held.
    std::thread::sleep(Duration::from_millis(300));
    library.borrow_mut().select_index(0);
    let id = library.borrow().selected_id().expect("selected").clone();
    library
        .borrow_mut()
        .edit_descriptive(EditField::Title, "Harbour")
        .expect("edit")
        .expect("changed");
    drop(held);
    // As soon as the list is in, not only once the indexer's update of the
    // photo comes after it.
    pump(&mut ui, &library, "the whole folder", |library| {
        !library.reading_folder()
    });
    assert_eq!(library.borrow().photos().len(), 1_000);
    let title = |library: &LibraryController| {
        library
            .row(&id)
            .and_then(|row| row.effective_descriptive())
            .and_then(|descriptive| descriptive.title.clone())
    };
    assert_eq!(title(&library.borrow()).as_deref(), Some("Harbour"));
    pump(&mut ui, &library, "the indexer", LibraryController::is_idle);
    assert_eq!(title(&library.borrow()).as_deref(), Some("Harbour"));

    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Turning Include Subfolders off while the folder's photos are read: the
/// older read, with its subfolders, never comes back. The big folder holds
/// no photos itself.
#[test]
fn include_subfolders_while_a_folder_is_read_wins() {
    let (mut ui, library, installed, fixture, workspace) = imported("scope", 1_000);
    let archive = PathBuf::from(fixture.offline_root.trim_end_matches('/'));
    let held = HeldFolderReads::new();
    library.borrow_mut().browse_folder(&archive).expect("open");
    assert_eq!(library.borrow().photos().len(), 400);
    assert!(library.borrow().reading_folder());
    library.borrow_mut().set_include_subfolders(false);
    assert!(library.borrow().photos().is_empty());
    drop(held);
    let waited = Instant::now();
    pump(&mut ui, &library, "the older read", |library| {
        library.is_idle() && waited.elapsed() > Duration::from_millis(500)
    });
    assert!(library.borrow().photos().is_empty());
    // On again: the whole folder, read again with its subfolders.
    library.borrow_mut().set_include_subfolders(true);
    assert_eq!(library.borrow().photos().len(), 400);
    pump(&mut ui, &library, "the whole folder", |library| {
        !library.reading_folder() && library.is_idle()
    });
    assert_eq!(library.borrow().photos().len(), 1_000);

    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Removing photos reads the big folder again, its first photos at once and
/// the rest in the background. A selection past the first photos waits for
/// them: it is the same once they are all in, and removing the current
/// photo makes the next one current.
#[test]
fn the_selection_stays_while_a_folder_is_read_again() {
    use crate::library::remove::RemoveMode;
    let (mut ui, library, installed, fixture, workspace) = imported("keep", 1_000);
    let archive = PathBuf::from(fixture.offline_root.trim_end_matches('/'));
    library.borrow_mut().browse_folder(&archive).expect("open");
    pump(&mut ui, &library, "the folder", |library| {
        !library.reading_folder() && library.is_idle()
    });
    let ids: Vec<_> = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.id.clone())
        .collect();
    assert_eq!(ids.len(), 1_000);
    library.borrow_mut().select_index(700);
    let current = |library: &RefCell<LibraryController>| {
        let library = library.borrow();
        (
            library.selected_id().cloned(),
            library.selected_index(),
            library.selected_photos().len(),
        )
    };

    // A photo before it goes.
    let held = HeldFolderReads::new();
    library
        .borrow_mut()
        .remove_photos(&ids[10..11], RemoveMode::Catalog)
        .expect("remove");
    assert!(library.borrow().reading_folder());
    assert_eq!(library.borrow().selected_id(), Some(&ids[700]));
    drop(held);
    pump(&mut ui, &library, "the whole folder", |library| {
        !library.reading_folder() && library.is_idle()
    });
    assert_eq!(current(&library), (Some(ids[700].clone()), Some(699), 1));

    // The current photo goes: the next one is current.
    let held = HeldFolderReads::new();
    library
        .borrow_mut()
        .remove_photos(&ids[700..701], RemoveMode::Catalog)
        .expect("remove the current photo");
    assert!(library.borrow().reading_folder());
    assert_eq!(library.borrow().selected_id(), Some(&ids[701]));
    drop(held);
    pump(&mut ui, &library, "the whole folder", |library| {
        !library.reading_folder() && library.is_idle()
    });
    assert_eq!(current(&library), (Some(ids[701].clone()), Some(699), 1));

    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Two reads of the folder in a row (a removal, then its undo, before the
/// first read is in): the grid still goes back to where it was.
#[test]
fn the_place_stays_when_a_folder_is_read_again_twice() {
    use crate::library::remove::RemoveMode;
    let (mut ui, library, installed, fixture, workspace) = imported("place", 1_000);
    let archive = PathBuf::from(fixture.offline_root.trim_end_matches('/'));
    library.borrow_mut().browse_folder(&archive).expect("open");
    pump(&mut ui, &library, "the folder", |library| {
        !library.reading_folder() && library.is_idle()
    });
    let ids: Vec<_> = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.id.clone())
        .collect();
    let scroll = |ui: &Harness| -ui.app.global::<crate::LibraryState>().get_viewport_y();
    // Far past the first photos: near the end of the folder.
    library.borrow_mut().select_index(990);
    ui.render();
    let place = scroll(&ui);
    assert!(place > 0.0);
    let held = HeldFolderReads::new();
    library
        .borrow_mut()
        .remove_photos(&ids[10..11], RemoveMode::Catalog)
        .expect("remove");
    assert!(library.borrow().reading_folder());
    ui.render();
    assert!(scroll(&ui) < place, "only the first photos are in");
    ui.editor
        .commands
        .execute("library.undo", &json!({}))
        .expect("undo");
    assert!(library.borrow().reading_folder());
    ui.render();
    drop(held);
    pump(&mut ui, &library, "the whole folder", |library| {
        !library.reading_folder() && library.is_idle()
    });
    assert_eq!(library.borrow().photos().len(), 1_000);
    assert_eq!(scroll(&ui), place);
    assert_eq!(library.borrow().selected_id(), Some(&ids[990]));

    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// A big folder keeps a small row for every photo, and the whole catalog
/// row only for photos near the screen (#520): scrolling to the end drops
/// those at the top and reads them again on the way back, while filters,
/// select all, the count, the metadata browser and Develop's sequence keep
/// seeing every photo.
#[test]
fn a_big_folder_keeps_whole_rows_only_near_the_screen() {
    use crate::library::culling::CullCommand;
    use crate::library::filter::FilterChange;

    let (mut ui, library, installed, fixture, workspace) = imported("rows", 3_000);
    let archive = PathBuf::from(fixture.offline_root.trim_end_matches('/'));
    let (width, height) = (1_120.0, 700.0);
    library.borrow_mut().viewport_changed(width, height, 0.0);
    library.borrow_mut().browse_folder(&archive).expect("open");
    pump(&mut ui, &library, "the whole folder", |library| {
        !library.reading_folder() && library.is_idle()
    });
    let ids: Vec<catalog_sqlite::PhotoId> = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.id.clone())
        .collect();
    assert_eq!(ids.len(), 3_000);
    // The fixture's photos have a few different keywords: rows with the
    // same descriptive values share one copy, also after the keywords the
    // import placed are put on them.
    let copies: std::collections::HashSet<*const photo_metadata::Descriptive> = library
        .borrow()
        .photos()
        .iter()
        .filter_map(|photo| photo.descriptive.as_ref().map(std::sync::Arc::as_ptr))
        .collect();
    assert!((1..100).contains(&copies.len()), "{} copies", copies.len());
    // Not the current photo, which the window shows apart from the grid.
    let (first, last) = (ids[1].clone(), ids[2_999].clone());
    assert_ne!(library.borrow().selected_id(), Some(&first));
    let whole = |library: &LibraryController, id| library.row(id).expect("row").has_details();
    assert!(whole(&library.borrow(), &first));
    assert!(!whole(&library.borrow(), &last));

    // To the end a screen at a time: the whole rows held stay few, and
    // those at the top go.
    let content = ui.app.global::<crate::LibraryState>().get_content_height();
    let mut scroll = 0.0;
    let mut most = 0;
    while scroll < content {
        scroll += height;
        library.borrow_mut().viewport_changed(width, height, scroll);
        most = most.max(library.borrow().details_held());
    }
    assert!(most < 1_600, "{most} whole rows held");
    assert!(!whole(&library.borrow(), &first));
    assert!(whole(&library.borrow(), &last));
    // A photo far from the screen is still whole when asked for.
    let catalog =
        catalog_sqlite::Library::open(&workspace.join("catalog.sqlite3")).expect("catalog");
    let read = catalog
        .photo(&first)
        .expect("read")
        .expect("in the catalog");
    assert_eq!(
        library.borrow().photo(&first).expect("photo").into_owned(),
        read
    );

    // Culling and filters see every photo.
    library
        .borrow_mut()
        .cull(std::slice::from_ref(&first), CullCommand::Rating(5), false)
        .expect("rate");
    library
        .borrow_mut()
        .change_filter(&[FilterChange::MinRating(5, Some(true))]);
    let shown: Vec<_> = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.id.clone())
        .collect();
    let rated: Vec<_> = catalog
        .photos_under(
            &archive,
            &catalog_sqlite::PhotoFilter {
                min_rating: 5,
                ..Default::default()
            },
        )
        .expect("rated")
        .into_iter()
        .map(|photo| photo.id)
        .collect();
    assert!(shown.contains(&first));
    assert_eq!(shown, rated);
    library.borrow_mut().change_filter(&[FilterChange::Clear]);

    // Select all, the count and Develop's sequence.
    library.borrow_mut().select_all();
    assert_eq!(library.borrow().selection_ids().len(), 3_000);
    let status = ui.app.global::<crate::LibraryState>().get_status_label();
    assert!(status.starts_with("3,000 photos"), "{status}");
    let sequence = library.borrow().sequence();
    assert_eq!(sequence.len(), 3_000);
    assert_eq!(
        sequence.get(1).map(|entry| &entry.path),
        library.borrow().row(&first).map(|row| &row.path)
    );

    // The metadata browser counts every photo.
    crate::browse::show_grid(&ui.app, &library);
    ui.render();
    ui.app
        .global::<crate::MetadataBrowserState>()
        .invoke_toggle();
    pump(
        &mut ui,
        &library,
        "metadata counts",
        LibraryController::is_idle,
    );
    // Every photo has the same camera here: the column folds into its
    // header, with the count.
    let camera = slint::Model::iter(&ui.app.global::<crate::MetadataBrowserState>().get_columns())
        .find(|column| column.id == "camera")
        .expect("camera");
    assert!(
        camera.header.ends_with("3,000 photos)"),
        "{}",
        camera.header
    );

    // Back at the top, the first photos are whole again.
    library.borrow_mut().viewport_changed(width, height, 0.0);
    assert!(whole(&library.borrow(), &first));

    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
