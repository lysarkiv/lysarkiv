//! Fixed tile grids and view planning.

use crate::levels::{LevelKey, LevelSpec, Pyramid, Quality};
use crate::orientation::Orientation;
use crate::rect::{LevelRect, RectF};
use crate::view::ViewState;

/// Tile core size in level pixels.
pub const TILE_CORE: u32 = 512;
/// Pixels every tile carries beyond its core on each side (clipped to the
/// level). Display sampling reaches at most [`SAMPLE_REACH`]; the rest is
/// reserved for spatial-stage kernels, so a source key never depends on an
/// edit.
pub const TILE_HALO: u32 = 16;
/// The furthest a display sample reaches beyond the level pixel it falls in:
/// one bilinear tap plus the minification supersampling footprint.
pub const SAMPLE_REACH: f64 = 4.0;
/// Bytes per texel of an RGBA16F plane or tile.
pub const TEXEL_BYTES: u64 = 8;

/// A tile of one level. Whole-level planes are the single tile `(0, 0)`.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TileId {
    pub level: LevelKey,
    pub col: u32,
    pub row: u32,
}

/// The core a tile owns and the expanded rectangle it holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TileGeometry {
    pub core: LevelRect,
    pub expanded: LevelRect,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TileGrid {
    width: u32,
    height: u32,
    core: u32,
    halo: u32,
}

impl TileGrid {
    pub const fn new(width: u32, height: u32, core: u32, halo: u32) -> Self {
        Self {
            width,
            height,
            core: if core == 0 { 1 } else { core },
            halo,
        }
    }

    /// One tile covering the whole level, without a halo.
    pub const fn single(width: u32, height: u32) -> Self {
        let side = if width > height { width } else { height };
        Self::new(width, height, if side == 0 { 1 } else { side }, 0)
    }

    pub const fn halo(&self) -> u32 {
        self.halo
    }

    pub const fn columns(&self) -> u32 {
        self.width.div_ceil(self.core)
    }

    pub const fn rows(&self) -> u32 {
        self.height.div_ceil(self.core)
    }

    pub const fn len(&self) -> u32 {
        self.columns() * self.rows()
    }

    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn geometry(&self, col: u32, row: u32) -> Option<TileGeometry> {
        if col >= self.columns() || row >= self.rows() {
            return None;
        }
        let core = LevelRect::new(
            col * self.core,
            row * self.core,
            ((col + 1) * self.core).min(self.width),
            ((row + 1) * self.core).min(self.height),
        );
        let expanded = LevelRect::new(
            core.x0.saturating_sub(self.halo),
            core.y0.saturating_sub(self.halo),
            (core.x1 + self.halo).min(self.width),
            (core.y1 + self.halo).min(self.height),
        );
        Some(TileGeometry { core, expanded })
    }

    /// `(col, row)` of every tile whose core intersects `rect`.
    pub fn covering(&self, rect: RectF) -> impl Iterator<Item = (u32, u32)> + use<> {
        let clipped = rect.intersect(RectF::new(
            0.0,
            0.0,
            f64::from(self.width),
            f64::from(self.height),
        ));
        let core = f64::from(self.core);
        let (c0, c1, r0, r1) = if clipped.is_empty() {
            (0, 0, 0, 0)
        } else {
            (
                (clipped.x0 / core).floor() as u32,
                ((clipped.x1 / core).ceil() as u32).min(self.columns()),
                (clipped.y0 / core).floor() as u32,
                ((clipped.y1 / core).ceil() as u32).min(self.rows()),
            )
        };
        (r0..r1).flat_map(move |row| (c0..c1).map(move |col| (col, row)))
    }
}

/// What one view needs.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewPlan {
    /// The level that serves the view at the requested quality.
    pub target: LevelKey,
    pub quality: Quality,
    /// The visible part of the developed frame (stored coordinates).
    pub visible_stored: RectF,
    /// Visible tiles of the target level, most central first.
    pub visible: Vec<TileId>,
    /// Settled only: the ring around the visible tiles, most central first.
    pub overscan: Vec<TileId>,
}

