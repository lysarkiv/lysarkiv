//! Calibrates Detail ▸ Noise Reduction (#321) on real captures and prints
//! numbers only (it writes no images).
//!
//! `cargo run --release -p raw-loader --example noise_reduction_probe --
//! [--size 1024] FILE[@EV]...`
//!
//! `@EV` brightens the developed linear pixels by `2^EV` first, for
//! captures the current processes render too dark (#342). For each file it
//! develops the centre crop under process 17 and prints, on the flattest
//! mid-tone 16 × 16 blocks (by the spread of their 4 × 4 means of a
//! smoothed `ℓ`):
//!
//! - the noise at the Luminance pre-pass's input: the standard deviations
//!   of `ℓ = log2(Y⁺ + floor)` and of the relative chroma `(R − Y, B − Y) /
//!   (Y⁺ + floor)` about their 7 × 7 box means, their ratio (what
//!   `CHROMA_NOISE_RATIO` models) and `ℓ`'s against the ISO noise model;
//! - Luminance 25, 50 and 75 (the rest at the defaults, sharpening off):
//!   the flat noise in `ℓ` and the edges' contrast (the gradient of `ℓ`
//!   along a smoothed reference's, on the 5 % of blocks with the most
//!   structure), each relative to Luminance 0;
//! - Colour 25 (the default, processes 6–16's automatic level), 50 and
//!   100: the flat chroma noise about the 7 × 7 means, and about each
//!   block's mean (blotches up to 16 pixels), relative to the input's; and
//!   the latter at Colour 50 with Smoothness 100.

use image_domain::{
    LUMINANCE, NOISE_FLOOR, NoiseReductionControls, ProcessVersion, SharpeningControls, SpatialLook,
};
use raw_loader::{MosaicSource, PixelRect, RawDecoder};

const BLOCK: usize = 16;

type Blocks = Vec<(usize, usize)>;

fn main() {
    let mut size = 1024_u32;
    let mut files = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--size" => size = args.next().and_then(|s| s.parse().ok()).expect("a size"),
            _ => files.push(arg),
        }
    }
    println!(
        "file\tcamera\tISO\tEV\tσℓ\tσℓ / model\tσc / σℓ\t\
         L25 noise ×\tL50 noise ×\tL75 noise ×\tL25 edge ×\tL50 edge ×\tL75 edge ×\t\
         C25 chroma ×\tC50 chroma ×\tC100 chroma ×\t\
         C25 blotch ×\tC50 blotch ×\tC100 blotch ×\tC50 S100 blotch ×"
    );
    for arg in files {
        let (path, ev) = match arg.rsplit_once('@') {
            Some((path, ev)) => (path.to_owned(), ev.parse::<f32>().expect("an EV")),
            None => (arg.clone(), 0.0),
        };
        let camera = RawDecoder.decode(&path).expect("decode");
        let source = MosaicSource::for_process(camera, ProcessVersion::V17).expect("mosaic");
        let iso = source.metadata().iso;
        let model = source.metadata().model.clone();
        let developed = source.developed_dimensions();
        let (w, h) = (size.min(developed.width()), size.min(developed.height()));
        let rect = PixelRect::new(
            (developed.width() - w) / 2,
            (developed.height() - h) / 2,
            w,
            h,
        );
        let gain = ev.exp2();
        let pixels: Vec<[f32; 3]> = source
            .develop_region(rect)
            .expect("develop")
            .pixels()
            .iter()
            .map(|p| p.map(|v| v * gain))
            .collect();
        let (w, h) = (w as usize, h as usize);
        let base = SpatialLook::for_process(ProcessVersion::V17)
            .expect("look")
            .with_sharpening(SharpeningControls {
                amount: 0.0,
                ..SharpeningControls::DEFAULT
            });
        let look = |controls: NoiseReductionControls| base.with_noise_reduction(controls);
        let defaults = NoiseReductionControls::DEFAULT;
        let render = |controls| look(controls).kernel(iso, 1.0).apply(w, h, &pixels);

        let input = signals(&pixels);
        // Blocks and edge directions from a heavily smoothed `ℓ`.
        let smooth = look(NoiseReductionControls {
            luminance: 100.0,
            luminance_detail: 0.0,
            ..defaults
        })
        .kernel(iso, 1.0)
        .apply(w, h, &pixels);
        let reference = signals(&smooth).0;
        let (flat, edges) = classify(&reference, w, h);
        let sigma_l = residual_std(&input.0, w, &flat);
        let sigma_c = 0.5 * (residual_std(&input.1, w, &flat) + residual_std(&input.2, w, &flat));
        let stops = iso.map_or(0.0, |iso| (iso.max(1) as f32 / 100.0).log2().max(0.0));
        let modelled = base.mask.noise * (0.5 * stops).exp2();

        let off = signals(&render(NoiseReductionControls {
            luminance: 0.0,
            ..defaults
        }));
        let n0 = residual_std(&off.0, w, &flat);
        let e0 = edge_gradient(&off.0, &reference, w, &edges);
        let mut row = vec![
            format!("{:.4}", sigma_l),
            format!("{:.2}", sigma_l / modelled),
            format!("{:.2}", sigma_c / sigma_l),
        ];
        let mut edge_columns = Vec::new();
        for luminance in [25.0, 50.0, 75.0] {
            let out = signals(&render(NoiseReductionControls {
                luminance,
                ..defaults
            }));
            row.push(format!("{:.3}", residual_std(&out.0, w, &flat) / n0));
            edge_columns.push(format!(
                "{:.3}",
                edge_gradient(&out.0, &reference, w, &edges) / e0
            ));
        }
        row.extend(edge_columns);
        let blotch = |s: &(Vec<f32>, Vec<f32>, Vec<f32>)| {
            0.5 * (block_std(&s.1, w, &flat) + block_std(&s.2, w, &flat))
        };
        let blotch_in = blotch(&input);
        let mut blotches = Vec::new();
        for (colour, smoothness) in [(25.0, 50.0), (50.0, 50.0), (100.0, 50.0), (50.0, 100.0)] {
            let out = signals(&render(NoiseReductionControls {
                colour,
                colour_smoothness: smoothness,
                ..defaults
            }));
            if smoothness == 50.0 {
                let c = 0.5 * (residual_std(&out.1, w, &flat) + residual_std(&out.2, w, &flat));
                row.push(format!("{:.3}", c / sigma_c));
            }
            blotches.push(format!("{:.3}", blotch(&out) / blotch_in));
        }
        row.extend(blotches);
        let name = std::path::Path::new(&path)
            .file_stem()
            .map_or_else(String::new, |stem| stem.to_string_lossy().into_owned());
        println!(
            "{name}\t{model}\t{}\t{ev:+.2}\t{}",
            iso.map_or_else(|| "-".to_owned(), |iso| iso.to_string()),
            row.join("\t")
        );
    }
}

