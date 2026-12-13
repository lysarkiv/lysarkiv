use super::*;

/// One pass of the bench: open `folder`, scroll while it indexes, report.
fn bench_pass(ui: &mut Harness, library: &RefCell<LibraryController>, folder: &Path, label: &str) {
    let opened = Instant::now();
    library.borrow_mut().open_folder(folder).expect("open");
    let mut first_ready = None;
    let mut frames = Vec::new();
    let mut direction = 1.0;
    let deadline = opened + Duration::from_secs(120);
    while Instant::now() < deadline {
        let frame = Instant::now();
        library.borrow_mut().drain();
        if first_ready.is_some() {
            // Wheel-scroll the grid half a row per frame, bouncing at the ends.
            let before = ui.app.global::<LibraryState>().get_viewport_y();
            ui.dispatch(WindowEvent::PointerScrolled {
                position: LogicalPosition::new(400.0, 400.0),
                delta_x: 0.0,
                delta_y: -90.0 * direction,
            });
            if ui.app.global::<LibraryState>().get_viewport_y() == before {
                direction = -direction;
            }
        }
        ui.render();
        if first_ready.is_some() {
            frames.push(frame.elapsed());
        } else if !ready_tiles(&ui.app).is_empty() {
            first_ready = Some(opened.elapsed());
        }
        if library.borrow().is_idle() && first_ready.is_some() && frames.len() > 120 {
            break;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    let scanned = opened.elapsed();
    frames.sort();
    let percentile = |p: usize| frames[(frames.len() - 1) * p / 100].as_secs_f64() * 1e3;
    eprintln!(
        "bench {label}: {} photos; first thumbnail drawn in the grid after {:.0} ms; \
         idle after {:.2} s; {} frames while scrolling: p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms",
        library.borrow().photos().len(),
        first_ready.expect("a thumbnail").as_secs_f64() * 1e3,
        scanned.as_secs_f64(),
        frames.len(),
        percentile(50),
        percentile(95),
        percentile(100),
    );
}

/// Pastes a strong edit (white balance, exposure, saturation -100) onto
/// every photo, like syncing an edit to all (#108), and scrolls until every
/// thumbnail is developed: how long the paste blocks, how long until every
/// thumbnail shows it, and the frame cost meanwhile.
fn bench_sync(ui: &mut Harness, library: &RefCell<LibraryController>) {
    let ids: Vec<PhotoId> = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.id.clone())
        .collect();
    let mut edit = develop_settings::Adjustments::default();
    edit.white_balance.mode = develop_settings::WhiteBalanceMode::Custom;
    edit.white_balance.temperature_k = 8000.0;
    edit.light.exposure_ev = 1.0;
    edit.color.saturation = -100.0;
    let transfer = develop_settings::SettingsTransfer::new(
        edit,
        [
            develop_settings::Section::WhiteBalance,
            develop_settings::Section::Light,
            develop_settings::Section::Color,
        ],
    );
    let pasted = Instant::now();
    library
        .borrow_mut()
        .paste_settings(&ids, &transfer, "Paste Settings")
        .expect("paste");
    let blocked = pasted.elapsed();
    let mut frames = Vec::new();
    let mut visible_done = None;
    let mut direction = 1.0;
    let deadline = pasted + Duration::from_secs(900);
    while Instant::now() < deadline {
        let frame = Instant::now();
        library.borrow_mut().drain();
        let before = ui.app.global::<LibraryState>().get_viewport_y();
        ui.dispatch(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(400.0, 400.0),
            delta_x: 0.0,
            delta_y: -90.0 * direction,
        });
        if ui.app.global::<LibraryState>().get_viewport_y() == before {
            direction = -direction;
        }
        ui.render();
        frames.push(frame.elapsed());
        if visible_done.is_none() && library.borrow().developed_count() > 0 {
            visible_done = Some(pasted.elapsed());
        }
        if library.borrow().is_idle() && library.borrow().developed_count() >= ids.len() {
            break;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    let developed = library.borrow().developed_count();
    frames.sort();
    let percentile = |p: usize| frames[(frames.len() - 1) * p / 100].as_secs_f64() * 1e3;
    eprintln!(
        "bench sync: pasted onto {} photos in {:.1} ms; first developed thumbnail after {:.0} ms; \
         {developed} developed after {:.2} s; {} frames meanwhile: p50 {:.2} ms, p95 {:.2} ms, \
         max {:.2} ms",
        ids.len(),
        blocked.as_secs_f64() * 1e3,
        visible_done.unwrap_or_default().as_secs_f64() * 1e3,
        pasted.elapsed().as_secs_f64(),
        frames.len(),
        percentile(50),
        percentile(95),
        percentile(100),
    );
    assert_eq!(developed, ids.len(), "every thumbnail developed");
}

/// Measures the Library on a large folder with the software renderer
/// (a pessimistic stand-in for the GPU-composited window):
/// `PHOTO_WORKFLOW_LIBRARY_BENCH=/path/to/folder cargo test --release \
///  -p photo-workflow-desktop library_bench -- --ignored --nocapture`.
/// The catalog and cache go to a temp dir; the folder is only read. After
/// the cold and warm passes it syncs an edit to every photo
/// ([`bench_sync`]) and scrolls the developed thumbnails after a relaunch.
pub(super) fn library_bench() {
    let folder = PathBuf::from(
        std::env::var_os("PHOTO_WORKFLOW_LIBRARY_BENCH").expect("PHOTO_WORKFLOW_LIBRARY_BENCH"),
    );
    let workspace =
        std::env::temp_dir().join(format!("desktop-library-bench-{}", std::process::id()));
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
    browse::show_grid(&ui.app, &library);
    bench_pass(&mut ui, &library, &folder, "cold");
    // A fresh controller has no decoded thumbnails, like a relaunch.
    library.borrow_mut().shutdown();
    drop(library);
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    browse::show_grid(&ui.app, &library);
    bench_pass(&mut ui, &library, &folder, "warm");
    bench_sync(&mut ui, &library);
    library.borrow_mut().shutdown();
    drop(library);
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    browse::show_grid(&ui.app, &library);
    bench_pass(&mut ui, &library, &folder, "developed");
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Process CPU time (user + system, every thread) for the UI tick stage.
#[cfg(unix)]
fn process_cpu_time() -> Option<Duration> {
    // SAFETY: getrusage only writes the zeroed struct it is given.
    let usage = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        (libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0).then_some(usage)
    }?;
    let time = |value: libc::timeval| {
        Duration::from_secs(value.tv_sec as u64) + Duration::from_micros(value.tv_usec as u64)
    };
    Some(time(usage.ru_utime) + time(usage.ru_stime))
}

#[cfg(not(unix))]
fn process_cpu_time() -> Option<Duration> {
    None
}

#[cfg(unix)]
fn load_average() -> Option<[f64; 3]> {
    let mut loads = [0.0_f64; 3];
    // SAFETY: getloadavg writes at most `3` values into `loads`.
    let count = unsafe { libc::getloadavg(loads.as_mut_ptr(), 3) };
    (count == 3).then_some(loads)
}

#[cfg(not(unix))]
fn load_average() -> Option<[f64; 3]> {
    None
}

/// Waits (at most 5 s) until this process uses under 5 % of a core, so the
/// opened photo's stand-in decode does not count as UI work.
fn quiesce() {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let (Some(before), wall) = (process_cpu_time(), Instant::now()) else {
            return;
        };
        std::thread::sleep(Duration::from_millis(100));
        let used = process_cpu_time().map_or(Duration::ZERO, |after| after - before);
        if used * 20 < wall.elapsed() {
            return;
        }
    }
}

/// Pointer moves per measured exposure drag.
const UI_TICK_MOVES: usize = 120;

/// One exposure drag of [`UI_TICK_MOVES`] moves; returns the process CPU
/// and wall time of the moves alone (not the press or the release, which
/// records the step).
fn ui_tick_drag(ui: &Harness, (x, y): (f32, f32)) -> (Option<Duration>, Duration) {
    ui.press(x, y);
    let cpu = process_cpu_time();
    let wall = Instant::now();
    for index in 0..UI_TICK_MOVES {
        // Out and back over 60 px, so every move changes the value.
        let offset = (index % 120) as f32;
        let offset = if offset < 60.0 {
            offset
        } else {
            120.0 - offset
        };
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x + 1.0 + offset, y),
        });
    }
    let wall = wall.elapsed();
    let cpu = cpu.zip(process_cpu_time()).map(|(from, to)| to - from);
    ui.release(x, y);
    (cpu, wall)
}