/// Plans the tiles of `view` (shown with `orientation`) at `quality`.
pub fn plan_view(
    pyramid: &Pyramid,
    orientation: Orientation,
    view: &ViewState,
    quality: Quality,
) -> ViewPlan {
    plan_view_within(pyramid, orientation, view, quality, u64::MAX)
}

/// [`plan_view`], stepping to coarser levels while the visible tiles of the
/// selected one would need more than `visible_budget` bytes. A large
/// viewport just above 1:2 would otherwise need more 1:1 tiles than the
/// GPU cache can hold at once, and could never settle. The whole-level fit
/// plane is the last resort and is always allowed.
pub fn plan_view_within(
    pyramid: &Pyramid,
    orientation: Orientation,
    view: &ViewState,
    quality: Quality,
    visible_budget: u64,
) -> ViewPlan {
    let developed = pyramid.developed_size();
    let stored = (f64::from(developed.0), f64::from(developed.1));
    let visible_stored = orientation.rect_to_stored(view.visible_image_rect(), stored);
    let mut target = pyramid.select(view.zoom(), quality);
    while let Some(level) = pyramid.level(target)
        && visible_tile_bytes(level, visible_stored) > visible_budget
        && let Some(coarser) = pyramid.coarser(target)
    {
        target = coarser;
    }
    let level = pyramid
        .level(target)
        .expect("selected levels belong to the pyramid");
    let level_visible = level.level_rect(visible_stored);
    let centre = level_visible.center();
    let order = |tiles: &mut Vec<TileId>| {
        let distance = |tile: &TileId| {
            let core = level
                .grid
                .geometry(tile.col, tile.row)
                .map_or(LevelRect::new(0, 0, 0, 0), |geometry| geometry.core);
            let x = f64::from(core.x0 + core.x1) * 0.5 - centre.0;
            let y = f64::from(core.y0 + core.y1) * 0.5 - centre.1;
            x * x + y * y
        };
        tiles.sort_by(|a, b| distance(a).total_cmp(&distance(b)).then(a.cmp(b)));
    };
    let mut visible = level.tiles_covering(visible_stored, SAMPLE_REACH);
    order(&mut visible);
    let mut overscan = Vec::new();
    if quality == Quality::Settled {
        let ring = f64::from(TILE_CORE) * 0.5 / level.scale;
        overscan = level
            .tiles_covering(visible_stored.expand(ring), SAMPLE_REACH)
            .into_iter()
            .filter(|tile| !visible.contains(tile))
            .collect();
        order(&mut overscan);
    }
    ViewPlan {
        target,
        quality,
        visible_stored,
        visible,
        overscan,
    }
}

