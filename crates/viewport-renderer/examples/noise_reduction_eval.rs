//! Isolated #321 experiment, NOT part of the production rendering pipeline.
//! See docs/tech/noise-reduction-evaluation.md for scope and reproduction.

#[path = "noise_reduction/cpu.rs"]
mod cpu;
#[path = "noise_reduction/gpu.rs"]
mod gpu;
#[path = "noise_reduction/native.rs"]
mod native;
#[path = "noise_reduction/report.rs"]
mod report;
#[cfg(test)]
#[path = "noise_reduction/tests.rs"]
mod tests;

use std::path::PathBuf;
use std::time::Instant;

use cpu::{Algorithm, Frame};
use gpu::Gpu;
use image_domain::ProcessVersion;
use raw_loader::{MosaicSource, PixelRect, RawDecoder};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut out = PathBuf::from("target/noise-evaluation");
    let mut inputs = Vec::new();
    let mut full = None;
    let mut native = Vec::new();
    let mut repeats = 9;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out" => out = args.next().ok_or("--out needs a directory")?.into(),
            "--input" => inputs.push(PathBuf::from(
                args.next().ok_or("--input needs a RAW file")?,
            )),
            "--native" => native.push(PathBuf::from(
                args.next().ok_or("--native needs a RAW file")?,
            )),
            "--full" => full = Some(PathBuf::from(args.next().ok_or("--full needs a RAW file")?)),
            "--repeats" => repeats = args.next().ok_or("--repeats needs a number")?.parse()?,
            _ => return Err(format!("unknown argument {arg}").into()),
        }
    }
    if repeats == 0 {
        return Err("--repeats must be positive".into());
    }
    std::fs::create_dir_all(&out)?;
    let gpu = Gpu::new();
    println!("adapter\t{}", gpu.name);
    println!(
        "quality\tinput\tnoise\tISO\talgorithm\tstrength\tluma_RMSE_stops\tchroma_RMSE_relative\tgradient_retained"
    );
    report::quality(&gpu, "synthetic", &cpu::scene(256, 256), None, &out)?;
    for path in inputs {
        let camera = RawDecoder.decode(&path)?;
        let source = MosaicSource::for_process(camera, ProcessVersion::V16)?;
        let d = source.developed_dimensions();
        let (w, h) = (256.min(d.width()), 256.min(d.height()));
        let rect = PixelRect::new((d.width() - w) / 2, (d.height() - h) / 2, w, h);
        let region = source.develop_region(rect)?;
        let name = path
            .file_stem()
            .ok_or("input has no filename")?
            .to_string_lossy();
        println!("crop\t{name}\tISO {:?}\t{rect:?}", source.metadata().iso);
        report::quality(
            &gpu,
            &name,
            &Frame {
                width: w as usize,
                height: h as usize,
                rgb: region.pixels().to_vec(),
            },
            source.metadata().iso,
            &out,
        )?;
    }
    let input = gpu.upload(&cpu::noisy(
        &cpu::scene(544, 544),
        cpu::noise(3200, 1.0),
        true,
    ));
    gpu.wait();
    for algorithm in Algorithm::ALL {
        let times = benchmark(
            &gpu,
            std::slice::from_ref(&input),
            algorithm,
            cpu::noise(3200, 1.0),
            repeats,
        );
        println!(
            "timing\ttile544\t{}\twall_median_ms\t{:.4}\twall_min_ms\t{:.4}\twall_max_ms\t{:.4}\tgpu_median_ms\t{:.4}\treach\t{}",
            algorithm.name(),
            times.0,
            times.1,
            times.2,
            times.3,
            algorithm.reach(),
        );
    }
    if let Some(path) = full {
        let source = MosaicSource::for_process(RawDecoder.decode(&path)?, ProcessVersion::V16)?;
        full_frame(&gpu, &source, cpu::noise(3200, 1.0), "full", repeats)?;
    }
    if !native.is_empty() {
        native::ladder(&gpu, &native, |source, sigma, label| {
            full_frame(&gpu, source, sigma, label, repeats)
        })?;
    }
    Ok(())
}

