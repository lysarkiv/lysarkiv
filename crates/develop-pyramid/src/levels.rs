//! The level ladder and level selection.
//!
//! Levels, coarse to fine:
//!
//! - the **draft** plane: the coarsest binned level (Bayer k = 4, X-Trans
//!   k = 6), binned straight from the mosaic and on screen first;
//! - the **fit** plane: the finest binned level small enough to keep whole
//!   on the GPU (it may be the draft plane itself);
//! - **1:2** and **1:1**: developed from regions of the retained mosaic, in
//!   tiles, only where viewed.
//!
//! No level is ever a whole-frame developed RGB buffer.

use crate::rect::{LevelRect, RectF};
use crate::tiles::{TILE_CORE, TILE_HALO, TileGrid, TileId};

/// The settled level must have at least `1 / tolerance` level pixels per
/// screen pixel: at most a 5 % upscale, which is not visible.
pub const SETTLED_UPSCALE_TOLERANCE: f64 = 1.05;
/// While the user is interacting, the pinned fit plane may be upscaled up to
/// 2× instead of requesting tiles.
pub const DRAFT_UPSCALE_TOLERANCE: f64 = 2.0;

/// Identifies a level independently of any image.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum LevelKey {
    /// One pixel per `factor`×`factor` CFA block of the mosaic.
    Binned(u32),
    /// Developed from mosaic regions, reduced by `2^shift` (0 is 1:1).
    Developed(u32),
}

impl LevelKey {
    pub const FULL: Self = Self::Developed(0);
    pub const HALF: Self = Self::Developed(1);

    pub fn label(self) -> String {
        match self {
            Self::Binned(factor) => format!("binned k={factor}"),
            Self::Developed(0) => "1:1".to_owned(),
            Self::Developed(shift) => format!("1:{}", 1_u64 << shift.min(63)),
        }
    }
}

/// Requested render quality (#28).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Quality {
    /// The user is interacting: show what is current now, accept an upscaled
    /// fit plane, request no overscan.
    Draft,
    /// Input has settled: request the exact level and an overscan ring.
    Settled,
}

/// The binned level a mosaic offers for one factor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BinnedLevelSpec {
    pub factor: u32,
    /// The developed-frame pixel where block `(0, 0)` starts.
    pub origin: (u32, u32),
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LevelStorage {
    /// One whole-level GPU plane.
    Plane,
    /// Fixed tiles with a halo, made on demand.
    Tiled,
}

/// One level: its size, how it maps from developed-frame (stored)
/// coordinates, and its tile grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LevelSpec {
    pub key: LevelKey,
    pub width: u32,
    pub height: u32,
    /// Level pixels per developed pixel.
    pub scale: f64,
    /// The developed-frame point at level pixel `(0, 0)`'s top-left corner.
    pub origin: (f64, f64),
    pub storage: LevelStorage,
    pub grid: TileGrid,
}

impl LevelSpec {
    fn binned(spec: BinnedLevelSpec) -> Self {
        Self {
            key: LevelKey::Binned(spec.factor),
            width: spec.width,
            height: spec.height,
            scale: 1.0 / f64::from(spec.factor),
            origin: (f64::from(spec.origin.0), f64::from(spec.origin.1)),
            storage: LevelStorage::Plane,
            grid: TileGrid::single(spec.width, spec.height),
        }
    }

    fn developed(shift: u32, developed: (u32, u32)) -> Self {
        let width = developed.0.div_ceil(1 << shift);
        let height = developed.1.div_ceil(1 << shift);
        Self {
            key: LevelKey::Developed(shift),
            width,
            height,
            scale: 1.0 / f64::from(1_u32 << shift),
            origin: (0.0, 0.0),
            storage: LevelStorage::Tiled,
            grid: TileGrid::new(width, height, TILE_CORE, TILE_HALO),
        }
    }

    pub const fn bounds(&self) -> LevelRect {
        LevelRect::new(0, 0, self.width, self.height)
    }

    pub const fn pixel_count(&self) -> u64 {
        self.width as u64 * self.height as u64
    }

