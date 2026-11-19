//! Producing the pixels behind one [`DevelopKey`] from the retained mosaic.

use std::sync::Arc;

use develop_pyramid::{DevelopKey, LevelKey, Pyramid, SourceKey};
use image_domain::{
    CLARITY_CELLS_ACROSS, ClarityBase, ClarityLevel, SpatialLook, WorkingLinearRgb,
};
use raw_loader::{DevelopError, MosaicSource, PixelRect};
use viewport_renderer::pack_rgba16f;

/// Packed RGBA16F pixels of one plane or tile.
#[derive(Clone, Debug)]
pub(crate) struct PackedPlane {
    pub width: u32,
    pub height: u32,
    pub rgba16f: Vec<u16>,
    /// With the draft plane: the photo's Clarity level and base under the
    /// plane's white balance (#128), built from the same binned pixels.
    pub clarity: Option<DraftClarity>,
}

/// The draft's Clarity: its level, from which process 9's Clarity ▸ Size
/// (#172) builds bases of other sizes, and the base of the default size.
#[derive(Clone, Debug)]
pub(crate) struct DraftClarity {
    pub level: Arc<ClarityLevel>,
    pub base: Arc<ClarityBase>,
}

impl PackedPlane {
    pub fn bytes(&self) -> u64 {
        let clarity = self.clarity.as_ref().map_or(0, |clarity| {
            clarity.level.bytes() + clarity.base.texels().len() as u64 * 8
        });
        self.rgba16f.len() as u64 * 2 + clarity
    }
}

#[derive(Debug)]
pub(crate) enum ProduceError {
    Develop(DevelopError),
    UnknownTile(SourceKey),
}

impl From<DevelopError> for ProduceError {
    fn from(error: DevelopError) -> Self {
        Self::Develop(error)
    }
}

/// Develops (or bins) the pixels behind `key` under its white balance.
/// Binned levels are whole planes, and the draft (coarsest) also brings the
/// Clarity base, which costs a few milliseconds beside the binning; developed levels develop only the tile's
/// expanded rectangle, and coarser developed levels average `2^shift` boxes
/// of it.
pub(crate) fn produce(
    source: &MosaicSource,
    pyramid: &Pyramid,
    key: DevelopKey,
) -> Result<PackedPlane, ProduceError> {
    let multipliers = source.white_balance_multipliers(key.white_balance.white_balance());
    let key = key.source;
    let level = pyramid
        .level(key.tile.level)
        .ok_or(ProduceError::UnknownTile(key))?;
    let geometry = level
        .grid
        .geometry(key.tile.col, key.tile.row)
        .ok_or(ProduceError::UnknownTile(key))?;
    match key.tile.level {
        LevelKey::Binned(factor) => {
            let binned = match multipliers {
                Some(multipliers) => source.bin_with(factor, multipliers)?,
                None => source.bin(factor)?,
            };
            let mut packed = pack(binned.image());
            if key.tile.level == pyramid.draft().key {
                let clarity = clarity_level(binned.image(), factor, level.origin);
                packed.clarity = Some(DraftClarity {
                    base: Arc::new(clarity.base(CLARITY_CELLS_ACROSS)),
                    level: Arc::new(clarity),
                });
            }
            Ok(packed)
        }
        LevelKey::Developed(shift) => {
            let expanded = geometry.expanded;
            let (developed_width, developed_height) = pyramid.developed_size();
            let step = 1_u32 << shift;
            let x0 = expanded.x0 * step;
            let y0 = expanded.y0 * step;
            let x1 = (expanded.x1 * step).min(developed_width);
            let y1 = (expanded.y1 * step).min(developed_height);
            let rect = PixelRect::new(x0, y0, x1 - x0, y1 - y0);
            let region = match multipliers {
                Some(multipliers) => source.develop_region_with(rect, multipliers)?,
                None => source.develop_region(rect)?,
            };
            if shift == 0 {
                return Ok(pack(&region));
            }
            Ok(box_reduce(
                &region,
                step,
                expanded.width(),
                expanded.height(),
            ))
        }
    }
}

fn pack(image: &WorkingLinearRgb) -> PackedPlane {
    PackedPlane {
        width: image.dimensions().width(),
        height: image.dimensions().height(),
        rgba16f: pack_rgba16f(image.pixels()),
        clarity: None,
    }
}

/// The Clarity level of a whole binned level whose block `(0, 0)` starts
/// at developed point `origin`, in the spatial stage's own log (its floor
/// is the same under every process that has the stage).
pub(crate) fn clarity_level(
    image: &WorkingLinearRgb,
    factor: u32,
    origin: (f64, f64),
) -> ClarityLevel {
    ClarityLevel::from_binned(
        image.dimensions().width(),
        image.dimensions().height(),
        image.pixels(),
        factor,
        (origin.0 as u32, origin.1 as u32),
        SpatialLook::BASE_V6.sharpening.floor,
    )
}

/// Averages `step × step` boxes of `region` into `width × height` pixels.
/// Boxes cut by the frame edge average the pixels they have.
fn box_reduce(region: &WorkingLinearRgb, step: u32, width: u32, height: u32) -> PackedPlane {
    let source_width = region.dimensions().width() as usize;
    let source_height = region.dimensions().height() as usize;
    let pixels = region.pixels();
    let step = step as usize;
    let mut reduced = Vec::with_capacity(width as usize * height as usize);
    for y in 0..height as usize {
        let rows = y * step..((y + 1) * step).min(source_height);
        for x in 0..width as usize {
            let columns = x * step..((x + 1) * step).min(source_width);
            let mut sum = [0.0_f32; 3];
            let mut count = 0_u32;
            for row in rows.clone() {
                let start = row * source_width;
                for pixel in &pixels[start + columns.start..start + columns.end] {
                    sum[0] += pixel[0];
                    sum[1] += pixel[1];
                    sum[2] += pixel[2];
                    count += 1;
                }
            }
            let scale = 1.0 / count.max(1) as f32;
            reduced.push([sum[0] * scale, sum[1] * scale, sum[2] * scale]);
        }
    }
    PackedPlane {
        width,
        height,
        rgba16f: pack_rgba16f(&reduced),
        clarity: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image_domain::Dimensions;

    #[test]
    fn box_reduction_averages_partial_edge_boxes() {
        let dimensions = Dimensions::new(3, 3).expect("dimensions");
        let pixels = (0..9).map(|value| [value as f32, 1.0, 0.0]).collect();
        let region = WorkingLinearRgb::new(dimensions, pixels).expect("region");
        let reduced = box_reduce(&region, 2, 2, 2);
        // Boxes {0,1,3,4}, {2,5}, {6,7}, {8} average to 2, 3.5, 6.5, 8.
        let expected = pack_rgba16f(&[
            [2.0, 1.0, 0.0],
            [3.5, 1.0, 0.0],
            [6.5, 1.0, 0.0],
            [8.0, 1.0, 0.0],
        ]);
        assert_eq!(reduced.rgba16f, expected);
        assert_eq!(reduced.bytes(), 2 * 2 * 8);
    }
}
