//! Measures what default sharpening does to flat-area noise and to edge
//! acutance (#176), under process 10 and process 11, on the centre of each
//! RAW file at its own ISO and, with `--iso`, at higher ISOs simulated by
//! adding the noise model's extra luminance noise (white, or with
//! `--correlated` softened like a demosaic's).
//!
//! `cargo run --release -p raw-loader --example sharpening_noise_probe --
//! [--iso 400,1600,3200] [--correlated] [--size 1024] [--crops DIR] FILE...`
//!
//! For each file and ISO it prints the flat-patch noise (the standard
//! deviation of `ℓ = log2(Y + floor)` about a 7 × 7 local mean, on the 15 %
//! of the mid-tone 16 × 16 blocks with the least structure) and the edges'
//! contrast (the gradient of `ℓ` along the unsharpened capture's, on the 5 %
//! of blocks with the most structure), each relative to
//! the same develop with Amount 0. With `--crops`, it writes 256 × 256 PPMs
//! of the flattest and edgiest blocks' neighbourhoods, Amount 0, process 10
//! and process 11, at +1 EV in sRGB.

use image_domain::{LUMINANCE, ProcessVersion, SharpeningControls, SpatialLook};
use raw_loader::{MosaicSource, PixelRect, RawDecoder};

const BLOCK: usize = 16;

/// Block coordinates, in blocks.
type Blocks = Vec<(usize, usize)>;

fn main() {
    let mut isos: Vec<u32> = Vec::new();
    let mut correlated = false;
    let mut size = 1024_u32;
    let mut crops: Option<std::path::PathBuf> = None;
    let mut files = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--iso" => {
                isos = args
                    .next()
                    .expect("--iso needs a list")
                    .split(',')
                    .map(|iso| iso.parse().expect("an ISO"))
                    .collect();
            }
            "--correlated" => correlated = true,
            "--size" => size = args.next().and_then(|s| s.parse().ok()).expect("a size"),
            "--crops" => crops = args.next().map(Into::into),
            _ => files.push(arg),
        }
    }
    println!(
        "file\tnative ISO\tISO\tnoise σ (Amount 0)\tnoise ×, process 10\tnoise ×, process 11\t\
         edge ×, process 10\tedge ×, process 11\tsharpening kept"
    );
    for path in files {
        let camera = RawDecoder.decode(&path).expect("decode");
        let source = MosaicSource::for_process(camera, ProcessVersion::V11).expect("mosaic");
        let native = source.metadata().iso;
        let developed = source.developed_dimensions();
        let (w, h) = (size.min(developed.width()), size.min(developed.height()));
        let rect = PixelRect::new(
            (developed.width() - w) / 2,
            (developed.height() - h) / 2,
            w,
            h,
        );
        let region = source.develop_region(rect).expect("develop");
        let (w, h) = (w as usize, h as usize);
        let mut targets: Vec<Option<u32>> = vec![native];
        targets.extend(
            isos.iter()
                .filter(|&&iso| native.is_none_or(|native| iso > native))
                .map(|&iso| Some(iso)),
        );
        let name = std::path::Path::new(&path)
            .file_stem()
            .map_or_else(String::new, |stem| stem.to_string_lossy().into_owned());
        let v10 = SpatialLook::for_process(ProcessVersion::V10).expect("look");
        let v11 = SpatialLook::for_process(ProcessVersion::V11).expect("look");
        let off = v11.with_sharpening(SharpeningControls {
            amount: 0.0,
            ..SharpeningControls::DEFAULT
        });
        let floor = v11.sharpening.floor;
        let logs = |rgb: &[[f32; 3]]| -> Vec<f32> {
            rgb.iter()
                .map(|p| {
                    let y = p[0] * LUMINANCE[0] + p[1] * LUMINANCE[1] + p[2] * LUMINANCE[2];
                    (y.max(0.0) + floor).log2()
                })
                .collect()
        };
        // The blocks, and the edges' direction, come from the capture as
        // shot, unsharpened.
        let reference = logs(&off.kernel(native, 1.0).apply(w, h, region.pixels()));
        let (flat, edges) = classify(&reference, w, h);
        for iso in targets {
            let pixels = with_added_noise(region.pixels(), w, h, native, iso, correlated);
            let render = |look: SpatialLook| look.kernel(iso, 1.0).apply(w, h, &pixels);
            let (plain, ten, eleven) = (render(off), render(v10), render(v11));
            let (l0, l10, l11) = (logs(&plain), logs(&ten), logs(&eleven));
            let noise = |l: &[f32]| residual_std(l, w, h, &flat);
            let acutance = |l: &[f32]| edge_gradient(l, &reference, w, &edges);
            let (n0, a0) = (noise(&l0), acutance(&l0));
            let (a10, a11) = (acutance(&l10), acutance(&l11));
            println!(
                "{name}\t{}\t{}\t{n0:.4}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.0} %",
                native.map_or_else(|| "-".to_owned(), |iso| iso.to_string()),
                iso.map_or_else(|| "-".to_owned(), |iso| iso.to_string()),
                noise(&l10) / n0,
                noise(&l11) / n0,
                a10 / a0,
                a11 / a0,
                100.0 * (a11 - a0) / (a10 - a0),
            );
            if let Some(dir) = &crops {
                std::fs::create_dir_all(dir).expect("crop directory");
                let iso = iso.map_or(0, |iso| iso);
                for (what, blocks) in [("flat", &flat), ("edge", &edges)] {
                    let &(bx, by) = blocks.first().expect("a block");
                    let (cx, cy) = (bx * BLOCK + BLOCK / 2, by * BLOCK + BLOCK / 2);
                    eprintln!(
                        "{name} ISO {iso} {what} crop centred on developed ({}, {})",
                        rect.x as usize + cx,
                        rect.y as usize + cy
                    );
                    for (process, rgb) in [("amount0", &plain), ("p10", &ten), ("p11", &eleven)] {
                        let file = dir.join(format!("{name}-iso{iso}-{what}-{process}.ppm"));
                        write_crop(&file, rgb, w, h, cx, cy);
                    }
                }
            }
        }
    }
}

