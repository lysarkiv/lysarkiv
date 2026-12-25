// SPDX-License-Identifier: GPL-3.0-only
// film-gpu: runs film-model's film stage on our wgpu device.
//! The GPU stage on a made-up film and spectral table, so these run without
//! spektrafilm's data: GPU against CPU, and bands and regions against the
//! whole frame. Without a GPU adapter they print a note and pass.

use film_gpu::FilmGpu;
use film_model::data::profile::Profile;
use film_model::data::table::SpectralTable;
use film_model::data::{WAVELENGTHS, npy, wavelength};
use film_model::{EnlargerFilters, Look, Output, Plan, Region, RenderOptions, StockData, colour};

/// A colour negative with Gaussian sensitivities and dyes and three-layer
/// curves (as film-model's own synthetic profile).
fn film() -> Profile {
    let bands = |f: &dyn Fn(usize, usize) -> f64| -> Vec<Vec<f64>> {
        (0..WAVELENGTHS)
            .map(|i| (0..3).map(|c| f(i, c)).collect())
            .collect()
    };
    let peaks = [610.0, 540.0, 450.0];
    let log_sens =
        bands(&|i, c| -((wavelength(i) - peaks[c]) / 40.0).powi(2) * 0.5 / std::f64::consts::LN_10);
    let dens = bands(&|i, c| (-((wavelength(i) - [650.0, 550.0, 440.0][c]) / 50.0).powi(2)).exp());
    let le: Vec<f64> = (0..64).map(|i| -3.0 + 7.0 * i as f64 / 63.0).collect();
    let layers = [(-0.5, 0.8, 0.4), (0.4, 0.7, 0.5), (1.3, 0.6, 0.6)];
    let curves: Vec<Vec<f64>> = le
        .iter()
        .map(|x| {
            (0..3)
                .map(|_| {
                    layers
                        .iter()
                        .map(|(c, a, s)| a * film_model::curves::norm_cdf((x - c) / s))
                        .sum()
                })
                .collect()
        })
        .collect();
    let model = |v: [f64; 3]| -> Vec<Vec<f64>> { (0..3).map(|_| v.to_vec()).collect() };
    let json = serde_json::json!({
        "info": {"stock": "synthetic", "name": "Synthetic", "type": "negative", "support": "film", "stage": "filming",
                 "use": "still", "antihalation": "weak", "channel_model": "color",
                 "reference_illuminant": "D55", "viewing_illuminant": "D50"},
        "data": {"wavelengths": (0..WAVELENGTHS).map(wavelength).collect::<Vec<_>>(), "log_sensitivity": log_sens,
                 "channel_density": dens, "base_density": vec![0.05; WAVELENGTHS], "log_exposure": le,
                 "density_curves": curves,
                 "density_curves_model": {"model_type": "norm_cdfs", "centers": model([-0.5, 0.4, 1.3]),
                   "amplitudes": model([0.8, 0.7, 0.6]), "sigmas": model([0.4, 0.5, 0.6]), "alphas": null}}
    });
    Profile::load(json.to_string().as_bytes()).unwrap()
}

/// An 8 × 8 table of smooth reflectances that differ by cell, so colours
/// differ.
fn table() -> SpectralTable {
    const L: usize = 8;
    let mut v = Vec::with_capacity(L * L * WAVELENGTHS);
    for i in 0..L {
        for j in 0..L {
            let (a, b) = (i as f64 / (L - 1) as f64, j as f64 / (L - 1) as f64);
            for w in 0..WAVELENGTHS {
                let t = w as f64 / (WAVELENGTHS - 1) as f64;
                v.push(
                    (0.05 + 0.9 * (a * t + b * (1.0 - t)) * (0.6 + 0.4 * (6.0 * t).cos().abs()))
                        as f32,
                );
            }
        }
    }
    let descriptor = r#"
identifier = "synthetic"
file = "synthetic.npy"
kind = "reflectance"
title = "synthetic test table"

[array]
lut_size = 8
bands = 81
spectral_shape = [380, 780, 5]
dtype = "float32"
observer = "CIE 1931 2 Degree Standard Observer"

[reflectance]
scene_illuminant = "D65"
midgray = 0.184
bounded = true
"#;
    SpectralTable::load(
        &npy::write_f32(&[L, L, WAVELENGTHS], &v),
        descriptor.as_bytes(),
    )
    .unwrap()
}

fn plan(grain: bool) -> Plan {
    let mut look = Look::new(film(), Output::Scan, &StockData::default()).unwrap();
    // A shorter coupler tail than the default 200 µm, so the margin is well
    // inside the frame and the bands really cut.
    look.couplers.diffusion_tail_um = 40.0;
    look.grain.active = grain;
    let p = look.plan(&table(), &EnlargerFilters::default()).unwrap();
    assert!(p.halation.is_some() && p.unsharp.is_some() && p.grain.is_some() == grain);
    p
}

