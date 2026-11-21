//! Writes a RAW's CFA as three independently interpolated channel planes
//! (#167): each channel is a Gaussian-weighted average of only its own
//! sensor samples, so no channel borrows another's edges (as a guided
//! demosaic does) and the lens's lateral colour shows undiminished.
//! Output: `u32 width, u32 height` then `f32` planes R, G, B at half
//! resolution of the developed frame (sample centres at `2·i + 1`).
//! With `corrected`, the planes come from the mosaic as process 12 corrects
//! it with the file's lateral chromatic aberration profile, to measure what
//! the correction leaves. With `time`, it instead prints how long opening
//! the source takes with and without the correction (best of five), and
//! writes nothing.
//!
//! `cargo run --release -p raw-loader --example ca_probe -- FILE OUT.bin [corrected|time]`

use std::io::Write;
use std::time::Instant;

use raw_loader::{ChromaticCorrection, DevelopOptions, MosaicSource, RawDecoder};

fn main() {
    let mut args = std::env::args().skip(1);
    let usage = "usage: ca_probe FILE OUT.bin [corrected|time]";
    let path = args.next().expect(usage);
    let out = args.next().expect(usage);
    let mode = args.next();
    let corrected = mode.as_deref() == Some("corrected");
    let decoded = RawDecoder.decode(&path).expect("decode");
    if mode.as_deref() == Some("time") {
        for chromatic in [ChromaticCorrection::Off, ChromaticCorrection::Embedded] {
            let options = DevelopOptions {
                chromatic,
                ..DevelopOptions::LATEST
            };
            let best = (0..5)
                .map(|_| {
                    let camera = decoded.clone();
                    let start = Instant::now();
                    let source = MosaicSource::with_options(camera, options).expect("opens");
                    let elapsed = start.elapsed().as_secs_f64() * 1e3;
                    assert_eq!(
                        source.corrects_chromatic_aberration(),
                        chromatic == ChromaticCorrection::Embedded
                            && source.has_chromatic_profile()
                    );
                    elapsed
                })
                .fold(f64::INFINITY, f64::min);
            println!("{chromatic:?}: open {best:.1} ms");
        }
        return;
    }
    let source = corrected.then(|| {
        MosaicSource::with_options(decoded.clone(), DevelopOptions::LATEST).expect("opens")
    });
    if let Some(source) = &source {
        println!("corrected: {}", source.corrects_chromatic_aberration());
    }
    let camera = source.as_ref().map_or(&decoded, MosaicSource::camera);
    let mosaic = camera.cfa_mosaic().expect("mosaic");
    let calibration = camera.as_shot_calibration().expect("calibration");
    for c in 0..3 {
        let mut e = [0.0_f32; 3];
        e[c] = 0.01;
        let column = calibration.apply(e).map(|v| v / 0.01);
        println!("column {c}: {column:?}");
    }
    let frame = mosaic.developed_rect();
    let (w, h) = (frame.width / 2, frame.height / 2);
    let sigma = 1.2_f32;
    let radius = 3_isize;
    let mut planes = vec![vec![0.0_f32; w * h]; 3];
    for j in 0..h {
        for i in 0..w {
            // The output sample's centre in sensor coordinates.
            let cx = frame.x as f32 + 2.0 * i as f32 + 1.0;
            let cy = frame.y as f32 + 2.0 * j as f32 + 1.0;
            let mut sum = [0.0_f32; 3];
            let mut weight = [0.0_f32; 3];
            let (bx, by) = (cx.floor() as isize, cy.floor() as isize);
            for dy in -radius..=radius {
                for dx in -radius..=radius {
                    let (x, y) = (bx + dx, by + dy);
                    if x < 0
                        || y < 0
                        || x as usize >= mosaic.width()
                        || y as usize >= mosaic.height()
                    {
                        continue;
                    }
                    let (x, y) = (x as usize, y as usize);
                    // Sample centres at +0.5.
                    let ex = x as f32 + 0.5 - cx;
                    let ey = y as f32 + 0.5 - cy;
                    let g = (-(ex * ex + ey * ey) / (2.0 * sigma * sigma)).exp();
                    let c = mosaic.color_at(x, y);
                    sum[c] += g * mosaic.scaled(x, y);
                    weight[c] += g;
                }
            }
            for c in 0..3 {
                planes[c][j * w + i] = sum[c] / weight[c].max(1e-12);
            }
        }
    }
    let mut file = std::io::BufWriter::new(std::fs::File::create(&out).expect("create"));
    file.write_all(&(w as u32).to_le_bytes()).expect("write");
    file.write_all(&(h as u32).to_le_bytes()).expect("write");
    for plane in &planes {
        for value in plane {
            file.write_all(&value.to_le_bytes()).expect("write");
        }
    }
    println!("{w}x{h} from developed {frame:?} -> {out}");
}
