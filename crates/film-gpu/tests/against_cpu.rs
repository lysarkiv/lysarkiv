// SPDX-License-Identifier: GPL-3.0-only
// film-gpu: runs film-model's film stage on our wgpu device.
//! The GPU stage against film-model's CPU reference, on spektrafilm's data
//! (`FILM_MODEL_DATA`, as film-model's own tests; `FILM_MODEL_REQUIRE_DATA=1`
//! turns a missing folder into a failure). Without a GPU adapter the tests
//! print a note and pass, unless `FILM_GPU_REQUIRE_ADAPTER=1`.

#[path = "../../film-model/tests/common/mod.rs"]
mod common;
mod support;

use common::{cases, data, vector_json, vector_rgb};
use film_gpu::FilmGpu;
use film_model::colour::{self, ColourSpace, tables::CAT02};
use film_model::plan::pixel_pitch_um;
use film_model::{Plan, Region, RenderOptions};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// The issue's limit: ΔE00 under 0.5 everywhere.
const LIMIT: f64 = 0.5;
/// Without grain the two agree far better (f32 against f64 only).
const NO_GRAIN_LIMIT: f64 = 0.01;

fn gpu() -> Option<MutexGuard<'static, FilmGpu>> {
    static GPU: OnceLock<Option<Mutex<FilmGpu>>> = OnceLock::new();
    GPU.get_or_init(|| match film_gpu::headless_device() {
        Some((device, queue)) => Some(Mutex::new(FilmGpu::new(device, queue).expect("pipelines"))),
        None => {
            support::no_device("no GPU adapter");
            None
        }
    })
    .as_ref()
    .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()))
}

/// ΔE00 between two sRGB-encoded images: max, mean, and the 99.9th
/// percentile.
fn delta_e(a: &[f32], b: &[f32]) -> (f64, f64, f64) {
    assert_eq!(a.len(), b.len());
    let mut d: Vec<f64> = a
        .chunks_exact(3)
        .zip(b.chunks_exact(3))
        .map(|(x, y)| {
            colour::delta_e2000_srgb(
                [x[0] as f64, x[1] as f64, x[2] as f64],
                [y[0] as f64, y[1] as f64, y[2] as f64],
            )
        })
        .collect();
    assert!(d.iter().all(|v| v.is_finite()), "non-finite ΔE00");
    let mean = d.iter().sum::<f64>() / d.len() as f64;
    d.sort_by(f64::total_cmp);
    let p999 = d[((d.len() - 1) as f64 * 0.999) as usize];
    (*d.last().unwrap(), mean, p999)
}

fn compare(
    gpu: &mut FilmGpu,
    plan: &Plan,
    img: &[f32],
    w: usize,
    h: usize,
    opts: &RenderOptions,
) -> (f64, f64, f64) {
    gpu.set_plan(plan).expect("look");
    let ours = gpu.render(img, w, h, opts).expect("GPU render");
    let reference = plan.render(img, w, h, opts).expect("CPU render");
    delta_e(&ours, &reference)
}

#[test]
fn colour_model_matches_the_cpu() {
    let Some(d) = data() else { return };
    let Some(mut g) = gpu() else { return };
    let input = vector_rgb("core_input.npy");
    let (w, h) = (input.len() / 3, 1);
    let opts = RenderOptions {
        pixel_pitch_um: 5.0,
        seed: 0,
    };
    let mut worst = 0.0f64;
    for (name, film, paper, ev) in cases() {
        let plan = d
            .look(&film, &paper, "core", ev)
            .plan(&d.table, &d.filters)
            .unwrap();
        let (max, mean, _) = compare(&mut g, &plan, &input, w, h, &opts);
        println!("core {name}: GPU vs CPU ΔE00 max {max:.1e}, mean {mean:.1e}");
        worst = worst.max(max);
    }
    assert!(worst < NO_GRAIN_LIMIT, "worst ΔE00 {worst}");
}

#[test]
fn spatial_effects_match_the_cpu() {
    let Some(d) = data() else { return };
    let Some(mut g) = gpu() else { return };
    let input = vector_rgb("spatial_input.npy");
    let (w, h) = (64, 48);
    for c in vector_json("manifest.json")["cases"].as_array().unwrap() {
        let Some(pitch) = c["spatial_pitch_um"].as_f64() else {
            continue;
        };
        let name = c["name"].as_str().unwrap();
        for mode in ["spatial", "grain"] {
            let plan = d
                .look(
                    c["film"].as_str().unwrap(),
                    c["paper"].as_str().unwrap(),
                    mode,
                    0.0,
                )
                .plan(&d.table, &d.filters)
                .unwrap();
            let opts = RenderOptions {
                pixel_pitch_um: pitch,
                seed: 7,
            };
            let (max, mean, p999) = compare(&mut g, &plan, &input, w, h, &opts);
            println!(
                "{mode} {name}: GPU vs CPU ΔE00 max {max:.1e}, mean {mean:.1e}, 99.9% {p999:.1e}"
            );
            let limit = if mode == "grain" {
                LIMIT
            } else {
                NO_GRAIN_LIMIT
            };
            assert!(max < limit, "{mode} {name}: ΔE00 {max}");
        }
    }
}

