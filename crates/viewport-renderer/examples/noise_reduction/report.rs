use std::path::Path;

use super::cpu::{self, Algorithm, Frame};
use super::gpu::Gpu;

pub fn quality(
    gpu: &Gpu,
    name: &str,
    reference: &Frame,
    native: Option<u32>,
    out: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(iso) = native {
        let mut columns = vec![reference.clone()];
        columns.extend(
            Algorithm::ALL
                .map(|algorithm| gpu.apply(reference, algorithm, cpu::noise(iso, 1.0), 1.0)),
        );
        write_page(
            &out.join(format!("{name}-native.png")),
            "NATIVE CAPTURE - NO ADDED NOISE",
            &[columns],
            &[iso],
        )?;
    }
    for correlated in [false, true] {
        let kind = if correlated { "correlated" } else { "white" };
        let mut rows = Vec::new();
        for iso in [3200, 6400, 12800] {
            let sigma = cpu::noise(iso, 1.0);
            let native_sigma = cpu::noise(native.unwrap_or(100), 1.0);
            let added = if native.is_some() {
                std::array::from_fn(|c| {
                    (sigma[c] * sigma[c] - native_sigma[c] * native_sigma[c])
                        .max(0.0)
                        .sqrt()
                })
            } else {
                sigma
            };
            let noisy = cpu::noisy(reference, added, correlated);
            print_metrics((name, kind, iso), "input", 0.0, reference, &noisy, native);
            let mut columns = vec![noisy.clone()];
            for algorithm in Algorithm::ALL {
                for strength in [1.0, 2.0, 3.0] {
                    let result = gpu.apply(&noisy, algorithm, sigma, strength);
                    print_metrics(
                        (name, kind, iso),
                        algorithm.name(),
                        strength,
                        reference,
                        &result,
                        native,
                    );
                    if strength == 1.0 {
                        columns.push(result);
                    }
                }
            }
            columns.push(reference.clone());
            rows.push(columns);
        }
        write_page(
            &out.join(format!("{name}-{kind}.png")),
            &format!(
                "SIMULATED {} NOISE - NOT NATIVE HIGH ISO",
                kind.to_uppercase()
            ),
            &rows,
            &[3200, 6400, 12800],
        )?;
    }
    Ok(())
}

fn write_page(
    path: &Path,
    title: &str,
    rows: &[Vec<Frame>],
    isos: &[u32],
) -> Result<(), Box<dyn std::error::Error>> {
    let reference = &rows[0][0];
    let width = reference.width * rows[0].len();
    let height = 68 + (reference.height + 24) * rows.len();
    let mut bytes = vec![28_u8; width * height * 3];
    text(&mut bytes, width, 4, 4, title);
    for (i, label) in ["INPUT", "BILATERAL", "WAVELET", "NLM", "REFERENCE"]
        .iter()
        .take(rows[0].len())
        .enumerate()
    {
        text(&mut bytes, width, i * reference.width + 4, 28, label);
    }
    for (row, columns) in rows.iter().enumerate() {
        let top = 48 + row * (reference.height + 24);
        text(&mut bytes, width, 4, top, &format!("ISO {}", isos[row]));
        for (column, frame) in columns.iter().enumerate() {
            for y in 0..frame.height {
                for x in 0..frame.width {
                    let at = ((top + 20 + y) * width + column * frame.width + x) * 3;
                    for c in 0..3 {
                        let linear = (frame.rgb[y * frame.width + x][c] * 2.0).clamp(0.0, 1.0);
                        let srgb = if linear <= 0.0031308 {
                            12.92 * linear
                        } else {
                            1.055 * linear.powf(1.0 / 2.4) - 0.055
                        };
                        bytes[at + c] = (srgb * 255.0).round() as u8;
                    }
                }
            }
        }
    }
    text(
        &mut bytes,
        width,
        4,
        height - 20,
        "STRENGTH 1 - EXPOSURE +1 EV - 1 IMAGE PIXEL PER PIXEL",
    );
    let mut encoder = png::Encoder::new(
        std::io::BufWriter::new(std::fs::File::create(path)?),
        width as u32,
        height as u32,
    );
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&bytes)?;
    Ok(())
}

