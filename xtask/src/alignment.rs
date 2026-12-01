//! How far an export is from the camera's own JPEG near the corners (#92):
//! the control demo's check that the lens profile correction lines our
//! render up with the picture the camera corrected itself.
//!
//! Both images are reduced to the log luminance's fine detail (the log
//! luminance less its local mean), so exposure, contrast and tone curve
//! differences matter little; each patch along the corners is then matched
//! by normalised cross-correlation over whole-pixel shifts, refined to a
//! fraction of a pixel with a parabola through the peak.

use std::error::Error;
use std::path::Path;

use image::RgbImage;
use image::imageops::{FilterType, resize};

/// Patch side and the largest shift searched, in pixels of the compared
/// images (a 1024 px long edge in the demo).
const PATCH: usize = 96;
const SEARCH: usize = 14;
/// The local mean's box radius.
const MEAN_RADIUS: usize = 4;
/// Patches whose best match correlates less (flat sky, blur) are skipped.
const MIN_CORRELATION: f64 = 0.3;

/// The camera's own JPEG embedded in a RAW file: a RAF's from its header
/// ([`raf_embedded_jpeg`]); any other format's largest embedded preview, as
/// `raw_loader`'s inspection decodes it (a NEF's full-size JpgFromRaw,
/// #274).
pub fn camera_jpeg(path: &Path) -> Result<RgbImage, Box<dyn Error>> {
    let raf = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("raf"));
    if raf {
        return Ok(image::load_from_memory(&raf_embedded_jpeg(path)?)?.to_rgb8());
    }
    let preview = raw_loader::RawDecoder
        .inspect(
            path,
            raw_loader::InspectOptions {
                embedded_preview: true,
            },
        )?
        .preview
        .ok_or_else(|| format!("{} has no embedded preview", path.display()))?;
    let dimensions = preview.dimensions();
    RgbImage::from_raw(dimensions.width(), dimensions.height(), preview.into_rgb8())
        .ok_or_else(|| "the embedded preview's size does not match its pixels".into())
}

/// The embedded JPEG of a Fujifilm RAF: the header's big-endian offset and
/// length pair at byte 0x54 (the file format's published layout).
pub fn raf_embedded_jpeg(path: &Path) -> Result<Vec<u8>, Box<dyn Error>> {
    let file = std::fs::read(path)?;
    let word = |at: usize| -> Option<usize> {
        let bytes: [u8; 4] = file.get(at..at + 4)?.try_into().ok()?;
        usize::try_from(u32::from_be_bytes(bytes)).ok()
    };
    if !file.starts_with(b"FUJIFILMCCD-RAW") {
        return Err(format!("{} is not a RAF", path.display()).into());
    }
    let (offset, length) = word(0x54)
        .zip(word(0x58))
        .ok_or("the RAF header is short")?;
    let jpeg = file
        .get(offset..offset.saturating_add(length))
        .ok_or("the RAF's JPEG is outside the file")?;
    if !jpeg.starts_with(&[0xff, 0xd8]) {
        return Err("the RAF's embedded image is not a JPEG".into());
    }
    Ok(jpeg.to_vec())
}

/// The shifts between `ours` and `reference` (resized to `ours`) of the
/// textured patches along the four corners, in pixels of `ours`.
pub fn corner_shifts(ours: &RgbImage, reference: &RgbImage) -> Result<Vec<f64>, Box<dyn Error>> {
    let (width, height) = (ours.width() as usize, ours.height() as usize);
    let aspect = |image: &RgbImage| f64::from(image.width()) / f64::from(image.height());
    if (aspect(ours) - aspect(reference)).abs() > 0.01 {
        return Err(format!(
            "the images' aspects differ: {}x{} vs {}x{}",
            ours.width(),
            ours.height(),
            reference.width(),
            reference.height()
        )
        .into());
    }
    if width < 3 * PATCH + 2 * SEARCH || height < 3 * PATCH + 2 * SEARCH {
        return Err("the images are too small to compare".into());
    }
    let reference = resize(reference, ours.width(), ours.height(), FilterType::Triangle);
    let a = detail(ours);
    let b = detail(&reference);
    let (left, right) = (SEARCH, width - PATCH - SEARCH);
    let (top, bottom) = (SEARCH, height - PATCH - SEARCH);
    let mut shifts = Vec::new();
    for (x, y, inward_x, inward_y) in [
        (left, top, PATCH as isize, PATCH as isize),
        (right, top, -(PATCH as isize), PATCH as isize),
        (left, bottom, PATCH as isize, -(PATCH as isize)),
        (right, bottom, -(PATCH as isize), -(PATCH as isize)),
    ] {
        for (dx, dy) in [(0, 0), (inward_x, 0), (0, inward_y)] {
            let origin = (x.saturating_add_signed(dx), y.saturating_add_signed(dy));
            if let Some(shift) = best_shift(&a, &b, width, origin) {
                shifts.push(shift);
            }
        }
    }
    if shifts.len() < 4 {
        return Err(format!("only {} corner patches have detail", shifts.len()).into());
    }
    Ok(shifts)
}

pub fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let middle = sorted.len() / 2;
    if sorted.len().is_multiple_of(2) {
        (sorted[middle - 1] + sorted[middle]) / 2.0
    } else {
        sorted[middle]
    }
}

