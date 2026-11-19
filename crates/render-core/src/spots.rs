//! Spot removal (#131) in renders: the CPU twin of the Develop view's spot
//! stage, and the automatic source.
//!
//! A render heals each spot once, on the plane its strips read (the
//! developed frame, or the binned level of a small render), reading the
//! plane as decoded around the spot and its source; every strip then blends
//! the patches over its developed pixels before any later stage, as the
//! Develop view's spot stage does on each level.

use image_domain::{PixelBounds, Region, Spot, SpotPatch, Spots, find_source};
use raw_loader::{MosaicSource, PixelRect};

use crate::render::{RenderError, StripSource};

/// The integer rectangle `bounds` as a pixel rectangle, or `None` when it
/// is empty.
fn pixel_rect(bounds: PixelBounds) -> Option<PixelRect> {
    (!bounds.is_empty()).then(|| {
        PixelRect::new(
            bounds.x0 as u32,
            bounds.y0 as u32,
            bounds.width(),
            bounds.height(),
        )
    })
}

/// `bounds` cut to a `width` × `height` plane.
fn within(bounds: PixelBounds, width: u32, height: u32) -> PixelBounds {
    bounds.intersect(&PixelBounds {
        x0: 0,
        y0: 0,
        x1: width as i32,
        y1: height as i32,
    })
}

/// Heals or clones every spot on `source`'s plane, reading it as decoded.
/// Spots that miss the plane are left out.
pub(crate) fn level_patches(
    source: &StripSource<'_>,
    spots: &Spots,
) -> Result<Vec<SpotPatch>, RenderError> {
    if spots.is_empty() {
        return Ok(Vec::new());
    }
    let plane = source.dimensions();
    let stored = source.stored_dimensions();
    let stored = (stored.width(), stored.height());
    let (scale, origin) = (source.level_scale(), source.level_origin());
    let mut patches = Vec::with_capacity(spots.len());
    for spot in spots.iter() {
        let level = spot.on_level(stored, scale, origin);
        let frame = |bounds| within(bounds, plane.width(), plane.height());
        let (Some(dest_rect), Some(source_rect)) = (
            pixel_rect(frame(level.dest_context())),
            pixel_rect(frame(level.source_context())),
        ) else {
            continue;
        };
        if frame(level.patch_bounds()).is_empty() {
            continue;
        }
        let dest = source.develop_plain(dest_rect)?;
        let from = source.develop_plain(source_rect)?;
        patches.push(image_domain::spot_patch(
            &level,
            &region(dest_rect, dest.pixels()),
            &region(source_rect, from.pixels()),
        ));
    }
    Ok(patches)
}

fn region(rect: PixelRect, pixels: &[[f32; 3]]) -> Region<'_> {
    Region {
        bounds: PixelBounds {
            x0: rect.x as i32,
            y0: rect.y as i32,
            x1: (rect.x + rect.width) as i32,
            y1: (rect.y + rect.height) as i32,
        },
        pixels,
    }
}

/// Level pixels across a spot's radius the automatic source searches at,
/// at least: coarser levels are faster, finer ones see smaller dust.
const AUTO_SOURCE_RADIUS: f64 = 6.0;

/// A source for `spot` with the least boundary mismatch
/// ([`image_domain::find_source`]), as fractions of the stored frame, or
/// `None` when no candidate fits in the frame. It searches the coarsest
/// binned level on which the spot still spans [`AUTO_SOURCE_RADIUS`]
/// pixels (the developed frame for small spots), as shot, so the same spot
/// on the same photo always finds the same source.
pub fn auto_source(source: &MosaicSource, spot: Spot) -> Result<Option<(f32, f32)>, RenderError> {
    let dimensions = source.developed_dimensions();
    let stored = (dimensions.width(), dimensions.height());
    let radius = spot.radius_px(stored);
    let grid = source
        .layout()
        .bin_factors()
        .iter()
        .rev()
        .find(|&&factor| radius / f64::from(factor) >= AUTO_SOURCE_RADIUS)
        .and_then(|&factor| source.bin_grid(factor).ok());
    let (scale, origin, plane) = match grid {
        Some(grid) => {
            let (x, y) = grid.origin();
            (
                1.0 / f64::from(grid.factor()),
                (f64::from(x), f64::from(y)),
                grid.dimensions(),
            )
        }
        None => (1.0, (0.0, 0.0), dimensions),
    };
    let level = spot.on_level(stored, scale, origin);
    let frame = PixelBounds {
        x0: 0,
        y0: 0,
        x1: plane.width() as i32,
        y1: plane.height() as i32,
    };
    let reach = image_domain::AUTO_SOURCE_DISTANCES
        .iter()
        .copied()
        .fold(0.0_f32, f32::max)
        * level.radius.max(1.0);
    let search = PixelBounds::around(
        level.centre,
        reach + level.radius + image_domain::RING_OFFSETS[1],
        image_domain::SPOT_CONTEXT_MARGIN,
    )
    .intersect(&frame);
    let Some(rect) = pixel_rect(search) else {
        return Ok(None);
    };
    let image = match grid {
        Some(grid) => source.bin_region(grid, rect)?.into_parts().0,
        None => source.develop_region(rect)?,
    };
    let found = find_source(&level, &region(rect, image.pixels()), frame);
    Ok(found.map(|(x, y)| {
        let to_stored = |value: f32, origin: f64, size: u32| {
            ((origin + f64::from(value) / scale) / f64::from(size)).clamp(0.0, 1.0) as f32
        };
        (
            to_stored(x, origin.0, stored.0),
            to_stored(y, origin.1, stored.1),
        )
    }))
}
