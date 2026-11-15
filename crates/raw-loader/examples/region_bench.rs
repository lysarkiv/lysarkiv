//! Repeatable timing for the retained-mosaic region and binned-level API.
//!
//! ```text
//! cargo run --release -p raw-loader --example region_bench -- \
//!     fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf [--whole-frame] [--process N]
//! ```
//!
//! It reports decode time, the median and p95 of cold 512×512 and 1024×1024
//! regions (each core plus a 16-pixel halo, as zoom tiles request them) across
//! the frame centre, every supported binned level, and, with `--whole-frame`,
//! the whole-frame develop for comparison, under the latest process or
//! `--process N`. Wall-clock observations on one host
//! are evidence, not budgets.

use std::time::{Duration, Instant};

use image_domain::ProcessVersion;
use raw_loader::{MosaicSource, PixelRect, RawDecoder, RawDeveloper};

fn main() {
    let usage = "usage: region_bench RAW_FILE [--whole-frame] [--process N]";
    let mut args = std::env::args().skip(1);
    let path = args.next().expect(usage);
    let (mut whole_frame, mut process) = (false, ProcessVersion::LATEST);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--whole-frame" => whole_frame = true,
            "--process" => {
                process = args
                    .next()
                    .and_then(|number| number.parse().ok())
                    .and_then(ProcessVersion::from_number)
                    .expect(usage);
            }
            _ => panic!("{usage}"),
        }
    }

    let started = Instant::now();
    let camera = RawDecoder.decode(&path).expect("RAW decodes");
    let decode = started.elapsed();
    if whole_frame {
        let started = Instant::now();
        let image = RawDeveloper
            .develop_for_process(&camera, process)
            .expect("RAW develops");
        println!(
            "whole-frame develop: {:.1} ms, {} B of RGB-f32",
            ms(started.elapsed()),
            image.pixel_count() * 12
        );
    }
    let source = MosaicSource::for_process(camera, process).expect("supported mosaic");
    let dimensions = source.developed_dimensions();
    println!(
        "{path}: {} {}x{}, {process}, margin {} px, mosaic {} B, decode {:.1} ms",
        source.layout(),
        dimensions.width(),
        dimensions.height(),
        source.demosaic_margin(),
        source.mosaic_bytes(),
        ms(decode)
    );

    for core in [512_u32, 1024] {
        let halo = 16;
        let side = core + 2 * halo;
        let (width, height) = (dimensions.width(), dimensions.height());
        let mut samples = Vec::new();
        for row in 0..4 {
            for column in 0..4 {
                let x = (width / 2 + column * core).saturating_sub(2 * core + halo);
                let y = (height / 2 + row * core).saturating_sub(2 * core + halo);
                let rect = PixelRect::new(x, y, side.min(width - x), side.min(height - y));
                let started = Instant::now();
                std::hint::black_box(source.develop_region(rect).expect("region develops"));
                samples.push(started.elapsed());
            }
        }
        let (median, p95) = summary(&mut samples);
        println!(
            "region {core}+2x{halo}: median {:.2} ms, p95 {:.2} ms over {} tiles",
            ms(median),
            ms(p95),
            samples.len()
        );
    }

    for &factor in source.layout().bin_factors() {
        let mut samples = Vec::new();
        let mut checksum = 0;
        for _ in 0..5 {
            let started = Instant::now();
            let level = source.bin(factor).expect("level bins");
            samples.push(started.elapsed());
            checksum = level.checksum();
        }
        let (median, _) = summary(&mut samples);
        let grid = source.bin_grid(factor).expect("supported factor");
        println!(
            "bin k={factor}: {}x{} at {:?}, median {:.1} ms, checksum {checksum:016x}",
            grid.dimensions().width(),
            grid.dimensions().height(),
            grid.origin(),
            ms(median)
        );
    }
}

fn summary(samples: &mut [Duration]) -> (Duration, Duration) {
    samples.sort();
    let p95 = (samples.len() * 95).div_ceil(100).saturating_sub(1);
    (samples[samples.len() / 2], samples[p95])
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}