/// The log luminance less its local box mean, row-major.
fn detail(image: &RgbImage) -> Vec<f64> {
    let (width, height) = (image.width() as usize, image.height() as usize);
    let log: Vec<f64> = image
        .pixels()
        .map(|pixel| {
            let [r, g, b] = pixel.0.map(|channel| f64::from(channel) / 255.0);
            (0.2126 * r + 0.7152 * g + 0.0722 * b + 0.01).ln()
        })
        .collect();
    // A summed-area table for the box means.
    let mut sums = vec![0.0; (width + 1) * (height + 1)];
    for y in 0..height {
        let mut row = 0.0;
        for x in 0..width {
            row += log[y * width + x];
            sums[(y + 1) * (width + 1) + x + 1] = sums[y * (width + 1) + x + 1] + row;
        }
    }
    let mut out = vec![0.0; width * height];
    for y in 0..height {
        let (y0, y1) = (
            y.saturating_sub(MEAN_RADIUS),
            (y + MEAN_RADIUS + 1).min(height),
        );
        for x in 0..width {
            let (x0, x1) = (
                x.saturating_sub(MEAN_RADIUS),
                (x + MEAN_RADIUS + 1).min(width),
            );
            let total = sums[y1 * (width + 1) + x1]
                - sums[y0 * (width + 1) + x1]
                - sums[y1 * (width + 1) + x0]
                + sums[y0 * (width + 1) + x0];
            out[y * width + x] = log[y * width + x] - total / ((x1 - x0) * (y1 - y0)) as f64;
        }
    }
    out
}

/// The length of the shift that best matches the `PATCH` square of `a` at
/// `origin` in `b`, or `None` where nothing correlates well.
fn best_shift(a: &[f64], b: &[f64], width: usize, origin: (usize, usize)) -> Option<f64> {
    // Ours, centred and of unit norm, so each shift's correlation needs
    // only the sums of theirs, theirs squared and the product.
    let mut ours: Vec<f64> = (origin.1..origin.1 + PATCH)
        .flat_map(|row| {
            a[row * width + origin.0..row * width + origin.0 + PATCH]
                .iter()
                .copied()
        })
        .collect();
    let count = ours.len() as f64;
    let mean = ours.iter().sum::<f64>() / count;
    ours.iter_mut().for_each(|value| *value -= mean);
    let norm = ours.iter().map(|value| value * value).sum::<f64>().sqrt();
    if norm < 1e-9 {
        return None;
    }
    ours.iter_mut().for_each(|value| *value /= norm);
    let side = 2 * SEARCH + 1;
    let mut scores = vec![0.0; side * side];
    for sy in 0..side {
        for sx in 0..side {
            let (x, y) = (origin.0 + sx - SEARCH, origin.1 + sy - SEARCH);
            let (mut sum, mut squares, mut product) = (0.0, 0.0, 0.0);
            for row in 0..PATCH {
                let theirs = &b[(y + row) * width + x..(y + row) * width + x + PATCH];
                let mine = &ours[row * PATCH..(row + 1) * PATCH];
                for (p, q) in mine.iter().zip(theirs) {
                    sum += q;
                    squares += q * q;
                    product += p * q;
                }
            }
            let spread = (squares - sum * sum / count).max(0.0).sqrt();
            scores[sy * side + sx] = if spread > 1e-9 { product / spread } else { 0.0 };
        }
    }
    let (best, &peak) = scores
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.total_cmp(b))?;
    let (bx, by) = (best % side, best / side);
    if peak < MIN_CORRELATION || bx == 0 || by == 0 || bx == side - 1 || by == side - 1 {
        return None;
    }
    let refine = |before: f64, after: f64| {
        let curve = before - 2.0 * peak + after;
        if curve < 0.0 {
            0.5 * (before - after) / curve
        } else {
            0.0
        }
    };
    let dx =
        bx as f64 - SEARCH as f64 + refine(scores[by * side + bx - 1], scores[by * side + bx + 1]);
    let dy = by as f64 - SEARCH as f64
        + refine(scores[(by - 1) * side + bx], scores[(by + 1) * side + bx]);
    Some(dx.hypot(dy))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A deterministic texture, shifted by `shift` pixels to the right.
    fn texture(width: u32, height: u32, shift: f64) -> RgbImage {
        RgbImage::from_fn(width, height, |x, y| {
            let (x, y) = (f64::from(x) - shift, f64::from(y));
            let value = 128.0
                + 60.0 * (x * 0.31).sin() * (y * 0.17).cos()
                + 40.0 * ((x + 2.0 * y) * 0.093).sin()
                + 20.0 * ((x * 0.05).cos() * (y * 0.41).sin());
            let value = value.clamp(0.0, 255.0) as u8;
            image::Rgb([value, value, value])
        })
    }

    #[test]
    fn corner_shifts_measure_a_known_shift() {
        let reference = texture(1024, 768, 0.0);
        let aligned = corner_shifts(&reference, &reference).expect("compares");
        assert!(median(&aligned) < 0.05, "{aligned:?}");
        let shifted = corner_shifts(&texture(1024, 768, 3.0), &reference).expect("compares");
        assert!((median(&shifted) - 3.0).abs() < 0.2, "{shifted:?}");
        assert!(corner_shifts(&texture(1024, 683, 0.0), &reference).is_err());
    }

    #[test]
    fn the_median_is_the_middle_value() {
        assert_eq!(median(&[3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(&[4.0, 1.0, 2.0, 3.0]), 2.5);
    }
}