fn scene(w: usize, h: usize) -> Vec<f32> {
    let mut img = vec![0.0f32; w * h * 3];
    for (i, px) in img.chunks_exact_mut(3).enumerate() {
        let (x, y) = (i % w, i / w);
        let v = 0.02 + 0.3 * ((x / 9 + y / 13) % 3) as f32 + 0.1 * (x as f32 / w as f32);
        px.copy_from_slice(&[v, v * 0.8 * (y as f32 / h as f32), v * 0.6]);
        if (x as isize - 150).abs() < 4 && (y as isize - 90).abs() < 4 {
            px.copy_from_slice(&[20.0, 18.0, 15.0]);
        }
    }
    img
}

fn max_delta_e(a: &[f32], b: &[f32]) -> f64 {
    a.chunks_exact(3)
        .zip(b.chunks_exact(3))
        .map(|(x, y)| {
            let f = |p: &[f32]| [p[0] as f64, p[1] as f64, p[2] as f64];
            colour::delta_e2000_srgb(f(x), f(y))
        })
        .fold(0.0, f64::max)
}

#[test]
fn synthetic_film_matches_the_cpu_and_tiles_match_the_whole_frame() {
    let Some((device, queue)) = film_gpu::headless_device() else {
        eprintln!("note: no GPU adapter; skipping");
        return;
    };
    let mut gpu = FilmGpu::new(device, queue).unwrap();
    let (w, h) = (400, 300);
    let img = scene(w, h);
    let opts = RenderOptions {
        pixel_pitch_um: 8.0,
        seed: 3,
    };
    for grain in [false, true] {
        let p = plan(grain);
        assert!(p.margin(opts.pixel_pitch_um) < 200);
        gpu.set_plan(&p);
        let whole = gpu.render(&img, w, h, &opts).unwrap();
        let cpu = p.render(&img, w, h, &opts).unwrap();
        let banded = gpu.render_in_bands(&img, w, h, &opts, 96).unwrap();
        assert!(gpu.stats().tiles > 1);
        let region = Region {
            x: 137,
            y: 151,
            width: 90,
            height: 70,
        };
        let part = gpu.render_region(&img, w, h, region, &opts).unwrap();
        let mut whole_part = Vec::new();
        for y in region.y..region.y + region.height {
            let row = (y * w + region.x) * 3;
            whole_part.extend_from_slice(&whole[row..row + region.width * 3]);
        }
        let (vs_cpu, bands, part) = (
            max_delta_e(&whole, &cpu),
            max_delta_e(&banded, &whole),
            max_delta_e(&part, &whole_part),
        );
        println!(
            "grain {grain}: GPU vs CPU ΔE00 max {vs_cpu:.1e}; GPU bands vs whole {bands:.1e}; region vs whole {part:.1e}"
        );
        let limit = if grain { 0.5 } else { 0.01 };
        assert!(vs_cpu < limit && bands < limit && part < limit);
    }
}

/// The app's device asks for wgpu's default limits (8 storage buffers a
/// stage, 128 MiB a binding). On such a device the pipelines build, and a
/// frame whose planes exceed a binding renders in tiles, giving the same
/// pixels as a device with the adapter's limits.
#[test]
fn a_device_with_default_limits_renders_in_tiles() {
    let Some((device, queue)) = film_gpu::headless_device() else {
        eprintln!("note: no GPU adapter; skipping");
        return;
    };
    let small = pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .ok()?;
        adapter
            .request_device(&wgpu::DeviceDescriptor {
                required_limits: wgpu::Limits::default(),
                ..Default::default()
            })
            .await
            .ok()
    });
    let Some((small_device, small_queue)) = small else {
        eprintln!("note: no default-limits device; skipping");
        return;
    };
    // 8192 × 4200: one plane is 138 MB, over the 128 MiB binding limit.
    let (w, h) = (8192, 4200);
    let img = scene(w, h);
    let opts = RenderOptions {
        pixel_pitch_um: 4.0,
        seed: 1,
    };
    let p = plan(false);
    let mut big = FilmGpu::new(device, queue).unwrap();
    big.scratch_budget = u64::MAX;
    big.set_plan(&p);
    let reference = big.render(&img, w, h, &opts).unwrap();
    let mut small = FilmGpu::new(small_device, small_queue).unwrap();
    small.set_plan(&p);
    let tiled = small.render(&img, w, h, &opts).unwrap();
    let tiles = small.stats().tiles;
    let worst = max_delta_e(&tiled, &reference);
    println!("default limits: {tiles} tiles, ΔE00 against one piece {worst:.1e}");
    assert!(tiles > 1 && big.stats().tiles == 1);
    assert!(worst < 0.01);
}
