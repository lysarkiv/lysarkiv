// SPDX-License-Identifier: GPL-3.0-only
// film-gpu: runs film-model's film stage on our wgpu device.
//! The GPU stage on a made-up film and spectral table, so these run without
//! spektrafilm's data: GPU against CPU, and bands and regions against the
//! whole frame. Without a GPU adapter they print a note and pass, unless
//! `FILM_GPU_REQUIRE_ADAPTER=1`.

mod support;

use film_gpu::FilmGpu;
use film_model::{Region, RenderOptions, colour};
use support::{grey_referenced_slide_plan, no_device, plan, scene, slide_plan};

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
        no_device("no GPU adapter");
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
        gpu.set_plan(&p).unwrap();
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

/// Crosstalk development (a slide) on the GPU against the CPU.
#[test]
fn crosstalk_slide_matches_the_cpu() {
    let Some((device, queue)) = film_gpu::headless_device() else {
        no_device("no GPU adapter");
        return;
    };
    let mut gpu = FilmGpu::new(device, queue).unwrap();
    let (w, h) = (200, 150);
    let img = scene(w, h);
    let opts = RenderOptions {
        pixel_pitch_um: 8.0,
        seed: 3,
    };
    let p = slide_plan();
    assert!(p.couplers.as_ref().is_some_and(|c| c.crosstalk));
    gpu.set_plan(&p).unwrap();
    let vs_cpu = max_delta_e(
        &gpu.render(&img, w, h, &opts).unwrap(),
        &p.render(&img, w, h, &opts).unwrap(),
    );
    println!("crosstalk slide: GPU vs CPU ΔE00 max {vs_cpu:.1e}");
    assert!(vs_cpu < 0.01);
}

/// Grey-referenced couplers (a slide) on the GPU against the CPU.
#[test]
fn grey_referenced_slide_matches_the_cpu() {
    let Some((device, queue)) = film_gpu::headless_device() else {
        no_device("no GPU adapter");
        return;
    };
    let mut gpu = FilmGpu::new(device, queue).unwrap();
    let (w, h) = (200, 150);
    let img = scene(w, h);
    let opts = RenderOptions {
        pixel_pitch_um: 8.0,
        seed: 3,
    };
    let p = grey_referenced_slide_plan();
    assert!(p.couplers.as_ref().is_some_and(|c| c.grey_referenced));
    gpu.set_plan(&p).unwrap();
    let vs_cpu = max_delta_e(
        &gpu.render(&img, w, h, &opts).unwrap(),
        &p.render(&img, w, h, &opts).unwrap(),
    );
    println!("grey-referenced slide: GPU vs CPU ΔE00 max {vs_cpu:.1e}");
    assert!(vs_cpu < 0.01);
}

/// The app's device asks for wgpu's default limits (8 storage buffers a
/// stage, 128 MiB a binding). On such a device the pipelines build, and a
/// frame whose planes exceed a binding renders in tiles, giving the same
/// pixels as a device with the adapter's limits.
#[test]
fn a_device_with_default_limits_renders_in_tiles() {
    let Some((device, queue)) = film_gpu::headless_device() else {
        no_device("no GPU adapter");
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
        no_device("no default-limits device");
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
    big.set_plan(&p).unwrap();
    let reference = big.render(&img, w, h, &opts).unwrap();
    let mut small = FilmGpu::new(small_device, small_queue).unwrap();
    small.set_plan(&p).unwrap();
    let tiled = small.render(&img, w, h, &opts).unwrap();
    let tiles = small.stats().tiles;
    let worst = max_delta_e(&tiled, &reference);
    println!("default limits: {tiles} tiles, ΔE00 against one piece {worst:.1e}");
    assert!(tiles > 1 && big.stats().tiles == 1);
    assert!(worst < 0.01);
}
