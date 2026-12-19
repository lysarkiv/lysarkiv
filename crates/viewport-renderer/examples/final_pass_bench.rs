//! CPU time of the final pass with and without a LUT (#370): the same
//! synthetic scene and edit (the latest process, so with its tone curve),
//! once without a LUT and once with a generated LUT of 33 and 65 points on
//! the Display (sRGB) and F-Log2 inputs, at full strength. One thread, so
//! the numbers are per core; export, `pwl render` and previews spread the
//! pass over every core. Prints, per case, the median nanoseconds per
//! pixel, the extra cost over no LUT, and an FNV-1a hash of the output
//! bytes, so a change to the LUT path can show its bytes are unchanged.
//! The GPU twin is `stage_bench`'s `lut_strength_drag_frame`.
//!
//! ```text
//! cargo run --release --locked -p viewport-renderer --example final_pass_bench -- \
//!     [--repeats N] [--pixels N] [--only CASE]
//! ```

use std::time::{Duration, Instant};

use image_domain::{LookLut, Lut3d, LutInput, ProcessVersion, ToneAdjustments, ToneCurve};
use viewport_renderer::final_pass_rgb8;

/// A photo-like scene, 2000 pixels wide: brightness and colour that vary
/// smoothly over the frame (from 8 stops under to 4 over mid grey, a few
/// values below black) with a little per-pixel noise, so neighbouring
/// pixels mostly fall in the same LUT cell, as in a real photo.
fn scene(pixels: usize) -> Vec<[f32; 3]> {
    const WIDTH: usize = 2000;
    let mut state = 0x2545_f491_u32;
    let mut noise = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as f32 / u32::MAX as f32 - 0.5
    };
    (0..pixels)
        .map(|index| {
            let x = (index % WIDTH) as f32 / WIDTH as f32;
            let y = (index / WIDTH) as f32 / WIDTH as f32;
            let wave = |a: f32, b: f32| 0.5 + 0.5 * (a * x + b * y).sin() * (b * x - a * y).cos();
            let stops = -8.0 + 12.0 * wave(5.0, 3.0) + 0.05 * noise();
            let level = 0.18 * stops.exp2() - 0.002;
            [
                level * (0.5 + wave(2.0, 7.0) + 0.02 * noise()),
                level * (0.5 + wave(6.0, 1.0) + 0.02 * noise()),
                level * (0.5 + wave(3.0, 4.0) + 0.02 * noise()),
            ]
        })
        .collect()
}

/// A smooth look with cross-talk between channels, so every tetrahedron
/// and both ends of the table are exercised.
fn look(size: usize) -> &'static Lut3d {
    let table = Lut3d::from_fn(size, |[r, g, b]| {
        let s = |v: f32| v * v * (3.0 - 2.0 * v);
        [
            s(0.85 * r + 0.1 * g + 0.05 * b),
            s(0.05 * r + 0.9 * g + 0.05 * b),
            s(0.1 * r + 0.15 * g + 0.75 * b).powf(1.1),
        ]
    })
    .expect("valid LUT");
    Box::leak(Box::new(table))
}

fn fnv1a(bytes: &[[u8; 3]]) -> u64 {
    bytes
        .iter()
        .flatten()
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
        })
}

fn main() {
    let mut repeats = 9_usize;
    let mut pixels = 2_000_000_usize;
    let mut only = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| panic!("{arg} needs a value"));
        let mut number = || -> usize {
            value()
                .parse()
                .unwrap_or_else(|_| panic!("{arg} needs a number"))
        };
        match arg.as_str() {
            "--repeats" => repeats = number().max(1),
            "--pixels" => pixels = number().max(1),
            "--only" => only = Some(value()),
            other => panic!("unknown argument {other}"),
        }
    }

    let image = scene(pixels);
    let tone = ToneAdjustments::default().prepare();
    let tone_curve = ToneCurve::for_process(ProcessVersion::LATEST);
    let mut cases: Vec<(String, Option<LookLut>)> = vec![("no LUT".to_owned(), None)];
    for size in [33, 65] {
        let table = look(size);
        for input in [LutInput::Display, LutInput::FLog2] {
            cases.push((
                format!("{size}-point {}", input.id()),
                Some(LookLut {
                    table,
                    input,
                    strength: 1.0,
                }),
            ));
        }
    }

    let mut output = vec![[0_u8; 3]; pixels];
    let mut plain = None;
    println!("{pixels} pixels, median of {repeats}, one thread");
    for (name, lut) in cases {
        if only
            .as_ref()
            .is_some_and(|only| !name.contains(only.as_str()))
        {
            continue;
        }
        let mut times: Vec<Duration> = (0..repeats)
            .map(|_| {
                let started = Instant::now();
                let lut = lut.and_then(|lut| lut.prepare(tone_curve));
                for (out, pixel) in output.iter_mut().zip(&image) {
                    *out = final_pass_rgb8(
                        *pixel,
                        1.0,
                        &tone,
                        tone_curve,
                        lut.as_ref(),
                        None,
                        None,
                        None,
                    );
                }
                started.elapsed()
            })
            .collect();
        times.sort();
        let ns = times[times.len() / 2].as_secs_f64() * 1e9 / pixels as f64;
        let extra = plain.map_or(String::new(), |plain: f64| {
            format!("  +{:5.1} ns/px", ns - plain)
        });
        plain.get_or_insert(ns);
        println!(
            "{name:<18} {ns:6.1} ns/px{extra}  bytes {:#018x}",
            fnv1a(&output)
        );
    }
}
