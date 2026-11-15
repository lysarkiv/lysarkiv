//! Output geometry: fitting, EXIF orientation and scene-linear area
//! resampling weights.

use image_domain::{Dimensions, DomainError};
use raw_loader::{ExifOrientation, PixelRect};

/// The size of a `width` x `height` image fitted inside `long_edge`, never
/// larger than the input. `Some(0)` is treated like `None` by callers that
/// validate first; here it returns the input unchanged.
pub fn fit_dimensions(
    width: u32,
    height: u32,
    long_edge: Option<u32>,
) -> Result<Dimensions, DomainError> {
    let long = width.max(height);
    let Some(target) = long_edge.filter(|&target| target > 0 && target < long) else {
        return Dimensions::new(width, height);
    };
    let scaled = |side: u32| {
        let side = (u64::from(side) * u64::from(target) + u64::from(long) / 2) / u64::from(long);
        (side as u32).max(1)
    };
    Dimensions::new(scaled(width), scaled(height))
}

/// The displayed pixel showing stored pixel `(x, y)` of an image whose stored
/// size is `stored_width` x `stored_height`: the inverse of
/// [`ExifOrientation::stored_coordinate`].
pub const fn displayed_coordinate(
    orientation: ExifOrientation,
    x: u32,
    y: u32,
    stored_width: u32,
    stored_height: u32,
) -> (u32, u32) {
    let (last_x, last_y) = (stored_width - 1, stored_height - 1);
    match orientation {
        ExifOrientation::Normal => (x, y),
        ExifOrientation::MirrorHorizontal => (last_x - x, y),
        ExifOrientation::Rotate180 => (last_x - x, last_y - y),
        ExifOrientation::MirrorVertical => (x, last_y - y),
        ExifOrientation::Transpose => (y, x),
        ExifOrientation::Rotate90Cw => (last_y - y, x),
        ExifOrientation::Transverse => (last_y - y, last_x - x),
        ExifOrientation::Rotate270Cw => (y, last_x - x),
    }
}

/// The stored-frame rectangle shown by `displayed`, a rectangle of the
/// displayed frame.
pub(crate) fn stored_rect(
    orientation: ExifOrientation,
    displayed: PixelRect,
    stored: Dimensions,
) -> PixelRect {
    let (width, height) = (stored.width(), stored.height());
    let (ax, ay) = orientation.stored_coordinate(displayed.x, displayed.y, width, height);
    let (bx, by) = orientation.stored_coordinate(
        displayed.x + displayed.width - 1,
        displayed.y + displayed.height - 1,
        width,
        height,
    );
    PixelRect::new(
        ax.min(bx),
        ay.min(by),
        ax.abs_diff(bx) + 1,
        ay.abs_diff(by) + 1,
    )
}

/// For each input sample, the (at most two) output samples it overlaps and
/// the overlap in output-sample units. With `output == input` every sample
/// maps to itself with weight exactly 1.
pub(crate) fn area_map(input: u32, output: u32) -> Vec<[(u32, f32); 2]> {
    let scale = f64::from(output) / f64::from(input);
    (0..input)
        .map(|index| {
            let start = f64::from(index) * scale;
            let end = f64::from(index + 1) * scale;
            let first = (start.floor() as u32).min(output - 1);
            let boundary = f64::from(first + 1);
            if end <= boundary || first + 1 >= output {
                [(first, (end - start) as f32), (first, 0.0)]
            } else {
                [
                    (first, (boundary - start) as f32),
                    (first + 1, (end - boundary) as f32),
                ]
            }
        })
        .collect()
}

pub(crate) fn weight_sums(map: &[[(u32, f32); 2]], output: u32) -> Vec<f32> {
    let mut sums = vec![0.0_f32; output as usize];
    for taps in map {
        for &(index, weight) in taps {
            sums[index as usize] += weight;
        }
    }
    sums
}

/// The output rows `[first, last]` that input rows `[top, top + rows)`
/// contribute to.
pub(crate) fn output_rows(map: &[[(u32, f32); 2]], top: u32, rows: u32) -> (usize, usize) {
    let first = map[top as usize][0].0 as usize;
    let last = map[(top + rows - 1) as usize]
        .iter()
        .filter(|tap| tap.1 > 0.0)
        .map(|tap| tap.0 as usize)
        .max()
        .unwrap_or(first);
    (first, last)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [ExifOrientation; 8] = [
        ExifOrientation::Normal,
        ExifOrientation::MirrorHorizontal,
        ExifOrientation::Rotate180,
        ExifOrientation::MirrorVertical,
        ExifOrientation::Transpose,
        ExifOrientation::Rotate90Cw,
        ExifOrientation::Transverse,
        ExifOrientation::Rotate270Cw,
    ];

    #[test]
    fn displayed_coordinate_inverts_stored_coordinate() -> Result<(), DomainError> {
        let stored = Dimensions::new(5, 3)?;
        for orientation in ALL {
            let displayed = orientation.displayed_dimensions(stored);
            for y in 0..stored.height() {
                for x in 0..stored.width() {
                    let (u, v) =
                        displayed_coordinate(orientation, x, y, stored.width(), stored.height());
                    assert!(u < displayed.width() && v < displayed.height());
                    assert_eq!(
                        orientation.stored_coordinate(u, v, stored.width(), stored.height()),
                        (x, y),
                        "{orientation:?}"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn identity_area_map_is_exact() {
        for (index, taps) in area_map(7, 7).iter().enumerate() {
            assert_eq!(taps[0], (index as u32, 1.0));
            assert_eq!(taps[1].1, 0.0);
        }
    }

    #[test]
    fn area_map_conserves_every_input_sample() {
        for (input, output) in [(10, 3), (8256, 512), (4038, 349), (5, 4)] {
            let map = area_map(input, output);
            let total: f64 = map
                .iter()
                .flat_map(|taps| taps.iter().map(|tap| f64::from(tap.1)))
                .sum();
            assert!(
                (total - f64::from(output)).abs() < 1e-3,
                "{input}->{output}"
            );
            let sums = weight_sums(&map, output);
            assert!(sums.iter().all(|sum| (sum - 1.0).abs() < 1e-4));
        }
    }

    #[test]
    fn fit_keeps_aspect_and_never_upscales() -> Result<(), DomainError> {
        assert_eq!(
            fit_dimensions(8256, 6192, Some(512))?,
            Dimensions::new(512, 384)?
        );
        assert_eq!(
            fit_dimensions(4038, 5920, Some(1000))?,
            Dimensions::new(682, 1000)?
        );
        assert_eq!(
            fit_dimensions(300, 200, Some(4000))?,
            Dimensions::new(300, 200)?
        );
        assert_eq!(fit_dimensions(300, 200, None)?, Dimensions::new(300, 200)?);
        Ok(())
    }

    #[test]
    fn crops_map_back_to_the_stored_frame() -> Result<(), DomainError> {
        let stored = Dimensions::new(3, 2)?;
        let crop = stored_rect(
            ExifOrientation::Rotate90Cw,
            PixelRect::new(0, 2, 2, 1),
            stored,
        );
        assert_eq!(crop, PixelRect::new(2, 0, 1, 2));
        Ok(())
    }
}