// Small project-drawn bitmap labels keep the evidence self-describing
// without bringing a font renderer or new font asset into the experiment.
fn text(bytes: &mut [u8], width: usize, left: usize, top: usize, text: &str) {
    for (i, ch) in text.chars().enumerate() {
        let glyph: [u8; 7] = match ch {
            'A' => [14, 17, 17, 31, 17, 17, 17],
            'B' => [30, 17, 17, 30, 17, 17, 30],
            'C' => [14, 17, 16, 16, 16, 17, 14],
            'D' => [30, 17, 17, 17, 17, 17, 30],
            'E' => [31, 16, 16, 30, 16, 16, 31],
            'F' => [31, 16, 16, 30, 16, 16, 16],
            'G' => [14, 17, 16, 23, 17, 17, 14],
            'H' => [17, 17, 17, 31, 17, 17, 17],
            'I' => [14, 4, 4, 4, 4, 4, 14],
            'J' => [7, 2, 2, 2, 18, 18, 12],
            'K' => [17, 18, 20, 24, 20, 18, 17],
            'L' => [16, 16, 16, 16, 16, 16, 31],
            'M' => [17, 27, 21, 21, 17, 17, 17],
            'N' => [17, 25, 25, 21, 19, 19, 17],
            'O' => [14, 17, 17, 17, 17, 17, 14],
            'P' => [30, 17, 17, 30, 16, 16, 16],
            'Q' => [14, 17, 17, 17, 21, 18, 13],
            'R' => [30, 17, 17, 30, 20, 18, 17],
            'S' => [15, 16, 16, 14, 1, 1, 30],
            'T' => [31, 4, 4, 4, 4, 4, 4],
            'U' => [17, 17, 17, 17, 17, 17, 14],
            'V' => [17, 17, 17, 17, 17, 10, 4],
            'W' => [17, 17, 17, 21, 21, 27, 17],
            'X' => [17, 17, 10, 4, 10, 17, 17],
            'Y' => [17, 17, 10, 4, 4, 4, 4],
            'Z' => [31, 1, 2, 4, 8, 16, 31],
            '0' => [14, 17, 19, 21, 25, 17, 14],
            '1' => [4, 12, 4, 4, 4, 4, 14],
            '2' => [14, 17, 1, 2, 4, 8, 31],
            '3' => [30, 1, 1, 14, 1, 1, 30],
            '4' => [2, 6, 10, 18, 31, 2, 2],
            '5' => [31, 16, 16, 30, 1, 1, 30],
            '6' => [14, 16, 16, 30, 17, 17, 14],
            '7' => [31, 1, 2, 4, 8, 8, 8],
            '8' => [14, 17, 17, 14, 17, 17, 14],
            '9' => [14, 17, 17, 15, 1, 1, 14],
            '-' => [0, 0, 0, 31, 0, 0, 0],
            '+' => [0, 4, 4, 31, 4, 4, 0],
            ' ' => [0; 7],
            _ => panic!("missing evidence-label glyph {ch}"),
        };
        for (y, bits) in glyph.into_iter().enumerate() {
            for x in 0..5 {
                if bits & (1 << (4 - x)) != 0 {
                    for dy in 0..2 {
                        for dx in 0..2 {
                            let col = left + i * 12 + x * 2 + dx;
                            if col < width {
                                let at = ((top + y * 2 + dy) * width + col) * 3;
                                bytes[at..at + 3].fill(230);
                            }
                        }
                    }
                }
            }
        }
    }
}

fn print_metrics(
    (name, kind, iso): (&str, &str, u32),
    algorithm: &str,
    strength: f32,
    reference: &Frame,
    result: &Frame,
    native: Option<u32>,
) {
    let (luma, chroma, gradient) = metrics(reference, result, native);
    println!(
        "quality\t{name}\t{kind}\t{iso}\t{algorithm}\t{strength}\t{luma:.6}\t{chroma:.6}\t{gradient:.6}"
    );
}

/// Structure threshold, in log2 stops between neighbours. A photograph's
/// reference still holds its own capture noise (`native` ISO): a neighbour
/// difference of two independent samples has sigma sqrt(2)*sigma_native, so
/// only differences above three times that count as structure. Luma and colour
/// errors on photographs still include that native noise.
pub fn structure_threshold(native: Option<u32>) -> f64 {
    native.map_or(0.02, |iso| {
        0.02_f64.max(3.0 * 2.0_f64.sqrt() * f64::from(cpu::noise(iso, 1.0)[0]))
    })
}

pub fn metrics(reference: &Frame, result: &Frame, native: Option<u32>) -> (f64, f64, f64) {
    let threshold = structure_threshold(native);
    assert_eq!(
        (reference.width, reference.height),
        (result.width, result.height)
    );
    let clean: Vec<_> = reference.rgb.iter().map(|&p| cpu::signal(p)).collect();
    let filtered: Vec<_> = result.rgb.iter().map(|&p| cpu::signal(p)).collect();
    let (mut luma, mut chroma, mut projection, mut energy) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
    let mut count = 0;
    // Exclude the photograph crop's boundary, where no neighbour outside the
    // crop was supplied. Tile seams are checked independently, including edges.
    for y in 8..reference.height - 8 {
        for x in 8..reference.width - 8 {
            let i = y * reference.width + x;
            count += 1;
            luma += f64::from(filtered[i][0] - clean[i][0]).powi(2);
            for c in 1..3 {
                chroma += f64::from(filtered[i][c] - clean[i][c]).powi(2);
            }
            for offset in [1, reference.width] {
                let d = f64::from(clean[i + offset][0] - clean[i][0]);
                if d.abs() > threshold {
                    projection += d * f64::from(filtered[i + offset][0] - filtered[i][0]);
                    energy += d * d;
                }
            }
        }
    }
    (
        (luma / count as f64).sqrt(),
        (chroma / (2 * count) as f64).sqrt(),
        if energy > 0.0 {
            projection / energy
        } else {
            1.0
        },
    )
}