#[test]
fn camera_diffusion_matches_cpu_and_render_crops() {
    let Some(d) = data() else { return };
    let Some(mut g) = gpu() else { return };
    let (w, h) = (920, 740);
    let input = chart(w, h);
    let mut look = d.look("kodak_portra_400", "kodak_portra_endura", "spatial", 0.0);
    look.couplers.diffusion_tail_um = 30.0;
    let off = look.plan(&d.table, &d.filters).unwrap();
    look.camera_diffusion_strength = 0.5;
    let plan = look.plan(&d.table, &d.filters).unwrap();
    let opts = RenderOptions {
        pixel_pitch_um: 14.0,
        seed: 7,
    };
    let region = Region {
        x: 326,
        y: 263,
        width: 164,
        height: 145,
    };
    assert!(plan.margin(opts.pixel_pitch_um) > off.margin(opts.pixel_pitch_um));
    let program = plan.gpu_program(w, h, region, &opts).unwrap();
    assert!(program.crops[0].w < w && program.crops[0].h < h);
    g.set_plan(&plan).unwrap();
    let gpu = g.render(&input, w, h, &opts).unwrap();
    let cpu = plan.render(&input, w, h, &opts).unwrap();
    let bands = g.render_in_bands(&input, w, h, &opts, 140).unwrap();
    assert!(g.stats().tiles > 1);
    let cpu_bands = plan.render_in_bands(&input, w, h, &opts, 140).unwrap();
    let part = g.render_region(&input, w, h, region, &opts).unwrap();
    let window = Region {
        x: 41,
        y: 33,
        width: w - 90,
        height: h - 80,
    };
    let window_input: Vec<f32> = (window.y..window.y + window.height)
        .flat_map(|y| &input[(y * w + window.x) * 3..][..window.width * 3])
        .copied()
        .collect();
    let window_rgb = g
        .render_window(
            &window_input,
            window.width,
            window.height,
            (window.x, window.y),
            &opts,
        )
        .unwrap();
    let inner: Vec<f32> = (region.y - window.y..region.y + region.height - window.y)
        .flat_map(|y| {
            &window_rgb[(y * window.width + region.x - window.x) * 3..][..region.width * 3]
        })
        .copied()
        .collect();
    let expected: Vec<f32> = (region.y..region.y + region.height)
        .flat_map(|y| &gpu[(y * w + region.x) * 3..][..region.width * 3])
        .copied()
        .collect();
    let (max, mean, _) = delta_e(&gpu, &cpu);
    let (band_max, _, _) = delta_e(&bands, &gpu);
    let (cpu_band_max, _, _) = delta_e(&cpu_bands, &cpu);
    let (part_max, _, _) = delta_e(&part, &expected);
    let (window_max, _, _) = delta_e(&inner, &expected);
    println!(
        "diffusion ΔE00: GPU/CPU max {max:.5}, mean {mean:.5}; GPU bands {band_max:.5}, CPU bands {cpu_band_max:.5}, GPU region {part_max:.5}, GPU window {window_max:.5}"
    );
    for error in [max, band_max, cpu_band_max, part_max, window_max] {
        assert!(error < NO_GRAIN_LIMIT, "diffusion ΔE00 {error}");
    }
}

