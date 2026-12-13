//! Native ISO-ladder measurement for #321: same scene, same camera, rising
//! ISO, no clean reference. Prints numbers only and never writes images,
//! crops or input names, so private captures can be measured without leaving
//! the machine. See docs/tech/noise-reduction-evaluation.md.

use std::path::PathBuf;

use image_domain::ProcessVersion;
use raw_loader::{MosaicSource, PixelRect, RawDecoder};

use super::cpu::{self, Algorithm, Frame};
use super::gpu::Gpu;

/// Analysis core per window; filters see an extra `HALO` on every side.
pub const CORE: usize = 768;
pub const HALO: usize = 16;
/// Largest per-window shift searched when aligning to the reference frame
/// (hand-held ladders move by tens of pixels between frames).
pub const SEARCH: usize = 64;
const BLOCK: usize = 16;
const GRID: (usize, usize) = (4, 3);
const STRENGTHS: [f32; 2] = [1.0, 2.0];
/// Windows whose smoothed luminance matches the reference less well than this
/// (subject movement, focus change) are left out of every measure.
const MIN_MATCH: f64 = 0.9;

type Signal = Vec<[f32; 3]>;
/// Block origin with its luma and colour edge energy.
type Scored = ((usize, usize), f64, f64);

#[derive(Default, Clone, Copy)]
struct Sums {
    flat_luma: f64,
    flat_chroma: f64,
    flat_count: f64,
    luma_projection: f64,
    luma_energy: f64,
    chroma_projection: f64,
    chroma_energy: f64,
}

impl Sums {
    fn add(&mut self, other: Self) {
        self.flat_luma += other.flat_luma;
        self.flat_chroma += other.flat_chroma;
        self.flat_count += other.flat_count;
        self.luma_projection += other.luma_projection;
        self.luma_energy += other.luma_energy;
        self.chroma_projection += other.chroma_projection;
        self.chroma_energy += other.chroma_energy;
    }

    fn flat(&self) -> (f64, f64) {
        (
            (self.flat_luma / self.flat_count).sqrt(),
            (self.flat_chroma / (2.0 * self.flat_count)).sqrt(),
        )
    }
}

struct Blocks {
    flat: Vec<(usize, usize)>,
    luma_detail: Vec<(usize, usize)>,
    chroma_detail: Vec<(usize, usize)>,
}