    /// Maps a developed-frame rectangle to level coordinates.
    pub fn level_rect(&self, stored: RectF) -> RectF {
        RectF::new(
            (stored.x0 - self.origin.0) * self.scale,
            (stored.y0 - self.origin.1) * self.scale,
            (stored.x1 - self.origin.0) * self.scale,
            (stored.y1 - self.origin.1) * self.scale,
        )
    }

    /// Tiles whose core intersects `stored` (developed-frame pixels) grown
    /// by `reach` level pixels.
    pub fn tiles_covering(&self, stored: RectF, reach: f64) -> Vec<TileId> {
        self.grid
            .covering(self.level_rect(stored).expand(reach))
            .map(|(col, row)| TileId {
                level: self.key,
                col,
                row,
            })
            .collect()
    }
}

/// The level ladder of one opened image.
#[derive(Clone, Debug, PartialEq)]
pub struct Pyramid {
    developed: (u32, u32),
    draft: LevelSpec,
    fit: LevelSpec,
    half: LevelSpec,
    full: LevelSpec,
}

impl Pyramid {
    /// Builds the ladder for a developed frame of `developed` pixels and the
    /// binned levels its mosaic supports. The fit plane is the finest binned
    /// level with at most `fit_plane_max_pixels` pixels and both sides
    /// within `max_texture_dimension`. Returns `None` if no binned level fits
    /// a texture.
    pub fn new(
        developed: (u32, u32),
        binned: &[BinnedLevelSpec],
        fit_plane_max_pixels: u64,
        max_texture_dimension: u32,
    ) -> Option<Self> {
        let fits_texture =
            |spec: &&BinnedLevelSpec| spec.width.max(spec.height) <= max_texture_dimension;
        let draft = binned
            .iter()
            .filter(fits_texture)
            .max_by_key(|spec| spec.factor)?;
        let fit = binned
            .iter()
            .filter(fits_texture)
            .filter(|spec| u64::from(spec.width) * u64::from(spec.height) <= fit_plane_max_pixels)
            .min_by_key(|spec| spec.factor)
            .unwrap_or(draft);
        Some(Self {
            developed,
            draft: LevelSpec::binned(*draft),
            fit: LevelSpec::binned(*fit),
            half: LevelSpec::developed(1, developed),
            full: LevelSpec::developed(0, developed),
        })
    }

    pub const fn developed_size(&self) -> (u32, u32) {
        self.developed
    }

    pub const fn draft(&self) -> &LevelSpec {
        &self.draft
    }

    pub const fn fit(&self) -> &LevelSpec {
        &self.fit
    }

    pub fn has_separate_fit(&self) -> bool {
        self.fit.key != self.draft.key
    }

    pub fn level(&self, key: LevelKey) -> Option<&LevelSpec> {
        [&self.draft, &self.fit, &self.half, &self.full]
            .into_iter()
            .find(|level| level.key == key)
    }

    /// Every distinct level, coarse to fine.
    pub fn levels(&self) -> Vec<&LevelSpec> {
        let mut levels = vec![&self.draft];
        if self.has_separate_fit() {
            levels.push(&self.fit);
        }
        levels.push(&self.half);
        levels.push(&self.full);
        levels
    }

    /// The next coarser level that can stand in for `key`: 1:1 → 1:2 → the
    /// fit plane. `None` for the binned planes.
    pub fn coarser(&self, key: LevelKey) -> Option<LevelKey> {
        if key == self.full.key {
            Some(self.half.key)
        } else if key == self.half.key {
            Some(self.fit.key)
        } else {
            None
        }
    }

