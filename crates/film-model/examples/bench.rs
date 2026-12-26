// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! Times one render of a synthetic frame with Portra 400 printed on Portra
//! Endura (spektrafilm's defaults: halation, couplers, grain, sharpening).
//!
//!     FILM_MODEL_DATA=/path/to/spektrafilm/data \
//!         cargo run --release -p film-model --example bench -- 6000 4000 bands 1024
//!
//! Modes: `whole` (one piece), `bands <rows>`, `core` (no spatial effects or
//! grain, the per-pixel path). A fifth argument sets camera diffusion grade.
//! Run it under `/usr/bin/time -l` (macOS) or
//! `/usr/bin/time -v` (Linux) for the peak memory.

use film_model::data::filter::{FilterCurve, Scale};
use film_model::data::presets::{CouplerPresets, GrainPresets, NeutralFilters};
use film_model::data::profile::Profile;
use film_model::data::table::SpectralTable;
use film_model::plan::pixel_pitch_um;
use film_model::{EnlargerFilters, Look, Output, RenderOptions, StockData};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

/// Counts live heap bytes, to report the peak independently of how the
/// system allocator keeps freed memory.
struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let live = LIVE.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
        PEAK.fetch_max(live, Ordering::Relaxed);
        // SAFETY: forwarded unchanged to the system allocator.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: forwarded unchanged to the system allocator.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let w: usize = args.first().and_then(|s| s.parse().ok()).unwrap_or(6000);
    let h: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(4000);
    let mode = args.get(2).map_or("bands", String::as_str);
    let tile: usize = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(1024);
    let root =
        std::path::PathBuf::from(std::env::var_os("FILM_MODEL_DATA").expect("set FILM_MODEL_DATA"));
    let read = |rel: &str| std::fs::read(root.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));

    let t = "luts/spectral_upsampling/arctic2026beta04_reflectance_xy_tc";
    let table =
        SpectralTable::load(&read(&format!("{t}.npy")), &read(&format!("{t}.toml"))).unwrap();
    let filters = EnlargerFilters {
        kg3: Some(
            FilterCurve::from_csv(
                &read("filters/heat_absorbing/schott/KG3.csv"),
                Scale::Fraction,
            )
            .unwrap(),
        ),
        ..Default::default()
    };
    let stock = StockData {
        couplers: Some(CouplerPresets::load(&read("presets/couplers.toml")).unwrap()),
        grain: Some(GrainPresets::load(&read("presets/grain.toml")).unwrap()),
        neutral_filters: Some(
            NeutralFilters::load(&read("filters/neutral_print_filters.json")).unwrap(),
        ),
    };
    let film = Profile::load(&read("profiles/kodak_portra_400.json")).unwrap();
    let paper = Profile::load(&read("profiles/kodak_portra_endura.json")).unwrap();
    let mut look = Look::new(film, Output::Print(Box::new(paper)), &stock).unwrap();
    if mode == "core" {
        look = look.without_spatial_effects().without_grain();
    }
    look.camera_diffusion_strength = args.get(4).map_or(0.0, |s| s.parse().expect("grade"));

    let t0 = Instant::now();
    let plan = look.plan(&table, &filters).unwrap();
    let t_plan = t0.elapsed().as_secs_f64();
    // A slider move: a new plan with the same profiles.
    let mut moved = look.clone();
    moved.exposure_ev += 0.3;
    moved.enlarger.y_filter_shift += 0.05;
    let t0 = Instant::now();
    drop(moved.plan(&table, &filters).unwrap());
    let t_replan = t0.elapsed().as_secs_f64();

    let mut img = vec![0.0f32; w * h * 3];
    for (i, px) in img.chunks_exact_mut(3).enumerate() {
        let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
        let v = 0.02 + 0.6 * x * y + 0.2 * ((x * 37.0).sin() * (y * 23.0).cos()).abs();
        px.copy_from_slice(&[v * (0.7 + 0.6 * y), v, v * (1.3 - 0.6 * x)]);
        if (i / w) % 500 < 6 && (i % w) % 700 < 6 {
            px.copy_from_slice(&[30.0, 25.0, 20.0]);
        }
    }
    let opts = RenderOptions {
        pixel_pitch_um: pixel_pitch_um(w, h, 35.0),
        seed: 1,
    };
    let before = LIVE.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    let t1 = Instant::now();
    let out = match mode {
        "whole" | "core" => plan.render(&img, w, h, &opts).unwrap(),
        _ => plan.render_in_bands(&img, w, h, &opts, tile).unwrap(),
    };
    let t_render = t1.elapsed().as_secs_f64();
    let check: f64 = out.iter().step_by(9973).map(|&v| v as f64).sum();
    println!(
        "{w}x{h} ({:.1} MP) {mode}{}: plan {:.1} ms (after a slider move {:.1} ms), render {t_render:.2} s, input {:.2} GB, peak heap during render {:.2} GB (input and output included), pitch {:.2} µm, margin {} px, {} threads, check {check:.3}",
        (w * h) as f64 / 1e6,
        if mode == "bands" {
            format!(" {tile}")
        } else {
            String::new()
        },
        t_plan * 1e3,
        t_replan * 1e3,
        (img.len() * 4) as f64 / 1e9,
        PEAK.load(Ordering::Relaxed) as f64 / 1e9,
        opts.pixel_pitch_um,
        plan.margin(opts.pixel_pitch_um),
        rayon::current_num_threads(),
    );
}