pub fn ladder(
    gpu: &Gpu,
    paths: &[PathBuf],
    time: impl Fn(&MosaicSource, [f32; 3], &str) -> Result<(), Box<dyn std::error::Error>>,
) -> Result<(), Box<dyn std::error::Error>> {
    if paths.len() < 2 {
        return Err("--native needs at least two frames of one scene".into());
    }
    let mut sources = paths
        .iter()
        .map(|path| {
            let source = MosaicSource::for_process(RawDecoder.decode(path)?, ProcessVersion::V16)?;
            let iso = source.metadata().iso.ok_or("native frame has no ISO")?;
            Ok((iso, source))
        })
        .collect::<Result<Vec<_>, Box<dyn std::error::Error>>>()?;
    sources.sort_by_key(|(iso, _)| *iso);
    let d = sources[0].1.developed_dimensions();
    if sources.iter().any(|(_, s)| s.developed_dimensions() != d) {
        return Err("--native frames must share developed dimensions".into());
    }
    let (width, height) = (d.width() as usize, d.height() as usize);
    let pad = HALO + SEARCH;
    let margin = 64.max(pad);
    let origins: Vec<(usize, usize)> = (0..GRID.1)
        .flat_map(|row| {
            (0..GRID.0).map(move |column| {
                (
                    margin + column * (width - 2 * margin - CORE) / (GRID.0 - 1),
                    margin + row * (height - 2 * margin - CORE) / (GRID.1 - 1),
                )
            })
        })
        .collect();
    // The lowest ISO is the structure reference for every other frame; the
    // lowest frame itself is compared against the next one up.
    let references = [0, 1].map(|k| {
        origins
            .iter()
            .map(|&(x, y)| region(&sources[k].1, x, y, pad).map(|f| signals(&f)))
            .collect::<Result<Vec<_>, _>>()
    });
    let [first, second] = references;
    let references = [first?, second?];
    println!(
        "native-frames\t{}\twindows\t{}\tcore\t{CORE}\tblock\t{BLOCK}\treference_ISO\t{}",
        sources.len(),
        origins.len(),
        sources[0].0
    );
    println!(
        "native\tISO\treference_ISO\talgorithm\tstrength\tflat_luma_hp_stops\tflat_chroma_hp\tflat_luma_reduction\tflat_chroma_reduction\tluma_detail_retained\tcolour_detail_retained"
    );
    for (k, (iso, source)) in sources.iter().enumerate() {
        let reference_index = usize::from(k == 0);
        let sigma = cpu::noise(*iso, 1.0);
        let mut input_sums = Sums::default();
        let (mut used, mut rejected) = (0, 0);
        let mut output_sums = vec![Sums::default(); Algorithm::ALL.len() * STRENGTHS.len()];
        let (mut shifts, mut offsets, mut alignment, mut correlations) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (w, &(x, y)) in origins.iter().enumerate() {
            let frame = region(source, x, y, HALO)?;
            let span = CORE + 2 * HALO;
            let input = crop(&signals(&frame), span, HALO, HALO, CORE);
            let reference_window = &references[reference_index][w];
            let (dx, dy, offset, ncc) = align(reference_window, &input);
            // Alignment statistics describe accepted windows only.
            if ncc < MIN_MATCH {
                rejected += 1;
                continue;
            }
            used += 1;
            shifts.push(dx.abs().max(dy.abs()));
            offsets.push(offset);
            correlations.push(ncc);
            let reference = shifted(
                reference_window,
                CORE + 2 * pad,
                pad as f64 + dx,
                pad as f64 + dy,
                CORE,
            );
            let blocks = classify(&reference);
            let smooth_reference = blur(&reference, CORE, DETAIL_RADIUS);
            let threshold = structure_threshold(&smooth_reference, &blocks);
            let sums = measure(&smooth_reference, &input, &blocks, threshold);
            alignment.push(sums.luma_projection / sums.luma_energy);
            input_sums.add(sums);
            for (a, algorithm) in Algorithm::ALL.into_iter().enumerate() {
                for (s, strength) in STRENGTHS.into_iter().enumerate() {
                    let output = gpu.apply(&frame, algorithm, sigma, strength);
                    let output = crop(&signals(&output), span, HALO, HALO, CORE);
                    output_sums[a * STRENGTHS.len() + s].add(measure(
                        &smooth_reference,
                        &output,
                        &blocks,
                        threshold,
                    ));
                }
            }
        }
        if used == 0 {
            println!("native-align\tISO\t{iso}\twindows_used\t0\twindows_rejected\t{rejected}");
            continue;
        }
        shifts.sort_by(f64::total_cmp);
        offsets.sort_by(f64::total_cmp);
        alignment.sort_by(f64::total_cmp);
        correlations.sort_by(f64::total_cmp);
        println!(
            "native-align\tISO\t{iso}\twindows_used\t{used}\twindows_rejected\t{rejected}\tmedian_shift_px\t{:.2}\tmax_shift_px\t{:.2}\tmin_smoothed_luma_correlation\t{:.3}\tmedian_log2_exposure_offset\t{:.3}\tmedian_input_gradient_projection\t{:.3}\tmodel_luma_sigma_stops\t{:.4}",
            shifts[shifts.len() / 2],
            shifts[shifts.len() - 1],
            correlations[0],
            offsets[offsets.len() / 2],
            alignment[alignment.len() / 2],
            sigma[0],
        );
        let reference_iso = sources[reference_index].0;
        let (input_luma, input_chroma) = input_sums.flat();
        println!(
            "native\t{iso}\t{reference_iso}\tinput\t0\t{input_luma:.5}\t{input_chroma:.5}\t0\t0\t1\t1"
        );
        for (a, algorithm) in Algorithm::ALL.into_iter().enumerate() {
            for (s, strength) in STRENGTHS.into_iter().enumerate() {
                let sums = output_sums[a * STRENGTHS.len() + s];
                let (luma, chroma) = sums.flat();
                println!(
                    "native\t{iso}\t{reference_iso}\t{}\t{strength}\t{luma:.5}\t{chroma:.5}\t{:.4}\t{:.4}\t{:.4}\t{:.4}",
                    algorithm.name(),
                    1.0 - luma / input_luma,
                    1.0 - chroma / input_chroma,
                    sums.luma_projection / input_sums.luma_projection,
                    sums.chroma_projection / input_sums.chroma_projection,
                );
            }
        }
    }
    for (iso, source) in &sources {
        time(source, cpu::noise(*iso, 1.0), &format!("native-ISO{iso}"))?;
    }
    Ok(())
}

