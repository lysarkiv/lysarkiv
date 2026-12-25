//! GPU time of the spatial stage alone (#152): 48 tiles of 544² (a 1:1
//! drag tick on the K10D), recorded and submitted as a drag tick does, for
//! the kernels the drag stages run: process 6's presence, process 9's
//! (#172), and process 11's default sharpening masked above base ISO
//! (#176) against process 10's, and process 17's noise reduction (#321). Prints the median wall milliseconds
//! per 48-tile batch, from the first record to the GPU being idle, and
//! with timestamp queries the GPU span from the first pass to the last.
//! `SPATIAL_BENCH_AB=1` interleaves rolled tap loops with the unrolled
//! ones; `SPATIAL_BENCH_PASSES=1` lists the per-pass spans.
//!
//! ```text
//! cargo run --release --locked -p viewport-renderer --example spatial_bench -- \
//!     [--repeats N] [--tiles N] [--size N]
//! ```

use std::time::Instant;

use image_domain::{
    ClarityBase, NoiseReductionControls, PresenceControls, SharpeningControls, SpatialKernel,
    SpatialLook,
};
use viewport_renderer::{TiledCompositor, pack_rgba16f};

fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    pollster::block_on(async {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::PRIMARY;
        let instance = wgpu::Instance::new(descriptor);
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: None,
                apply_limit_buckets: false,
            })
            .await
            .ok()?;
        adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("spatial bench"),
                required_features: adapter.features() & wgpu::Features::TIMESTAMP_QUERY,
                required_limits: wgpu::Limits::default(),
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                trace: wgpu::Trace::Off,
            })
            .await
            .ok()
    })
}

/// A noisy, edgy scene-linear plane.
fn scene(size: u32, seed: u32) -> Vec<[f32; 3]> {
    let mut state = 0x9e37_79b9_u32 ^ seed.wrapping_mul(0x85eb_ca6b);
    let mut noise = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (state as f32 / u32::MAX as f32 - 0.5) * 0.04
    };
    (0..size * size)
        .map(|index| {
            let (x, y) = ((index % size) as f32, (index / size) as f32);
            let base = 0.2 + 0.15 * (x * 0.05).sin() * (y * 0.031).cos();
            let edge = if ((x / 37.0) as u32 + (y / 23.0) as u32).is_multiple_of(2) {
                0.3
            } else {
                0.0
            };
            [
                (base + edge + noise()).max(0.0),
                (base * 0.9 + edge + noise()).max(0.0),
                (base * 1.1 + edge * 0.8 + noise()).max(0.0),
            ]
        })
        .collect()
}

/// `factor × factor` block means, a stand-in for the draft's coarsest level.
fn binned(size: u32, pixels: &[[f32; 3]], factor: u32) -> (u32, Vec<[f32; 3]>) {
    let cells = size.div_ceil(factor);
    let mut sums = vec![([0.0_f32; 3], 0_u32); (cells * cells) as usize];
    for y in 0..size {
        for x in 0..size {
            let sum = &mut sums[((y / factor) * cells + x / factor) as usize];
            for (total, value) in sum.0.iter_mut().zip(pixels[(y * size + x) as usize]) {
                *total += value;
            }
            sum.1 += 1;
        }
    }
    let level = sums
        .into_iter()
        .map(|(sum, count)| sum.map(|value| value / count as f32))
        .collect();
    (cells, level)
}

struct Variant {
    name: &'static str,
    compositor: TiledCompositor,
    planes: Vec<viewport_renderer::TilePlane>,
    clarity: viewport_renderer::ClarityTexture,
    timed: bool,
}

#[derive(Default)]
struct Samples {
    /// Compiling the kernel's own passes.
    compile: f64,
    wall: Vec<f64>,
    passes: std::collections::BTreeMap<&'static str, Vec<(f64, u32)>>,
}