/// Times one tiled full frame. Keeps the real renderer's 512-core /
/// 16-halo allocation, including smaller border tiles; preparation/upload is
/// outside NR timing.
fn full_frame(
    gpu: &Gpu,
    source: &MosaicSource,
    sigma: [f32; 3],
    label: &str,
    repeats: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    let d = source.developed_dimensions();
    let mut tiles = Vec::new();
    let start = Instant::now();
    for y in (0..d.height()).step_by(512) {
        for x in (0..d.width()).step_by(512) {
            let (left, top) = (x.saturating_sub(16), y.saturating_sub(16));
            let (right, bottom) = ((x + 528).min(d.width()), (y + 528).min(d.height()));
            let region =
                source.develop_region(PixelRect::new(left, top, right - left, bottom - top))?;
            tiles.push(gpu.upload(&Frame {
                width: (right - left) as usize,
                height: (bottom - top) as usize,
                rgb: region.pixels().to_vec(),
            }));
        }
    }
    gpu.wait();
    println!(
        "{label}\t{}x{}\t{} tiles\tpreparation_ms\t{:.3}",
        d.width(),
        d.height(),
        tiles.len(),
        start.elapsed().as_secs_f64() * 1000.0
    );
    for algorithm in Algorithm::ALL {
        let times = benchmark(gpu, &tiles, algorithm, sigma, repeats);
        println!(
            "timing\t{label}\t{}\twall_median_ms\t{:.4}\twall_min_ms\t{:.4}\twall_max_ms\t{:.4}\tgpu_median_ms\t{:.4}",
            algorithm.name(),
            times.0,
            times.1,
            times.2,
            times.3,
        );
    }
    Ok(())
}

fn benchmark(
    gpu: &Gpu,
    inputs: &[gpu::Plane],
    algorithm: Algorithm,
    sigma: [f32; 3],
    repeats: usize,
) -> (f64, f64, f64, f64) {
    let features = wgpu::Features::TIMESTAMP_QUERY;
    assert!(
        gpu.device.features().contains(features),
        "timings require render-pass timestamp queries; no wall-time stand-in"
    );
    let capacity = inputs.len() as u32 * 10;
    let bytes = u64::from(capacity) * 8;
    let queries = gpu.device.create_query_set(&wgpu::QuerySetDescriptor {
        label: Some("NR span"),
        ty: wgpu::QueryType::Timestamp,
        count: capacity,
    });
    let resolve = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("NR timestamps"),
        size: bytes,
        usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let read = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("NR timestamp readback"),
        size: bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut samples = Vec::new();
    let mut gpu_samples = Vec::new();
    for repeat in 0..repeats + 2 {
        let start = Instant::now();
        let timing = gpu::Timing {
            queries: &queries,
            count: std::cell::Cell::new(0),
        };
        let mut outputs = Vec::with_capacity(inputs.len());
        for batch in inputs.chunks(viewport_renderer::STAGE_RUNS_PER_SUBMIT as usize) {
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            outputs.extend(batch.iter().map(|input| {
                gpu.record(&mut encoder, input, algorithm, sigma, 1.0, Some(&timing))
            }));
            gpu.queue.submit([encoder.finish()]);
        }
        let used = u64::from(timing.count.get()) * 8;
        gpu.wait();
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        drop(outputs);
        // Resolve only after rendering completes, as PassTimer::take does:
        // Metal may otherwise return an unwritten end counter.
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        encoder.resolve_query_set(&queries, 0..timing.count.get(), &resolve, 0);
        encoder.copy_buffer_to_buffer(&resolve, 0, &read, 0, used);
        gpu.queue.submit([encoder.finish()]);
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        read.slice(..used)
            .map_async(wgpu::MapMode::Read, move |result| {
                send.send(result).expect("timestamp receiver")
            });
        gpu.wait();
        receive
            .recv()
            .expect("timestamp callback")
            .expect("timestamp map");
        let mapped = read
            .slice(..used)
            .get_mapped_range()
            .expect("timestamp range");
        let (mut start, mut end) = (u64::MAX, 0);
        for pair in mapped.chunks_exact(16) {
            start = start.min(u64::from_le_bytes(
                pair[..8].try_into().expect("start timestamp"),
            ));
            end = end.max(u64::from_le_bytes(
                pair[8..].try_into().expect("end timestamp"),
            ));
        }
        assert!(
            start > 0 && end > start,
            "invalid GPU timestamp span {start}..{end}"
        );
        let gpu_ms = (end - start) as f64 * f64::from(gpu.queue.get_timestamp_period()) / 1e6;
        drop(mapped);
        read.unmap();
        if repeat >= 2 {
            samples.push(ms);
            gpu_samples.push(gpu_ms);
        }
    }
    samples.sort_by(f64::total_cmp);
    gpu_samples.sort_by(f64::total_cmp);
    (
        samples[samples.len() / 2],
        samples[0],
        samples[samples.len() - 1],
        gpu_samples[gpu_samples.len() / 2],
    )
}