fn region(
    source: &MosaicSource,
    x: usize,
    y: usize,
    pad: usize,
) -> Result<Frame, Box<dyn std::error::Error>> {
    let size = CORE + 2 * pad;
    let rect = PixelRect::new((x - pad) as u32, (y - pad) as u32, size as u32, size as u32);
    Ok(Frame {
        width: size,
        height: size,
        rgb: source.develop_region(rect)?.pixels().to_vec(),
    })
}

fn signals(frame: &Frame) -> Signal {
    frame.rgb.iter().map(|&p| cpu::signal(p)).collect()
}

fn crop(plane: &[[f32; 3]], width: usize, x: usize, y: usize, size: usize) -> Signal {
    (y..y + size)
        .flat_map(|row| {
            plane[row * width + x..row * width + x + size]
                .iter()
                .copied()
        })
        .collect()
}

fn blur(plane: &[[f32; 3]], size: usize, radius: isize) -> Signal {
    (0..size * size)
        .map(|i| {
            let (x, y) = ((i % size) as isize, (i / size) as isize);
            let mut sum = [0.0; 3];
            let mut count = 0.0;
            for dy in -radius..=radius {
                for dx in -radius..=radius {
                    let (sx, sy) = (x + dx, y + dy);
                    if sx >= 0 && sy >= 0 && sx < size as isize && sy < size as isize {
                        let p = plane[sy as usize * size + sx as usize];
                        for c in 0..3 {
                            sum[c] += p[c];
                        }
                        count += 1.0;
                    }
                }
            }
            sum.map(|v| v / count)
        })
        .collect()
}