/// The ColorChecker's 24 patches (sRGB, 8 bit), a log grey ramp, saturated
/// ProPhoto colours and speculars up to 16× white, in linear ProPhoto.
fn chart(w: usize, h: usize) -> Vec<f32> {
    const PATCHES: [[u8; 3]; 24] = [
        [115, 82, 68],
        [194, 150, 130],
        [98, 122, 157],
        [87, 108, 67],
        [133, 128, 177],
        [103, 189, 170],
        [214, 126, 44],
        [80, 91, 166],
        [193, 90, 99],
        [94, 60, 108],
        [157, 188, 64],
        [224, 163, 46],
        [56, 61, 150],
        [70, 148, 73],
        [175, 54, 60],
        [231, 199, 31],
        [187, 86, 149],
        [8, 133, 161],
        [243, 243, 242],
        [200, 200, 200],
        [160, 160, 160],
        [122, 122, 121],
        [85, 85, 85],
        [52, 52, 52],
    ];
    let to_prophoto = colour::mul(
        &ColourSpace::ProPhoto.from_xyz(),
        &colour::mul(
            &colour::von_kries(
                ColourSpace::Srgb.white(),
                ColourSpace::ProPhoto.white(),
                &CAT02,
            ),
            &ColourSpace::Srgb.to_xyz(),
        ),
    );
    let strong = [
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 1.0],
        [1.0, 0.0, 1.0],
        [4.0, 4.0, 4.0],
        [16.0, 16.0, 16.0],
        [16.0, 12.0, 6.0],
        [0.0, 0.0, 0.0],
    ];
    let mut img = vec![0.0f32; w * h * 3];
    for (i, px) in img.chunks_exact_mut(3).enumerate() {
        let (x, y) = (i % w, i / w);
        let v: [f64; 3] = if y < h * 3 / 4 {
            let p = PATCHES[(y * 4 / (h * 3 / 4)) * 6 + x * 6 / w];
            colour::apply(
                &to_prophoto,
                p.map(|c| colour::srgb_decode(c as f64 / 255.0)),
            )
        } else if y < h * 7 / 8 {
            [2f64.powf(-8.0 + 12.0 * x as f64 / w as f64); 3]
        } else {
            strong[x * strong.len() / w]
        };
        px.copy_from_slice(&v.map(|c| c as f32));
    }
    img
}

/// The full look (halation, couplers, grain, sharpening) on a colour chart
/// at the pixel pitch of 24 MP and 60 MP frames.
#[test]
fn colour_chart_matches_the_cpu() {
    let Some(d) = data() else { return };
    let Some(mut g) = gpu() else { return };
    let (w, h) = (1200, 800);
    let img = chart(w, h);
    let mut worst = 0.0f64;
    for (film, paper) in [
        ("kodak_portra_400", "kodak_portra_endura"),
        ("fujifilm_provia_100f", "scan"),
        ("kodak_vision3_500t", "kodak_2383"),
        ("kodak_trix", "scan"),
    ] {
        for (frame, (fw, fh)) in [("24 MP", (6000, 4000)), ("60 MP", (9504, 6336))] {
            let plan = d
                .look(film, paper, "grain", 0.0)
                .plan(&d.table, &d.filters)
                .unwrap();
            let opts = RenderOptions {
                pixel_pitch_um: pixel_pitch_um(fw, fh, 35.0),
                seed: 11,
            };
            let (max, mean, p999) = compare(&mut g, &plan, &img, w, h, &opts);
            println!(
                "chart {film} / {paper} at {frame} pitch: GPU vs CPU ΔE00 max {max:.1e}, mean {mean:.1e}, 99.9% {p999:.1e}"
            );
            worst = worst.max(max);
        }
    }
    assert!(worst < LIMIT, "worst ΔE00 {worst}");
}

/// On the GPU too, bands and a region give the whole frame's pixels.
#[test]
fn gpu_tiles_match_the_gpu_whole_frame() {
    let Some(d) = data() else { return };
    let Some(mut g) = gpu() else { return };
    let (w, h) = (1200, 800);
    let img = chart(w, h);
    let plan = d
        .look("kodak_portra_400", "kodak_portra_endura", "grain", 0.0)
        .plan(&d.table, &d.filters)
        .unwrap();
    let opts = RenderOptions {
        pixel_pitch_um: pixel_pitch_um(9504, 6336, 35.0),
        seed: 5,
    };
    g.set_plan(&plan).expect("look");
    let whole = g.render(&img, w, h, &opts).unwrap();
    let banded = g.render_in_bands(&img, w, h, &opts, 150).unwrap();
    assert!(g.stats().tiles > 1);
    let region = Region {
        x: 333,
        y: 517,
        width: 401,
        height: 203,
    };
    let part = g.render_region(&img, w, h, region, &opts).unwrap();
    let mut whole_part = Vec::new();
    for y in region.y..region.y + region.height {
        whole_part.extend_from_slice(
            &whole[(y * w + region.x) * 3..(y * w + region.x + region.width) * 3],
        );
    }
    let (bmax, bmean, _) = delta_e(&banded, &whole);
    let (rmax, rmean, _) = delta_e(&part, &whole_part);
    println!(
        "GPU bands vs whole ΔE00 max {bmax:.1e}, mean {bmean:.1e}; region vs whole max {rmax:.1e}, mean {rmean:.1e}"
    );
    assert!(bmax < LIMIT && rmax < LIMIT);
}