fn median_min(mut values: Vec<f64>) -> (f64, f64) {
    values.sort_by(f64::total_cmp);
    (values[values.len() / 2], values[0])
}

fn main() {
    let (mut repeats, mut tiles, mut size) = (15_usize, 48_u32, 544_u32);
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        let value = arguments
            .next()
            .and_then(|value| value.parse::<u32>().ok())
            .expect("a whole number");
        match argument.as_str() {
            "--repeats" => repeats = value as usize,
            "--tiles" => tiles = value,
            "--size" => size = value,
            other => panic!("unknown argument {other}"),
        }
    }
    let Some((device, queue)) = device() else {
        eprintln!("spatial bench: no adapter");
        return;
    };
    let factor = 16;
    let (cells, level) = binned(size, &scene(size, 0), factor);
    let floor = SpatialLook::BASE_V6.sharpening.floor;
    let base = ClarityBase::from_binned(cells, cells, &level, factor, (0, 0), floor);
    let placement = base.placement((0.5, 0.5), (1.0, 1.0));
    // With SPATIAL_BENCH_AB set, a compositor with rolled loops runs
    // interleaved with the default one, repeat by repeat, so that a shared
    // GPU's load lands on both alike.
    let ab = std::env::var_os("SPATIAL_BENCH_AB").is_some();
    let variants: Vec<Variant> = [("rolled loops", true), ("default", false)]
        .into_iter()
        .filter(|(_, rolled)| ab || !rolled)
        .map(|(name, rolled)| {
            let mut compositor =
                TiledCompositor::new(device.clone(), queue.clone()).expect("compositor");
            if rolled {
                compositor = compositor.with_rolled_spatial_loops();
            }
            let timed = compositor.enable_pass_timing();
            let planes = (0..tiles)
                .map(|tile| {
                    compositor
                        .upload_plane(size, size, &pack_rgba16f(&scene(size, tile)))
                        .expect("upload")
                })
                .collect();
            let clarity = compositor.upload_clarity_base(&base);
            Variant {
                name,
                compositor,
                planes,
                clarity,
                timed,
            }
        })
        .collect();

    let masked = SpatialLook::BASE_V6.with_sharpening(SharpeningControls {
        amount: 80.0,
        masking: 30.0,
        ..SharpeningControls::DEFAULT
    });
    let presence = |texture, clarity| PresenceControls {
        texture,
        clarity,
        ..PresenceControls::DEFAULT
    };
    let masked_v9 = SpatialLook::BASE_V9.with_sharpening(SharpeningControls {
        amount: 80.0,
        masking: 30.0,
        ..SharpeningControls::DEFAULT
    });
    let noise = |luminance: f32, colour: f32| {
        SpatialLook::BASE_V11.with_noise_reduction(NoiseReductionControls {
            luminance,
            colour,
            ..NoiseReductionControls::DEFAULT
        })
    };
    let cases: [(&str, SpatialKernel); 15] = [
        ("default", SpatialLook::BASE_V6.kernel(Some(100), 1.0)),
        ("sharpen masked", masked.kernel(Some(100), 1.0)),
        (
            "texture",
            SpatialLook::BASE_V6
                .with_presence(presence(30.0, 0.0))
                .kernel(Some(100), 1.0),
        ),
        (
            "texture+clarity",
            SpatialLook::BASE_V6
                .with_presence(presence(30.0, 40.0))
                .kernel(Some(100), 1.0),
        ),
        (
            "texture+clarity masked",
            masked
                .with_presence(presence(30.0, 40.0))
                .kernel(Some(100), 1.0),
        ),
        // Process 9 (#172): the noise gate and Lee signal, with the coarse
        // band's moments on half-resolution cells (#152).
        (
            "v9 texture",
            SpatialLook::BASE_V9
                .with_presence(presence(30.0, 0.0))
                .kernel(Some(100), 1.0),
        ),
        (
            "v9 texture+clarity",
            SpatialLook::BASE_V9
                .with_presence(presence(30.0, 40.0))
                .kernel(Some(100), 1.0),
        ),
        (
            "v9 texture+clarity mask",
            masked_v9
                .with_presence(presence(30.0, 40.0))
                .kernel(Some(100), 1.0),
        ),
        // Process 11 (#176): above base ISO the default sharpening runs
        // masked, against process 10's (process 9's) at the same ISO.
        (
            "v10 default iso 1600",
            SpatialLook::BASE_V9.kernel(Some(1600), 1.0),
        ),
        (
            "v11 default iso 1600",
            SpatialLook::BASE_V11.kernel(Some(1600), 1.0),
        ),
        (
            "v10 texture+clar 1600",
            SpatialLook::BASE_V9
                .with_presence(presence(30.0, 40.0))
                .kernel(Some(1600), 1.0),
        ),
        (
            "v11 texture+clar 1600",
            SpatialLook::BASE_V11
                .with_presence(presence(30.0, 40.0))
                .kernel(Some(1600), 1.0),
        ),
        // Process 17 (#321): Detail ▸ Noise Reduction's Luminance pre-pass
        // and a wider Colour, against process 11's default at the same ISO.
        (
            "v17 luminance 50 1600",
            noise(50.0, 25.0).kernel(Some(1600), 1.0),
        ),
        (
            "v17 colour 100 1600",
            noise(0.0, 100.0).kernel(Some(1600), 1.0),
        ),
        (
            "v17 lum 50 col 100 1600",
            noise(50.0, 100.0).kernel(Some(1600), 1.0),
        ),
    ];
    for (name, kernel) in cases {
        println!(
            "{name:24} chroma {:2} sharpen {} mask {} fine {} coarse {:2}",
            kernel.chroma_radius,
            kernel.sharpen_radius,
            kernel.mask_radius,
            kernel.fine_radius,
            kernel.coarse_radius,
        );
        let mut samples: Vec<Samples> = variants
            .iter()
            .map(|variant| {
                let start = Instant::now();
                variant.compositor.prepare_spatial(&kernel);
                Samples {
                    compile: start.elapsed().as_secs_f64() * 1e3,
                    ..Samples::default()
                }
            })
            .collect();
        for repeat in 0..repeats + 2 {
            for (variant, samples) in variants.iter().zip(&mut samples) {
                let compositor = &variant.compositor;
                let start = Instant::now();
                let outputs: Vec<_> = variant
                    .planes
                    .iter()
                    .map(|plane| {
                        compositor.apply_spatial_with(
                            plane,
                            &kernel,
                            Some((&variant.clarity, placement)),
                        )
                    })
                    .collect();
                compositor.wait_idle().expect("idle");
                let wall = start.elapsed().as_secs_f64() * 1e3;
                let timings = if variant.timed {
                    compositor.take_pass_timings()
                } else {
                    Default::default()
                };
                drop(outputs);
                if repeat >= 2 {
                    samples.wall.push(wall);
                    for (pass, timing) in timings {
                        samples.passes.entry(pass).or_default().push(timing);
                    }
                }
            }
        }
        for (variant, samples) in variants.iter().zip(samples) {
            let (median, min) = median_min(samples.wall);
            print!(
                "  {:14} compile {:6.1}  wall {median:6.2} (min {min:6.2})",
                variant.name, samples.compile
            );
            if let Some(all) = samples.passes.get("all") {
                let (median, min) = median_min(all.iter().map(|run| run.0).collect());
                print!("  GPU {median:6.2} (min {min:6.2})");
            }
            println!();
            if std::env::var_os("SPATIAL_BENCH_PASSES").is_some() {
                for (pass, runs) in &samples.passes {
                    let (median, _) = median_min(runs.iter().map(|run| run.0).collect());
                    println!(
                        "      {pass:16} {:3} passes, GPU {median:6.2} ms",
                        runs[0].1
                    );
                }
            }
        }
    }
}