/// Integer shift of the reference that best matches the frame's smoothed log
/// luminance by normalised cross-correlation, searched coarse to fine. Returns
/// the shift, the mean exposure difference and the correlation reached.
pub fn align(reference: &[[f32; 3]], frame: &[[f32; 3]]) -> (f64, f64, f64, f64) {
    let span = CORE + 2 * (HALO + SEARCH);
    let reference = blur(reference, span, 2);
    let frame = blur(frame, CORE, 2);
    let pad = (HALO + SEARCH) as isize;
    let score = |dx: isize, dy: isize, step: usize| {
        let (mut f, mut r, mut ff, mut rr, mut fr, mut n) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        for y in (4..CORE - 4).step_by(step) {
            for x in (4..CORE - 4).step_by(step) {
                let a = f64::from(frame[y * CORE + x][0]);
                let b = f64::from(
                    reference[(y as isize + pad + dy) as usize * span
                        + (x as isize + pad + dx) as usize][0],
                );
                f += a;
                r += b;
                ff += a * a;
                rr += b * b;
                fr += a * b;
                n += 1.0;
            }
        }
        let cov = fr / n - f / n * (r / n);
        let var = (ff / n - (f / n).powi(2)) * (rr / n - (r / n).powi(2));
        (cov / var.max(1e-30).sqrt(), (f - r) / n)
    };
    let limit = SEARCH as isize;
    let mut best = (f64::MIN, 0, 0, 0.0);
    for dy in (-limit..=limit).step_by(4) {
        for dx in (-limit..=limit).step_by(4) {
            let (ncc, offset) = score(dx, dy, 4);
            if ncc > best.0 {
                best = (ncc, dx, dy, offset);
            }
        }
    }
    let (cx, cy) = (best.1, best.2);
    best.0 = f64::MIN;
    for dy in (cy - 3).max(-limit)..=(cy + 3).min(limit) {
        for dx in (cx - 3).max(-limit)..=(cx + 3).min(limit) {
            let (ncc, offset) = score(dx, dy, 2);
            if ncc > best.0 {
                best = (ncc, dx, dy, offset);
            }
        }
    }
    // Parabolic sub-pixel refinement on each axis.
    let (bx, by) = (best.1, best.2);
    let vertex = |minus: f64, centre: f64, plus: f64| {
        let curvature = minus - 2.0 * centre + plus;
        if curvature < 0.0 {
            (0.5 * (minus - plus) / curvature).clamp(-0.5, 0.5)
        } else {
            0.0
        }
    };
    let inner = limit - 1;
    let sx = if bx.abs() < inner {
        vertex(score(bx - 1, by, 2).0, best.0, score(bx + 1, by, 2).0)
    } else {
        0.0
    };
    let sy = if by.abs() < inner {
        vertex(score(bx, by - 1, 2).0, best.0, score(bx, by + 1, 2).0)
    } else {
        0.0
    };
    (bx as f64 + sx, by as f64 + sy, best.3, best.0)
}

/// Bilinear `size`-square resample of `plane` starting at fractional (x, y).
fn shifted(plane: &[[f32; 3]], width: usize, x: f64, y: f64, size: usize) -> Signal {
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (fx, fy) = ((x - x.floor()) as f32, (y - y.floor()) as f32);
    (0..size * size)
        .map(|i| {
            let (cx, cy) = (x0 + i % size, y0 + i / size);
            let at = |px: usize, py: usize| plane[py * width + px];
            let (a, b, c, d) = (
                at(cx, cy),
                at(cx + 1, cy),
                at(cx, cy + 1),
                at(cx + 1, cy + 1),
            );
            std::array::from_fn(|k| {
                (a[k] * (1.0 - fx) + b[k] * fx) * (1.0 - fy) + (c[k] * (1.0 - fx) + d[k] * fx) * fy
            })
        })
        .collect()
}

/// Blocks ranked on the smoothed reference: the flattest quarter (luma and
/// colour structure combined), and the quarters with most luma or colour edges.
/// Shadows near the log floor and clipped highlights are left out.
fn classify(reference: &[[f32; 3]]) -> Blocks {
    let smooth = blur(reference, CORE, 1);
    let mut scored = Vec::new();
    for by in (BLOCK..CORE - 2 * BLOCK).step_by(BLOCK) {
        for bx in (BLOCK..CORE - 2 * BLOCK).step_by(BLOCK) {
            let (mut luma, mut chroma, mut level) = (0.0_f64, 0.0_f64, 0.0_f64);
            for y in by..by + BLOCK {
                for x in bx..bx + BLOCK {
                    let i = y * CORE + x;
                    level += f64::from(smooth[i][0]);
                    for j in [i + 1, i + CORE] {
                        luma += f64::from(smooth[j][0] - smooth[i][0]).powi(2);
                        for (a, b) in smooth[j][1..].iter().zip(&smooth[i][1..]) {
                            chroma += f64::from(a - b).powi(2);
                        }
                    }
                }
            }
            level /= (BLOCK * BLOCK) as f64;
            if (-5.0..-0.4).contains(&level) {
                scored.push(((bx, by), luma, chroma));
            }
        }
    }
    let median = |values: &mut Vec<f64>| {
        values.sort_by(f64::total_cmp);
        values[values.len() / 2].max(1e-12)
    };
    let luma_median = median(&mut scored.iter().map(|s| s.1).collect());
    let chroma_median = median(&mut scored.iter().map(|s| s.2).collect());
    let quarter = scored.len() / 4;
    let pick = |key: &dyn Fn(&Scored) -> f64| {
        let mut ranked = scored.clone();
        ranked.sort_by(|a, b| key(a).total_cmp(&key(b)));
        ranked.into_iter().map(|s| s.0).collect::<Vec<_>>()
    };
    let flat = pick(&|s| s.1 / luma_median + s.2 / chroma_median);
    let luma = pick(&|s| -s.1);
    let chroma = pick(&|s| -s.2);
    Blocks {
        flat: flat[..quarter].to_vec(),
        luma_detail: luma[..quarter].to_vec(),
        chroma_detail: chroma[..quarter].to_vec(),
    }
}