/// The UI tick stage of `cargo xtask bench` (#29): the cost of one exposure
/// slider move in the real window, edit controller and catalog, with no
/// pixels rendered (the Develop view is not installed and the window is not
/// redrawn while dragging). Each sample is one drag's moves, divided by the
/// move count; the line reports their median. Inputs come from
/// `PWL_BENCH_INPUTS` (one path per line, default the GFX 50R fixture) and
/// the JSON lines are appended to `PWL_BENCH_OUT` (default stdout).
pub(super) fn stage_bench_ui_tick() {
    let inputs: Vec<PathBuf> = std::env::var("PWL_BENCH_INPUTS").map_or_else(
        |_| {
            vec![
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf"),
            ]
        },
        |inputs| inputs.lines().map(PathBuf::from).collect(),
    );
    let repeats: usize = std::env::var("PWL_BENCH_REPEATS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(5);
    let workspace =
        std::env::temp_dir().join(format!("desktop-ui-tick-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog);
    let mut lines = String::new();
    for input in &inputs {
        ui.open(input);
        quiesce();
        let slider = ui.slider_row();
        // A move changes the live value (no step until the release).
        let before = ui.live_exposure();
        ui.press(slider.0, slider.1);
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(slider.0 + 30.0, slider.1),
        });
        assert_ne!(ui.live_exposure(), before, "the drag moves exposure");
        ui.release(slider.0 + 30.0, slider.1);
        ui_tick_drag(&ui, slider);
        let load = load_average();
        let samples: Vec<(Option<Duration>, Duration)> =
            (0..repeats).map(|_| ui_tick_drag(&ui, slider)).collect();
        let per_move = |duration: Duration| duration.as_secs_f64() * 1e3 / UI_TICK_MOVES as f64;
        let spread = |mut values: Vec<f64>| {
            values.sort_by(f64::total_cmp);
            let middle = values.len() / 2;
            let median = if values.len().is_multiple_of(2) {
                (values[middle - 1] + values[middle]) / 2.0
            } else {
                values[middle]
            };
            let round = |value: f64| (value * 1e4).round() / 1e4;
            (
                round(median),
                round(values[0]),
                round(values[values.len() - 1]),
            )
        };
        let (wall, wall_min, wall_max) =
            spread(samples.iter().map(|(_, wall)| per_move(*wall)).collect());
        let mut record = serde_json::json!({
            "stage": "ui_tick",
            "input": input.to_string_lossy(),
            "unit": "move",
            "iterations": samples.len(),
            "cpu_ms": null,
            "wall_ms": wall,
            "wall_ms_min": wall_min,
            "wall_ms_max": wall_max,
            "load_avg": load,
            "gpu": null,
            "detail": { "moves_per_drag": UI_TICK_MOVES, "pixels": "none" },
        });
        let cpu: Option<Vec<f64>> = samples.iter().map(|(cpu, _)| cpu.map(per_move)).collect();
        if let Some(cpu) = cpu {
            let (cpu, cpu_min, cpu_max) = spread(cpu);
            record["cpu_ms"] = cpu.into();
            record["cpu_ms_min"] = cpu_min.into();
            record["cpu_ms_max"] = cpu_max.into();
        }
        eprintln!("  ui_tick {}: {record}", input.display());
        lines.push_str(&format!("{record}\n"));
    }
    match std::env::var_os("PWL_BENCH_OUT") {
        Some(path) => {
            use std::io::Write;
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .and_then(|mut file| file.write_all(lines.as_bytes()))
                .expect("bench output");
        }
        None => print!("{lines}"),
    }
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(benchmark_checks;
    #[ignore = "needs PHOTO_WORKFLOW_LIBRARY_BENCH=<folder>"]
    library_bench,
    #[ignore = "a benchmark: run by `cargo xtask bench`"]
    stage_bench_ui_tick,
);