/// Multiplies each pixel by `2^n`, `n` Gaussian in `ℓ` with the variance
/// the noise model (0.015 stops at ISO 100, doubling in variance per stop)
/// adds from `native` to `iso`; optionally softened by a `[1 2 1] / 4`
/// binomial filter each way and rescaled to the same deviation.
fn with_added_noise(
    pixels: &[[f32; 3]],
    w: usize,
    h: usize,
    native: Option<u32>,
    iso: Option<u32>,
    correlated: bool,
) -> Vec<[f32; 3]> {
    let (Some(native), Some(iso)) = (native, iso) else {
        return pixels.to_vec();
    };
    if iso <= native {
        return pixels.to_vec();
    }
    let sigma = 0.015 * ((iso - native) as f32 / 100.0).sqrt();
    let mut state = 0x2545_f491_4f6c_dd1d_u64 ^ u64::from(iso);
    let mut uniform = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        ((state >> 40) as f32 + 0.5) / (1u64 << 24) as f32
    };
    let mut noise: Vec<f32> = (0..w * h)
        .map(|_| {
            let (u, v) = (uniform(), uniform());
            (-2.0 * u.ln()).sqrt() * (std::f32::consts::TAU * v).cos()
        })
        .collect();
    if correlated {
        let tap = |n: &[f32], i: usize, step: usize, len: usize, at: usize| {
            let before = if at == 0 { i } else { i - step };
            let after = if at + 1 == len { i } else { i + step };
            0.25 * n[before] + 0.5 * n[i] + 0.25 * n[after]
        };
        let across: Vec<f32> = (0..w * h).map(|i| tap(&noise, i, 1, w, i % w)).collect();
        noise = (0..w * h).map(|i| tap(&across, i, w, h, i / w)).collect();
        // The binomial filter's gain on white noise, each way: √(3/8).
        let gain = 3.0 / 8.0;
        noise.iter_mut().for_each(|n| *n /= gain);
    }
    pixels
        .iter()
        .zip(&noise)
        .map(|(pixel, n)| pixel.map(|value| value * (sigma * n).exp2()))
        .collect()
}