/// GPU bytes of the tiles of `level` that cover `visible_stored`.
pub fn visible_tile_bytes(level: &LevelSpec, visible_stored: RectF) -> u64 {
    level
        .tiles_covering(visible_stored, SAMPLE_REACH)
        .into_iter()
        .filter_map(|tile| level.grid.geometry(tile.col, tile.row))
        .map(|geometry| geometry.expanded.pixel_count() * TEXEL_BYTES)
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::levels::BinnedLevelSpec;
    use crate::view::ZoomPreset;

    fn gfx() -> Pyramid {
        Pyramid::new(
            (8256, 6192),
            &[BinnedLevelSpec {
                factor: 4,
                origin: (0, 0),
                width: 2064,
                height: 1548,
            }],
            4_200_000,
            8192,
        )
        .expect("pyramid")
    }

    #[test]
    fn tile_cores_partition_the_level_and_halos_clip_to_it() {
        let grid = TileGrid::new(1100, 600, 512, 16);
        assert_eq!((grid.columns(), grid.rows(), grid.len()), (3, 2, 6));
        let mut covered = 0_u64;
        for row in 0..grid.rows() {
            for col in 0..grid.columns() {
                let geometry = grid.geometry(col, row).expect("tile");
                assert!(geometry.expanded.contains(geometry.core));
                covered += geometry.core.pixel_count();
            }
        }
        assert_eq!(covered, 1100 * 600);
        let corner = grid.geometry(2, 1).expect("corner");
        assert_eq!(corner.core, LevelRect::new(1024, 512, 1100, 600));
        assert_eq!(corner.expanded, LevelRect::new(1008, 496, 1100, 600));
        assert!(grid.geometry(3, 0).is_none());
        let single = TileGrid::single(30, 20);
        assert_eq!(single.len(), 1);
        assert_eq!(
            single.geometry(0, 0).expect("plane").expanded,
            LevelRect::new(0, 0, 30, 20)
        );
    }

    #[test]
    fn fit_plans_the_pinned_plane_and_full_plans_central_tiles_first() {
        let pyramid = gfx();
        let mut view = ViewState::new((8256, 6192), (2000, 1500));
        let fit = plan_view(&pyramid, Orientation::NORMAL, &view, Quality::Settled);
        assert_eq!(fit.target, LevelKey::Binned(4));
        assert_eq!(fit.visible.len(), 1);

        view.apply_preset(ZoomPreset::Full);
        let full = plan_view(&pyramid, Orientation::NORMAL, &view, Quality::Settled);
        assert_eq!(full.target, LevelKey::FULL);
        // 2000x1500 around the centre (4128, 3096), plus the sample reach.
        assert_eq!(full.visible.len(), 5 * 4);
        let first = full.visible[0];
        assert!((7..=8).contains(&first.col) && (5..=6).contains(&first.row));
        assert!(!full.overscan.is_empty());
        assert!(
            full.overscan
                .iter()
                .all(|tile| !full.visible.contains(tile))
        );
        let draft = plan_view(&pyramid, Orientation::NORMAL, &view, Quality::Draft);
        assert!(draft.overscan.is_empty());
    }

    #[test]
    fn a_large_viewport_falls_back_to_a_level_whose_visible_tiles_fit_the_budget() {
        let pyramid = gfx();
        // A 5K-class viewport just above 1:2 needs 1:1 tiles by density.
        let mut view = ViewState::new((8256, 6192), (4400, 2800));
        view.zoom_at(0.53 / view.zoom(), (2200.0, 1400.0));
        let unbounded = plan_view(&pyramid, Orientation::NORMAL, &view, Quality::Settled);
        assert_eq!(unbounded.target, LevelKey::FULL);
        let level = pyramid.level(LevelKey::FULL).expect("full");
        let full_bytes = visible_tile_bytes(level, unbounded.visible_stored);
        assert!(full_bytes > 256 << 20, "{full_bytes}");

        let budget = 200 << 20;
        let bounded = plan_view_within(
            &pyramid,
            Orientation::NORMAL,
            &view,
            Quality::Settled,
            budget,
        );
        assert_eq!(bounded.target, LevelKey::HALF);
        let half = pyramid.level(LevelKey::HALF).expect("half");
        assert!(visible_tile_bytes(half, bounded.visible_stored) <= budget);
        // Nothing tiled fits: the fit plane is the last resort.
        let tiny = plan_view_within(&pyramid, Orientation::NORMAL, &view, Quality::Settled, 1);
        assert_eq!(tiny.target, pyramid.fit().key);
        assert_eq!(tiny.visible.len(), 1);
    }

    #[test]
    fn rotated_views_plan_the_stored_region_under_the_viewport() {
        let pyramid = gfx();
        let rotate = Orientation::from_exif(6);
        let (w, h) = rotate.displayed_size((8256, 6192));
        let mut view = ViewState::new((w, h), (1000, 1000));
        view.apply_preset(ZoomPreset::Full);
        // Top-left of the displayed image is the stored bottom-left.
        view.pan(1e9, 1e9);
        let plan = plan_view(&pyramid, rotate, &view, Quality::Settled);
        assert_eq!(plan.visible_stored, RectF::new(0.0, 5192.0, 1000.0, 6192.0));
        assert!(
            plan.visible
                .iter()
                .all(|tile| tile.col <= 1 && tile.row >= 10)
        );
    }
}