    /// The level that serves `zoom` (screen pixels per developed pixel):
    /// the coarsest level with enough pixels, within the quality's upscale
    /// tolerance for the fit plane and [`SETTLED_UPSCALE_TOLERANCE`] for
    /// tiles.
    pub fn select(&self, zoom: f64, quality: Quality) -> LevelKey {
        let fit_tolerance = match quality {
            Quality::Draft => DRAFT_UPSCALE_TOLERANCE,
            Quality::Settled => SETTLED_UPSCALE_TOLERANCE,
        };
        if self.fit.scale * fit_tolerance >= zoom {
            self.fit.key
        } else if self.half.scale * SETTLED_UPSCALE_TOLERANCE >= zoom {
            self.half.key
        } else {
            self.full.key
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn gfx() -> Pyramid {
        Pyramid::new(
            (8256, 6192),
            &[
                BinnedLevelSpec {
                    factor: 2,
                    origin: (0, 0),
                    width: 4128,
                    height: 3096,
                },
                BinnedLevelSpec {
                    factor: 4,
                    origin: (0, 0),
                    width: 2064,
                    height: 1548,
                },
            ],
            4_200_000,
            8192,
        )
        .expect("pyramid")
    }

    #[test]
    fn draft_is_the_coarsest_and_fit_the_finest_small_binned_level() {
        let gfx = gfx();
        assert_eq!(gfx.draft().key, LevelKey::Binned(4));
        assert_eq!(gfx.fit().key, LevelKey::Binned(4));
        assert!(!gfx.has_separate_fit());
        assert_eq!(gfx.levels().len(), 3);

        let xpro2 = Pyramid::new(
            (5920, 4038),
            &[
                BinnedLevelSpec {
                    factor: 3,
                    origin: (1, 0),
                    width: 1973,
                    height: 1346,
                },
                BinnedLevelSpec {
                    factor: 6,
                    origin: (1, 0),
                    width: 986,
                    height: 673,
                },
            ],
            4_200_000,
            8192,
        )
        .expect("pyramid");
        assert_eq!(xpro2.draft().key, LevelKey::Binned(6));
        assert_eq!(xpro2.fit().key, LevelKey::Binned(3));
        assert_eq!(xpro2.fit().origin, (1.0, 0.0));
        assert_eq!(xpro2.levels().len(), 4);
        assert!(Pyramid::new((10, 10), &[], 1, 1).is_none());
    }

    #[test]
    fn developed_levels_use_ceiling_sizes_and_tiles() {
        let gfx = gfx();
        let half = gfx.level(LevelKey::HALF).expect("half");
        assert_eq!((half.width, half.height), (4128, 3096));
        let odd = Pyramid::new(
            (5, 3),
            &[BinnedLevelSpec {
                factor: 2,
                origin: (0, 0),
                width: 2,
                height: 1,
            }],
            100,
            100,
        )
        .expect("pyramid");
        let half = odd.level(LevelKey::HALF).expect("half");
        assert_eq!((half.width, half.height), (3, 2));
        assert_eq!(half.storage, LevelStorage::Tiled);
        assert_eq!(odd.fit().storage, LevelStorage::Plane);
    }

    #[test]
    fn selection_never_upscales_a_settled_tile_level() {
        let gfx = gfx();
        let fit_zoom = 2000.0 / 8256.0;
        assert_eq!(gfx.select(fit_zoom, Quality::Settled), LevelKey::Binned(4));
        assert_eq!(gfx.select(0.27, Quality::Settled), LevelKey::HALF);
        assert_eq!(gfx.select(0.26, Quality::Draft), LevelKey::Binned(4));
        assert_eq!(gfx.select(0.5, Quality::Draft), LevelKey::Binned(4));
        assert_eq!(gfx.select(0.5, Quality::Settled), LevelKey::HALF);
        assert_eq!(gfx.select(0.51, Quality::Settled), LevelKey::HALF);
        assert_eq!(gfx.select(0.6, Quality::Draft), LevelKey::FULL);
        assert_eq!(gfx.select(1.0, Quality::Settled), LevelKey::FULL);
        assert_eq!(gfx.select(4.0, Quality::Settled), LevelKey::FULL);
    }

    #[test]
    fn level_rects_follow_the_bin_grid_origin() {
        let spec = LevelSpec::binned(BinnedLevelSpec {
            factor: 3,
            origin: (1, 2),
            width: 10,
            height: 10,
        });
        assert_eq!(
            spec.level_rect(RectF::new(1.0, 2.0, 7.0, 32.0)),
            RectF::new(0.0, 0.0, 2.0, 10.0)
        );
        assert_eq!(LevelKey::Binned(4).label(), "binned k=4");
        assert_eq!(LevelKey::HALF.label(), "1:2");
        assert_eq!(LevelKey::FULL.label(), "1:1");
    }
}