/// The 16 × 16 blocks (away from the border) with the least structure (the
/// flattest 15 %) and the most (the edgiest 5 %), most extreme first, by
/// the spread of their 4 × 4 means of `ℓ`, which averaging spares the noise.
fn classify(l: &[f32], w: usize, h: usize) -> (Blocks, Blocks) {
    let mut scored = Vec::new();
    for by in 1..h / BLOCK - 1 {
        for bx in 1..w / BLOCK - 1 {
            let means: Vec<f32> = (0..BLOCK / 4)
                .flat_map(|cy| (0..BLOCK / 4).map(move |cx| (cx, cy)))
                .map(|(cx, cy)| {
                    let mut sum = 0.0;
                    for y in 0..4 {
                        for x in 0..4 {
                            sum += l[(by * BLOCK + cy * 4 + y) * w + bx * BLOCK + cx * 4 + x];
                        }
                    }
                    sum / 16.0
                })
                .collect();
            let mean = means.iter().sum::<f32>() / means.len() as f32;
            let spread = means.iter().map(|m| (m - mean).powi(2)).sum::<f32>();
            scored.push((spread, mean, (bx, by)));
        }
    }
    scored.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Flat blocks in the mid-tones, where `ℓ` shows the noise.
    let midtone = |mean: f32| (0.03_f32.log2()..0.7_f32.log2()).contains(&mean);
    let candidates: Vec<_> = scored.iter().filter(|s| midtone(s.1)).collect();
    let flat = candidates[..candidates.len() * 15 / 100]
        .iter()
        .map(|s| s.2)
        .collect();
    let edges = scored[scored.len() - scored.len() * 5 / 100..]
        .iter()
        .rev()
        .map(|s| s.2)
        .collect();
    (flat, edges)
}

/// The standard deviation of `ℓ` about its 7 × 7 box mean, over `blocks`.
fn residual_std(l: &[f32], w: usize, _h: usize, blocks: &[(usize, usize)]) -> f32 {
    let mut sum = 0.0_f64;
    let mut count = 0_usize;
    for &(bx, by) in blocks {
        for y in by * BLOCK..(by + 1) * BLOCK {
            for x in bx * BLOCK..(bx + 1) * BLOCK {
                let mut mean = 0.0;
                for dy in 0..7 {
                    for dx in 0..7 {
                        mean += l[(y + dy - 3) * w + x + dx - 3];
                    }
                }
                let residual = f64::from(l[y * w + x] - mean / 49.0);
                sum += residual * residual;
                count += 1;
            }
        }
    }
    (sum / count as f64).sqrt() as f32
}

/// The mean of `ℓ`'s gradient along the unsharpened capture's, over
/// `blocks`: the edges' contrast, in which noise, uncorrelated with the
/// edges, averages away.
fn edge_gradient(l: &[f32], reference: &[f32], w: usize, blocks: &[(usize, usize)]) -> f32 {
    let mut along = 0.0_f64;
    let mut norm = 0.0_f64;
    for &(bx, by) in blocks {
        for y in by * BLOCK..(by + 1) * BLOCK {
            for x in bx * BLOCK..(bx + 1) * BLOCK {
                let i = y * w + x;
                let (dx, dy) = (l[i + 1] - l[i - 1], l[i + w] - l[i - w]);
                let (rx, ry) = (
                    reference[i + 1] - reference[i - 1],
                    reference[i + w] - reference[i - w],
                );
                along += f64::from(dx * rx + dy * ry);
                norm += f64::from(rx * rx + ry * ry).sqrt();
            }
        }
    }
    (along / norm) as f32
}

/// A 256 × 256 sRGB PPM around `(cx, cy)`, at +1 EV.
fn write_crop(path: &std::path::Path, rgb: &[[f32; 3]], w: usize, h: usize, cx: usize, cy: usize) {
    const SIDE: usize = 256;
    let x0 = cx.saturating_sub(SIDE / 2).min(w.saturating_sub(SIDE));
    let y0 = cy.saturating_sub(SIDE / 2).min(h.saturating_sub(SIDE));
    let encode = |linear: f32| {
        let v = (2.0 * linear).clamp(0.0, 1.0);
        let s = if v <= 0.003_130_8 {
            12.92 * v
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        (s * 255.0).round() as u8
    };
    let mut bytes = format!("P6\n{SIDE} {SIDE}\n255\n").into_bytes();
    for y in y0..y0 + SIDE.min(h) {
        for x in x0..x0 + SIDE.min(w) {
            bytes.extend(rgb[y * w + x].map(encode));
        }
    }
    std::fs::write(path, bytes).expect("write crop");
}