/// A window of the frame with the margin around the part kept gives that
/// part of the GPU's whole-frame render, grain included, and matches the
/// CPU's window.
#[test]
fn a_window_matches_the_whole_frame() {
    let Some(d) = data() else { return };
    let Some(mut g) = gpu() else { return };
    let (w, h) = (1600, 1100);
    let img = chart(w, h);
    let plan = d
        .look("kodak_portra_400", "kodak_portra_endura", "grain", 0.0)
        .plan(&d.table, &d.filters)
        .unwrap();
    let opts = RenderOptions {
        pixel_pitch_um: pixel_pitch_um(3000, 2000, 35.0),
        seed: 5,
    };
    let m = plan.margin(opts.pixel_pitch_um);
    let (x0, y0, ww, wh) = (211, 137, 401 + 2 * m, 203 + 2 * m);
    assert!(x0 + ww <= w && y0 + wh <= h, "margin {m}");
    let mut window = Vec::new();
    for y in y0..y0 + wh {
        window.extend_from_slice(&img[(y * w + x0) * 3..(y * w + x0 + ww) * 3]);
    }
    g.set_plan(&plan).expect("look");
    let whole = g.render(&img, w, h, &opts).unwrap();
    let ours = g.render_window(&window, ww, wh, (x0, y0), &opts).unwrap();
    let cpu = plan
        .render_window(&window, ww, wh, (x0, y0), &opts)
        .unwrap();
    let inner = |v: &[f32], stride: usize, ox: usize, oy: usize| {
        let mut out = Vec::new();
        for y in oy + m..oy + wh - m {
            out.extend_from_slice(&v[(y * stride + ox + m) * 3..(y * stride + ox + ww - m) * 3]);
        }
        out
    };
    let (max, mean, _) = delta_e(&inner(&ours, ww, 0, 0), &inner(&whole, w, x0, y0));
    let (cmax, cmean, _) = delta_e(&ours, &cpu);
    println!(
        "GPU window vs GPU whole ΔE00 max {max:.1e}, mean {mean:.1e}; vs CPU window max {cmax:.1e}, mean {cmean:.1e}"
    );
    assert!(max < LIMIT && cmax < LIMIT);
}

/// A preview renders at its own (coarser) pixel pitch; with
/// `match_preview_grain` its grain must look like the full-size render
/// shrunk to the preview's size. Uniform grey at three levels: the standard
/// deviation of a 4× box-downsampled 60 MP-pitch render against a render
/// at 4× the pitch. The preview also matches the CPU.
#[test]
fn preview_grain_matches_the_downsampled_export() {
    let Some(d) = data() else { return };
    let Some(mut g) = gpu() else { return };
    let mut plan = d
        .look("kodak_portra_400", "kodak_portra_endura", "grain", 0.0)
        .plan(&d.table, &d.filters)
        .unwrap();
    let pitch = pixel_pitch_um(9504, 6336, 35.0);
    plan.match_preview_grain(Some(pitch));
    println!(
        "gain at 4× the pitch: {:?}",
        plan.preview_grain_gain(4.0 * pitch)
    );
    g.set_plan(&plan).expect("look");
    let std = |img: &[f32], c: usize| {
        let v: Vec<f64> = img.iter().skip(c).step_by(3).map(|&v| v as f64).collect();
        let m = v.iter().sum::<f64>() / v.len() as f64;
        (v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / v.len() as f64).sqrt()
    };
    let mut worst = 0.0f64;
    for level in [0.05f32, 0.184, 0.6] {
        let (w, h, f) = (1024, 1024, 4);
        let full = g
            .render(
                &vec![level; w * h * 3],
                w,
                h,
                &RenderOptions {
                    pixel_pitch_um: pitch,
                    seed: 2,
                },
            )
            .unwrap();
        let (pw, ph) = (w / f, h / f);
        let mut shrunk = vec![0.0f32; pw * ph * 3];
        for (i, v) in full.iter().enumerate() {
            let (x, y, c) = ((i / 3) % w, (i / 3) / w, i % 3);
            shrunk[((y / f) * pw + x / f) * 3 + c] += v / (f * f) as f32;
        }
        let preview = g
            .render(
                &vec![level; pw * ph * 3],
                pw,
                ph,
                &RenderOptions {
                    pixel_pitch_um: pitch * f as f64,
                    seed: 3,
                },
            )
            .unwrap();
        for c in 0..3 {
            let ratio = std(&preview, c) / std(&shrunk, c);
            println!("grey {level} ch {c}: preview grain / shrunk export grain {ratio:.3}");
            worst = worst.max((ratio - 1.0).abs());
        }
    }
    assert!(
        worst < 0.15,
        "preview grain differs by {:.0}%",
        worst * 100.0
    );
}