/// Flat blocks: residual after a 5x5 box mean (so lighting gradients are not
/// counted as noise). Detail blocks: projection of the image's smoothed
/// gradients onto the independent reference frame's smoothed gradients.
/// Reference noise is uncorrelated with the frame, so it averages out of the
/// projection, and only reference differences above `threshold` count.
/// Gradients are compared after this box smoothing (3x3), so the measure
/// covers structure of about three pixels and up. At single-pixel scale the
/// reference's own noise dominates most of these windows.
const DETAIL_RADIUS: isize = 1;

/// Per-channel smoothed neighbour difference that counts as reference
/// structure: three times its measured spread in this window's flat blocks.
/// Measured rather than modelled, because log-domain noise grows in shadows.
fn structure_threshold(smooth_reference: &[[f32; 3]], blocks: &Blocks) -> [f32; 3] {
    let (mut sums, mut count) = ([0.0_f64; 3], 0.0);
    for &(bx, by) in &blocks.flat {
        for y in by..by + BLOCK {
            for x in bx..bx + BLOCK {
                let i = y * CORE + x;
                for j in [i + 1, i + CORE] {
                    for c in 0..3 {
                        sums[c] +=
                            f64::from(smooth_reference[j][c] - smooth_reference[i][c]).powi(2);
                    }
                    count += 1.0;
                }
            }
        }
    }
    sums.map(|sum| 3.0 * (sum / count).sqrt() as f32)
}

fn measure(
    smooth_reference: &[[f32; 3]],
    image: &[[f32; 3]],
    blocks: &Blocks,
    threshold: [f32; 3],
) -> Sums {
    let local = blur(image, CORE, 2);
    let smooth = blur(image, CORE, DETAIL_RADIUS);
    let mut sums = Sums::default();
    for &(bx, by) in &blocks.flat {
        for y in by..by + BLOCK {
            for x in bx..bx + BLOCK {
                let i = y * CORE + x;
                sums.flat_luma += f64::from(image[i][0] - local[i][0]).powi(2);
                for c in 1..3 {
                    sums.flat_chroma += f64::from(image[i][c] - local[i][c]).powi(2);
                }
                sums.flat_count += 1.0;
            }
        }
    }
    let project = |blocks: &[(usize, usize)], channels: std::ops::Range<usize>| {
        let (mut projection, mut energy) = (0.0, 0.0);
        for &(bx, by) in blocks {
            for y in by..by + BLOCK {
                for x in bx..bx + BLOCK {
                    let i = y * CORE + x;
                    for j in [i + 1, i + CORE] {
                        for c in channels.clone() {
                            let r = smooth_reference[j][c] - smooth_reference[i][c];
                            if r.abs() <= threshold[c] {
                                continue;
                            }
                            let r = f64::from(r);
                            projection += r * f64::from(smooth[j][c] - smooth[i][c]);
                            energy += r * r;
                        }
                    }
                }
            }
        }
        (projection, energy)
    };
    (sums.luma_projection, sums.luma_energy) = project(&blocks.luma_detail, 0..1);
    (sums.chroma_projection, sums.chroma_energy) = project(&blocks.chroma_detail, 1..3);
    sums
}
