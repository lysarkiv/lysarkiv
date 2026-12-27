// SPDX-License-Identifier: GPL-3.0-only
// film-gpu: runs film-model's film stage on our wgpu device.
//! Times the GPU film stage: whole 24 MP and 60 MP frames (no spatial
//! effects, no grain, everything) and screen-sized previews, with Portra 400
//! printed on Portra Endura (spektrafilm's defaults).
//!
//!     FILM_MODEL_DATA=/path/to/spektrafilm/data \
//!         cargo run --release -p film-gpu --example gpu_bench
//!
//! Each case runs four times; the first (which also creates the buffers) is
//! reported apart, then the best of the other three. `--cpu` also times
//! film-model's CPU path for the same frames. `--diffusion` compares grade
//! ½ to off on the 4 MP preview and 24 MP export with a full film look.

use film_gpu::FilmGpu;
use film_model::data::filter::{FilterCurve, Scale};
use film_model::data::presets::{CouplerPresets, GrainPresets, NeutralFilters};
use film_model::data::profile::Profile;
use film_model::data::table::SpectralTable;
use film_model::plan::pixel_pitch_um;
use film_model::{EnlargerFilters, Look, Output, Region, RenderOptions, StockData};
use std::time::{Duration, Instant};

fn image(w: usize, h: usize) -> Vec<f32> {
    let mut img = vec![0.0f32; w * h * 3];
    for (i, px) in img.chunks_exact_mut(3).enumerate() {
        let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
        let v = 0.02 + 0.6 * x * y + 0.2 * ((x * 37.0).sin() * (y * 23.0).cos()).abs();
        px.copy_from_slice(&[v * (0.7 + 0.6 * y), v, v * (1.3 - 0.6 * x)]);
        if (i / w) % 500 < 6 && (i % w) % 700 < 6 {
            px.copy_from_slice(&[30.0, 25.0, 20.0]);
        }
    }
    img
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn main() {
    let cpu = std::env::args().any(|a| a == "--cpu");
    // Time each dispatch of the full look on a 5K-class preview.
    let profile = std::env::args().any(|a| a == "--profile");
    // Isolate the cost of diffusion at the two standard preview/export sizes.
    let diffusion = std::env::args().any(|a| a == "--diffusion");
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
    let full = Look::new(film, Output::Print(Box::new(paper)), &stock).unwrap();
    let mut looks = vec![
        (
            "core",
            full.clone().without_spatial_effects().without_grain(),
        ),
        ("no grain", full.clone().without_grain()),
        ("full", full.clone()),
    ];
    if diffusion {
        let mut on = full;
        on.camera_diffusion_strength = 0.5;
        looks = vec![looks.pop().unwrap(), ("full + diffusion grade 0.5", on)];
    }

    let (device, queue) = film_gpu::headless_device().expect("no GPU adapter");
    let mut gpu = FilmGpu::new(device, queue).unwrap();
    let mut plans = Vec::new();
    for (name, look) in &looks {
        let t0 = Instant::now();
        let plan = look.plan(&table, &filters).unwrap();
        let t_plan = t0.elapsed();
        let t1 = Instant::now();
        gpu.set_plan(&plan).expect("look");
        println!(
            "{name}: plan on the CPU {:.1} ms, upload to the GPU {:.1} ms",
            ms(t_plan),
            ms(t1.elapsed())
        );
        plans.push((*name, plan));
    }

    if profile {
        // `--size WxH` (default 4476x2984), `--pitch UM` (default: the
        // frame's own on 35 mm, else a window of a bigger frame) and
        // `--strength G` (camera diffusion grade; default the look's).
        // `--photo WxH --view WxH` renders a view at 1:1 instead, as the
        // Develop view does: the view in the middle of the photo, in a
        // window that adds the plan's margin, cut to the photo.
        let arg = |name: &str| {
            let args: Vec<String> = std::env::args().collect();
            args.iter()
                .position(|a| a == name)
                .and_then(|i| args.get(i + 1).cloned())
        };
        let size = |name: &str| {
            arg(name).map(|s| {
                let (w, h) = s.split_once('x').expect("WxH");
                (
                    w.parse::<usize>().expect("width"),
                    h.parse::<usize>().expect("height"),
                )
            })
        };
        let (name, plan) = plans.last().unwrap();
        let (name, plan) = match arg("--strength") {
            Some(g) => {
                let mut look = looks.last().unwrap().1.clone();
                look.camera_diffusion_strength = g.parse().expect("strength");
                (
                    format!("{name}, diffusion grade {g}"),
                    look.plan(&table, &filters).unwrap(),
                )
            }
            None => (name.to_string(), plan.clone()),
        };
        let (w, h, region, opts) = match (size("--photo"), size("--view")) {
            (Some((pw, ph)), Some((vw, vh))) => {
                let pitch = pixel_pitch_um(pw, ph, 35.0);
                let m = plan.margin(pitch);
                let (w, h) = ((vw + 2 * m).min(pw), (vh + 2 * m).min(ph));
                let region = Region {
                    x: (w - vw) / 2,
                    y: (h - vh) / 2,
                    width: vw,
                    height: vh,
                };
                println!("{pw}x{ph} photo at 1:1, {vw}x{vh} view, margin {m} px");
                let opts = RenderOptions {
                    pixel_pitch_um: pitch,
                    seed: 1,
                };
                (w, h, region, opts)
            }
            _ => {
                let (w, h) = size("--size").unwrap_or((4476, 2984));
                let opts = RenderOptions {
                    pixel_pitch_um: arg("--pitch")
                        .map_or(pixel_pitch_um(w, h, 35.0), |p| p.parse().expect("pitch")),
                    seed: 1,
                };
                let region = Region {
                    x: 0,
                    y: 0,
                    width: w,
                    height: h,
                };
                (w, h, region, opts)
            }
        };
        let img = image(w, h);
        gpu.set_plan(&plan).expect("look");
        gpu.render_region(&img, w, h, region, &opts).unwrap();
        let mut whole = Vec::new();
        for _ in 0..3 {
            gpu.render_region(&img, w, h, region, &opts).unwrap();
            whole.push(gpu.stats().gpu);
        }
        println!(
            "{w}x{h} {name}, pitch {:.2} µm: GPU {:.1} ms (best of 3, not profiled, {} tile(s))",
            opts.pixel_pitch_um,
            ms(*whole.iter().min().unwrap()),
            gpu.stats().tiles
        );
        gpu.profiling = true;
        let mut runs = Vec::new();
        for _ in 0..3 {
            gpu.render_region(&img, w, h, region, &opts).unwrap();
            runs.push(gpu.profile().to_vec());
        }
        gpu.profiling = false;
        println!("{w}x{h} {name}, per dispatch (best of 3):");
        let mut total = Duration::ZERO;
        let mut by_entry: Vec<(film_model::gpu::Entry, Duration, usize)> = Vec::new();
        for i in 0..runs[0].len() {
            let entry = runs[0][i].0;
            let best = runs.iter().map(|r| r[i].1).min().unwrap();
            total += best;
            println!("  {i:3} {entry:?}: {:.2} ms", ms(best));
            match by_entry.iter_mut().find(|e| e.0 == entry) {
                Some(e) => {
                    e.1 += best;
                    e.2 += 1;
                }
                None => by_entry.push((entry, best, 1)),
            }
        }
        by_entry.sort_by_key(|e| std::cmp::Reverse(e.1));
        for (entry, t, n) in by_entry {
            println!("  {entry:?} x{n}: {:.1} ms", ms(t));
        }
        println!("  total {:.1} ms", ms(total));
        return;
    }

    let frames = [
        ("preview 3 MP", 2121, 1414, None),
        ("preview 4 MP", 2560, 1600, None),
        ("preview 13 MP (5K Fit)", 4476, 2984, None),
        ("24 MP", 6000, 4000, None),
        ("60 MP", 9504, 6336, None),
        (
            "60 MP 100% view 2000x1500",
            9504,
            6336,
            Some(Region {
                x: 3700,
                y: 2400,
                width: 2000,
                height: 1500,
            }),
        ),
    ];
    for (frame, w, h, region) in frames {
        if diffusion && !matches!(frame, "preview 4 MP" | "24 MP") {
            continue;
        }
        let img = image(w, h);
        let opts = RenderOptions {
            pixel_pitch_um: pixel_pitch_um(w, h, 35.0),
            seed: 1,
        };
        let region = region.unwrap_or(Region {
            x: 0,
            y: 0,
            width: w,
            height: h,
        });
        for (name, plan) in &plans {
            gpu.set_plan(plan).expect("look");
            let mut times = Vec::new();
            let mut stats = Vec::new();
            for _ in 0..4 {
                let t0 = Instant::now();
                let out = gpu.render_region(&img, w, h, region, &opts).unwrap();
                times.push(t0.elapsed());
                stats.push(gpu.stats());
                std::hint::black_box(out);
            }
            let best = (1..4).min_by_key(|&i| times[i]).unwrap();
            let s = stats[best];
            println!(
                "{frame} {name}: {:.0} ms (first {:.0} ms); GPU {:.0} ms, upload {:.0} ms, readback {:.0} ms; {} tile(s), {} dispatches, scratch {:.2} GB",
                ms(times[best]),
                ms(times[0]),
                ms(s.gpu),
                ms(s.upload),
                ms(s.readback),
                s.tiles,
                s.dispatches,
                s.scratch_bytes as f64 / 1e9,
            );
            if cpu {
                let t0 = Instant::now();
                let out = if region.width == w && region.height == h {
                    plan.render_in_bands(&img, w, h, &opts, film_model::render::DEFAULT_BAND_ROWS)
                } else {
                    plan.render_region(&img, w, h, region, &opts)
                }
                .unwrap();
                std::hint::black_box(out);
                println!("{frame} {name}: CPU {:.0} ms", ms(t0.elapsed()));
            }
        }
    }
}