/// `ℓ`, `cr` and `cb` per pixel, as the Luminance pre-pass sees them.
fn signals(rgb: &[[f32; 3]]) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
    let mut l = Vec::with_capacity(rgb.len());
    let mut cr = Vec::with_capacity(rgb.len());
    let mut cb = Vec::with_capacity(rgb.len());
    for p in rgb {
        let y = p[0] * LUMINANCE[0] + p[1] * LUMINANCE[1] + p[2] * LUMINANCE[2];
        let base = y.max(0.0) + NOISE_FLOOR;
        l.push(base.log2());
        cr.push((p[0] - y) / base);
        cb.push((p[2] - y) / base);
    }
    (l, cr, cb)
}

/// The flattest 15 % of the mid-tone blocks and the 5 % with the most
/// structure, by the spread of their 4 × 4 means.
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
    let midtone = |mean: f32| (0.03_f32.log2()..0.7_f32.log2()).contains(&mean);
    let candidates: Vec<_> = scored.iter().filter(|s| midtone(s.1)).collect();
    let flat = candidates[..(candidates.len() * 15 / 100).max(1)]
        .iter()
        .map(|s| s.2)
        .collect();
    let edges = scored[scored.len() - (scored.len() * 5 / 100).max(1)..]
        .iter()
        .rev()
        .map(|s| s.2)
        .collect();
    (flat, edges)
}

/// The standard deviation of `v` about its 7 × 7 box mean, over `blocks`.
fn residual_std(v: &[f32], w: usize, blocks: &[(usize, usize)]) -> f32 {
    let mut sum = 0.0_f64;
    let mut count = 0_usize;
    for &(bx, by) in blocks {
        for y in by * BLOCK..(by + 1) * BLOCK {
            for x in bx * BLOCK..(bx + 1) * BLOCK {
                let mut mean = 0.0;
                for dy in 0..7 {
                    for dx in 0..7 {
                        mean += v[(y + dy - 3) * w + x + dx - 3];
                    }
                }
                let residual = f64::from(v[y * w + x] - mean / 49.0);
                sum += residual * residual;
                count += 1;
            }
        }
    }
    (sum / count.max(1) as f64).sqrt() as f32
}

/// The standard deviation of `v` about each block's mean, over `blocks`:
/// colour blotches up to the block's size count too.
fn block_std(v: &[f32], w: usize, blocks: &[(usize, usize)]) -> f32 {
    let mut sum = 0.0_f64;
    let mut count = 0_usize;
    for &(bx, by) in blocks {
        let values: Vec<f64> = (by * BLOCK..(by + 1) * BLOCK)
            .flat_map(|y| (bx * BLOCK..(bx + 1) * BLOCK).map(move |x| f64::from(v[y * w + x])))
            .collect();
        let mean = values.iter().sum::<f64>() / values.len() as f64;
        sum += values.iter().map(|x| (x - mean).powi(2)).sum::<f64>();
        count += values.len();
    }
    (sum / count.max(1) as f64).sqrt() as f32
}

/// The mean of `ℓ`'s gradient along the reference's, over `blocks`.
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
