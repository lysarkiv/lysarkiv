//! Fixed tile grids and view planning.

use image_domain::SourceMap;

use crate::affine::{Affine, quad_intersects_rect};
use crate::levels::{LevelKey, LevelSpec, LevelStorage, Pyramid, Quality};
use crate::rect::{LevelRect, RectF};
use crate::view::ViewState;

/// Tile core size in level pixels.
pub const TILE_CORE: u32 = 512;
/// Pixels every tile carries beyond its core on each side (clipped to the
/// level). Display sampling reaches at most [`SAMPLE_REACH`]; the rest is
/// reserved for spatial-stage kernels and their noise reduction (#321) and
/// defringe (#173) pre-passes, so a source key never depends on an edit. It stays even, so tile
/// origins keep process 9's 2 × 2 cells (#152).
pub const TILE_HALO: u32 = 28;
/// The furthest a display sample reaches beyond the level pixel it falls in:
/// one bilinear tap plus the minification supersampling footprint.
pub const SAMPLE_REACH: f64 = 4.0;

// Every texel a draw samples sees the full spatial-stage kernel (#55)
// after its noise reduction (#321) and defringe (#173) pre-passes.
const _: () = assert!(
    image_domain::MAX_KERNEL_RADIUS
        + image_domain::MAX_DEFRINGE_RADIUS
        + image_domain::MAX_NOISE_RADIUS
        + SAMPLE_REACH as u32
        <= TILE_HALO
);
const _: () = assert!(TILE_HALO.is_multiple_of(2));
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
    /// The level a settled plan of the same view would serve it from:
    /// [`Self::target`] for a settled plan.
    pub settled_target: LevelKey,
    pub quality: Quality,
    /// The bounding box of the visible part of the developed frame (stored
    /// coordinates).
    pub visible_stored: RectF,
    /// Visible tiles of the target level, most central first.
    pub visible: Vec<TileId>,
    /// Settled only: the ring around the visible tiles, most central first.
    pub overscan: Vec<TileId>,
}

/// Plans the tiles of `view` at `quality`. `view_to_stored` maps the view's
/// image coordinates to the developed frame: the orientation alone, or a
/// [`crate::Framing`]'s map (crop, straighten, perspective and distortion).
/// Only tiles that intersect the visible part of the view's image (for a
/// crop, the visible part of the crop) are planned, also when the map
/// rotates or warps.
pub fn plan_view(
    pyramid: &Pyramid,
    view_to_stored: impl Into<SourceMap>,
    view: &ViewState,
    quality: Quality,
) -> ViewPlan {
    plan_view_within(pyramid, view_to_stored, view, quality, u64::MAX)
}

/// [`plan_view`], stepping to coarser levels while the visible tiles of the
/// selected one would need more than `visible_budget` bytes. A large
/// viewport just above 1:2 would otherwise need more 1:1 tiles than the
/// GPU cache can hold at once, and could never settle. The whole-level fit
/// plane is the last resort and is always allowed.
pub fn plan_view_within(
    pyramid: &Pyramid,
    view_to_stored: impl Into<SourceMap>,
    view: &ViewState,
    quality: Quality,
    visible_budget: u64,
) -> ViewPlan {
    let view_to_stored = view_to_stored.into();
    let developed = pyramid.developed_size();
    let frame = RectF::new(0.0, 0.0, f64::from(developed.0), f64::from(developed.1));
    let visible_image = view.visible_image_rect();
    // A warped map's cells, built once per image rectangle.
    let cells = |image: RectF| {
        view_to_stored
            .is_warped()
            .then(|| MappedCells::new(&view_to_stored, image))
    };
    let bounds = |image: RectF, cells: Option<&MappedCells>| match (view_to_stored.affine(), cells)
    {
        (Some(affine), _) => Affine(affine).map_rect_bounds(image).intersect(frame),
        (None, Some(cells)) => cells.bounds().intersect(frame),
        (None, None) => RectF::new(0.0, 0.0, 0.0, 0.0),
    };
    let visible_cells = cells(visible_image);
    let visible_stored = bounds(visible_image, visible_cells.as_ref());
    // A rotated view covers a turned quadrilateral of the frame, a warped
    // one a curved region: keep only tiles that touch it, not every tile of
    // its bounding box.
    let touching = |level: &LevelSpec,
                    image: RectF,
                    cells: Option<&MappedCells>,
                    tiles: Vec<TileId>|
     -> Vec<TileId> {
        let Some(affine) = view_to_stored.affine().map(Affine) else {
            let touched = cells.map(|cells| cells.touched(level)).unwrap_or_default();
            let columns = level.grid.columns() as usize;
            return tiles
                .into_iter()
                .filter(|tile| {
                    touched
                        .get(tile.row as usize * columns + tile.col as usize)
                        .is_some_and(|&touched| touched)
                })
                .collect();
        };
        if affine.is_axis_aligned() {
            return tiles;
        }
        let quad = affine.map_corners(image);
        let reach = SAMPLE_REACH / level.scale;
        tiles
            .into_iter()
            .filter(|tile| {
                level
                    .grid
                    .geometry(tile.col, tile.row)
                    .is_some_and(|geometry| {
                        let core = geometry.core;
                        let stored = RectF::new(
                            f64::from(core.x0) / level.scale + level.origin.0,
                            f64::from(core.y0) / level.scale + level.origin.1,
                            f64::from(core.x1) / level.scale + level.origin.0,
                            f64::from(core.y1) / level.scale + level.origin.1,
                        );
                        quad_intersects_rect(&quad, stored.expand(reach))
                    })
            })
            .collect()
    };
    let select = |quality: Quality| {
        let mut target = pyramid.select(view.zoom(), quality);
        while let Some(level) = pyramid.level(target)
            && visible_tile_bytes(level, visible_stored) > visible_budget
            && let Some(coarser) = pyramid.coarser(target)
        {
            target = coarser;
        }
        target
    };
    let target = select(quality);
    let settled_target = match quality {
        Quality::Settled => target,
        Quality::Draft => select(Quality::Settled),
    };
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
    let mut visible = touching(
        level,
        visible_image,
        visible_cells.as_ref(),
        level.tiles_covering(visible_stored, SAMPLE_REACH),
    );
    order(&mut visible);
    let mut overscan = Vec::new();
    if quality == Quality::Settled {
        // The ring stays inside the view's image (the crop): tiles outside
        // it are never shown.
        let ring = f64::from(TILE_CORE) * 0.5 / level.scale;
        let (iw, ih) = view.image_size();
        let image = RectF::new(0.0, 0.0, iw, ih);
        let ring_image = visible_image.expand(ring).intersect(image);
        let ring_cells = cells(ring_image);
        let ring_stored = bounds(ring_image, ring_cells.as_ref());
        overscan = touching(
            level,
            ring_image,
            ring_cells.as_ref(),
            level.tiles_covering(ring_stored, SAMPLE_REACH),
        )
        .into_iter()
        .filter(|tile| !visible.contains(tile))
        .collect();
        order(&mut overscan);
    }
    ViewPlan {
        target,
        settled_target,
        quality,
        visible_stored,
        visible,
        overscan,
    }
}

/// Cells per side when planning a warped view.
const WARP_CELLS: usize = 16;

/// A warped view's image rectangle cut into [`WARP_CELLS`]² cells, each
/// mapped to the stored box that holds its curved footprint. A cell is
/// sampled at its corners, edge midpoints and centre: a perspective maps
/// its straight edges to straight lines and the radial terms bend them
/// gently over one cell, so the box of the nine points, grown by twice
/// how far a midpoint strays from its chord (a quadratic edge's control
/// point is that far again) and a pixel, holds the whole cell. Sampled
/// cells rather than points keep a plan cheap enough to run every frame
/// (#92: a RAF with a lens profile warps by default).
struct MappedCells {
    boxes: Vec<RectF>,
}

impl MappedCells {
    fn new(map: &SourceMap, image: RectF) -> Self {
        let side = 2 * WARP_CELLS + 1;
        let mapped: Vec<Option<(f64, f64)>> = (0..side)
            .flat_map(|j| {
                (0..side).map(move |i| {
                    (
                        image.x0 + image.width() * i as f64 / (side - 1) as f64,
                        image.y0 + image.height() * j as f64 / (side - 1) as f64,
                    )
                })
            })
            .map(|point| map.apply(point))
            .collect();
        let at = |i: usize, j: usize| mapped[j * side + i];
        let mut boxes = Vec::with_capacity(WARP_CELLS * WARP_CELLS);
        for cell_j in 0..WARP_CELLS {
            for cell_i in 0..WARP_CELLS {
                let (i, j) = (2 * cell_i, 2 * cell_j);
                let mut bounds = RectF::new(f64::MAX, f64::MAX, f64::MIN, f64::MIN);
                let mut missing = false;
                for (di, dj) in (0..3).flat_map(|dj| (0..3).map(move |di| (di, dj))) {
                    match at(i + di, j + dj) {
                        Some((x, y)) => {
                            bounds.x0 = bounds.x0.min(x);
                            bounds.y0 = bounds.y0.min(y);
                            bounds.x1 = bounds.x1.max(x);
                            bounds.y1 = bounds.y1.max(y);
                        }
                        None => missing = true,
                    }
                }
                if bounds.x0 > bounds.x1 {
                    continue;
                }
                // How far each midpoint (of the edges and through the
                // centre) strays from its chord.
                let sag = [
                    ((0, 0), (1, 0), (2, 0)),
                    ((0, 2), (1, 2), (2, 2)),
                    ((0, 0), (0, 1), (0, 2)),
                    ((2, 0), (2, 1), (2, 2)),
                    ((0, 1), (1, 1), (2, 1)),
                    ((1, 0), (1, 1), (1, 2)),
                ]
                .into_iter()
                .filter_map(|(a, m, b)| {
                    let (a, m, b) = (
                        at(i + a.0, j + a.1)?,
                        at(i + m.0, j + m.1)?,
                        at(i + b.0, j + b.1)?,
                    );
                    Some((m.0 - 0.5 * (a.0 + b.0)).hypot(m.1 - 0.5 * (a.1 + b.1)))
                })
                .fold(0.0_f64, f64::max);
                // A cell partly without a source (the crop tool's whole
                // canvas) is grown by its own size instead.
                let grow = if missing {
                    bounds.width().max(bounds.height())
                } else {
                    2.0 * sag
                } + 1.0;
                boxes.push(bounds.expand(grow));
            }
        }
        Self { boxes }
    }

    /// The bounding box of the cells; empty without any.
    fn bounds(&self) -> RectF {
        self.boxes
            .iter()
            .copied()
            .reduce(|a, b| {
                RectF::new(
                    a.x0.min(b.x0),
                    a.y0.min(b.y0),
                    a.x1.max(b.x1),
                    a.y1.max(b.y1),
                )
            })
            .unwrap_or(RectF::new(0.0, 0.0, 0.0, 0.0))
    }

    /// Whether each tile of `level` (row-major) touches some cell.
    fn touched(&self, level: &LevelSpec) -> Vec<bool> {
        let columns = level.grid.columns() as usize;
        let mut touched = vec![false; columns * level.grid.rows() as usize];
        for cell in &self.boxes {
            for (col, row) in level
                .grid
                .covering(level.level_rect(*cell).expand(SAMPLE_REACH))
            {
                touched[row as usize * columns + col as usize] = true;
            }
        }
        touched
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

/// GPU bytes of `tiles`' planes, halos included.
pub fn tiles_bytes(pyramid: &Pyramid, tiles: &[TileId]) -> u64 {
    tiles
        .iter()
        .filter_map(|tile| pyramid.level(tile.level)?.grid.geometry(tile.col, tile.row))
        .map(|geometry| geometry.expanded.pixel_count() * TEXEL_BYTES)
        .sum()
}

/// The tiles a film reads around `plan`'s visible tiles (#479): its
/// blur reaches `reach` (stored coordinates), past what is shown. They are
/// the plan target's tiles while they fit `budget` together with the
/// visible tiles, else those of the finest coarser tiled level that fits:
/// a margin only seen through the blur loses little from coarser pixels,
/// and the visible tiles keep the level the view asked for. Without a
/// tiled level that fits, `None`: the film reads the margin from the
/// whole-frame plane under the tiles.
pub fn film_margin(
    pyramid: &Pyramid,
    plan: &ViewPlan,
    reach: RectF,
    budget: u64,
) -> Option<Vec<TileId>> {
    let visible = tiles_bytes(pyramid, &plan.visible);
    let mut key = plan.target;
    loop {
        let level = pyramid.level(key)?;
        if level.storage != LevelStorage::Tiled {
            return None;
        }
        let tiles: Vec<TileId> = level
            .tiles_covering(reach, SAMPLE_REACH)
            .into_iter()
            .filter(|tile| !plan.visible.contains(tile))
            // A coarser tile wholly under the visible tiles is never read.
            .filter(|tile| {
                key == plan.target
                    || level
                        .grid
                        .geometry(tile.col, tile.row)
                        .is_some_and(|geometry| {
                            let core = geometry.core;
                            let stored = RectF::new(
                                f64::from(core.x0) / level.scale + level.origin.0,
                                f64::from(core.y0) / level.scale + level.origin.1,
                                f64::from(core.x1) / level.scale + level.origin.0,
                                f64::from(core.y1) / level.scale + level.origin.1,
                            );
                            stored.intersect(plan.visible_stored) != stored
                        })
            })
            .collect();
        if visible + tiles_bytes(pyramid, &tiles) <= budget {
            return Some(tiles);
        }
        key = pyramid.coarser(key)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image_domain::{CropRect, Geometry};

    use crate::framing::Framing;
    use crate::levels::BinnedLevelSpec;
    use crate::orientation::Orientation;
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
        let fit = plan_view(&pyramid, Affine::IDENTITY, &view, Quality::Settled);
        assert_eq!(fit.target, LevelKey::Binned(4));
        assert_eq!(fit.visible.len(), 1);

        view.apply_preset(ZoomPreset::Full);
        let full = plan_view(&pyramid, Affine::IDENTITY, &view, Quality::Settled);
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
        let draft = plan_view(&pyramid, Affine::IDENTITY, &view, Quality::Draft);
        assert!(draft.overscan.is_empty());
    }

    #[test]
    fn a_large_viewport_falls_back_to_a_level_whose_visible_tiles_fit_the_budget() {
        let pyramid = gfx();
        // A 5K-class viewport just above 1:2 needs 1:1 tiles by density.
        let mut view = ViewState::new((8256, 6192), (4400, 2800));
        view.zoom_at(0.53 / view.zoom(), (2200.0, 1400.0));
        let unbounded = plan_view(&pyramid, Affine::IDENTITY, &view, Quality::Settled);
        assert_eq!(unbounded.target, LevelKey::FULL);
        let level = pyramid.level(LevelKey::FULL).expect("full");
        let full_bytes = visible_tile_bytes(level, unbounded.visible_stored);
        assert!(full_bytes > 256 << 20, "{full_bytes}");

        let budget = 200 << 20;
        let bounded = plan_view_within(&pyramid, Affine::IDENTITY, &view, Quality::Settled, budget);
        assert_eq!(bounded.target, LevelKey::HALF);
        let half = pyramid.level(LevelKey::HALF).expect("half");
        assert!(visible_tile_bytes(half, bounded.visible_stored) <= budget);
        // Nothing tiled fits: the fit plane is the last resort.
        let tiny = plan_view_within(&pyramid, Affine::IDENTITY, &view, Quality::Settled, 1);
        assert_eq!(tiny.target, pyramid.fit().key);
        assert_eq!(tiny.visible.len(), 1);
    }

    /// The repro's view (a 2x window on a 1080p screen): 1:1 at
    /// 6352x900 with a film whose blur reaches far past it. Its margin at
    /// 1:1 is far more than the cache holds beside the visible tiles, so
    /// it is read from 1:2, then the plane, as the budget shrinks; the
    /// visible tiles always stay at 1:1.
    #[test]
    fn the_film_margin_steps_coarser_until_it_fits_beside_the_visible_tiles() {
        let pyramid = gfx();
        let mut view = ViewState::new((8256, 6192), (6352, 900));
        view.zoom_at(1.0 / view.zoom(), (3176.0, 450.0));
        let plan = plan_view(&pyramid, Affine::IDENTITY, &view, Quality::Settled);
        assert_eq!(plan.target, LevelKey::FULL);
        let full = pyramid.level(LevelKey::FULL).expect("full");
        let visible = visible_tile_bytes(full, plan.visible_stored);
        let reach = plan.visible_stored.expand(700.0);
        let bytes = |tiles: &[TileId]| tiles_bytes(&pyramid, tiles);

        let roomy = film_margin(&pyramid, &plan, reach, u64::MAX).expect("fits");
        assert!(roomy.iter().all(|tile| tile.level == LevelKey::FULL));
        assert!(roomy.iter().all(|tile| !plan.visible.contains(tile)));
        // The margin is bigger than what is shown.
        assert!(bytes(&roomy) > visible, "{} {visible}", bytes(&roomy));

        let budget = visible + bytes(&roomy) - 1;
        let half = film_margin(&pyramid, &plan, reach, budget).expect("fits at 1:2");
        assert!(!half.is_empty());
        assert!(half.iter().all(|tile| tile.level == LevelKey::HALF));
        assert!(visible + bytes(&half) <= budget);

        // Room for the visible tiles only: the plane under them.
        assert_eq!(film_margin(&pyramid, &plan, reach, visible), None);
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
        let plan = plan_view(
            &pyramid,
            rotate.affine((8256.0, 6192.0)),
            &view,
            Quality::Settled,
        );
        assert_eq!(plan.visible_stored, RectF::new(0.0, 5192.0, 1000.0, 6192.0));
        assert!(
            plan.visible
                .iter()
                .all(|tile| tile.col <= 1 && tile.row >= 10)
        );
    }

    fn stored_rect(level: &LevelSpec, tile: &TileId) -> RectF {
        let core = level.grid.geometry(tile.col, tile.row).expect("tile").core;
        RectF::new(
            f64::from(core.x0) / level.scale,
            f64::from(core.y0) / level.scale,
            f64::from(core.x1) / level.scale,
            f64::from(core.y1) / level.scale,
        )
    }

    #[test]
    fn a_cropped_view_plans_only_tiles_intersecting_the_crop() {
        let pyramid = gfx();
        let framing = Framing::new(
            (8256, 6192),
            Orientation::NORMAL,
            Geometry {
                crop: Some(CropRect::new(0.5, 0.5, 0.25, 0.25)),
                ..Geometry::default()
            },
            None,
        );
        let crop = framing.stored_bounds();
        assert_eq!(crop, RectF::new(4128.0, 3096.0, 6192.0, 4644.0));
        // 100 % over the whole crop in a big viewport, planned with overscan.
        let mut view = ViewState::new(framing.output_size(), (2400, 1800));
        view.apply_preset(ZoomPreset::Full);
        let plan = plan_view(
            &pyramid,
            framing.output_to_stored(),
            &view,
            Quality::Settled,
        );
        assert_eq!(plan.target, LevelKey::FULL);
        let level = pyramid.level(LevelKey::FULL).expect("full");
        let reach = crop.expand(SAMPLE_REACH);
        for tile in plan.visible.iter().chain(&plan.overscan) {
            let rect = stored_rect(level, tile);
            assert!(
                !rect.intersect(reach).is_empty(),
                "{tile:?} at {rect:?} is outside the crop"
            );
        }
        // Columns 8..=12 and rows 6..=9 hold the crop (512-pixel cores).
        assert_eq!(plan.visible.len() + plan.overscan.len(), 5 * 4);
    }

    #[test]
    fn a_straightened_crop_skips_tiles_its_bounding_box_would_include() {
        let pyramid = gfx();
        let framing = Framing::new(
            (8256, 6192),
            Orientation::NORMAL,
            Geometry {
                crop: Some(CropRect::new(0.3, 0.3, 0.4, 0.4)),
                straighten_degrees: 30.0,
                ..Geometry::default()
            },
            None,
        );
        let mut view = ViewState::new(framing.output_size(), (8000, 8000));
        view.apply_preset(ZoomPreset::Full);
        let map = Affine(framing.output_to_stored().affine().expect("affine"));
        let plan = plan_view(&pyramid, map, &view, Quality::Draft);
        assert_eq!(plan.target, LevelKey::FULL);
        let level = pyramid.level(LevelKey::FULL).expect("full");
        let boxed = level.tiles_covering(plan.visible_stored, SAMPLE_REACH);
        assert!(plan.visible.len() < boxed.len(), "corners are skipped");
        let (w, h) = framing.output_size();
        let quad = map.map_corners(RectF::new(0.0, 0.0, f64::from(w), f64::from(h)));
        for tile in &boxed {
            let touches =
                quad_intersects_rect(&quad, stored_rect(level, tile).expand(SAMPLE_REACH));
            assert_eq!(plan.visible.contains(tile), touches, "{tile:?}");
        }
    }

    /// A keystoned view, and one through a lens profile (#92), plans the
    /// tiles under its curved footprint: every tile a densely sampled
    /// output point needs, at Full and between levels, and not the far
    /// corners of a keystone's bounding box.
    #[test]
    fn a_warped_view_plans_the_tiles_under_its_footprint() {
        let pyramid = gfx();
        let keystone = Framing::new(
            (8256, 6192),
            Orientation::NORMAL,
            Geometry {
                perspective_vertical: -100.0,
                perspective_horizontal: 40.0,
                distortion: -50.0,
                ..Geometry::default()
            },
            None,
        );
        let lens = Framing::with_lens(
            (8256, 6192),
            Orientation::NORMAL,
            Geometry::default(),
            None,
            image_domain::LensDistortion::new((8256, 6192), [-0.0388, -0.0006, 0.0064]),
        );
        for (framing, window) in [
            (&keystone, (9000, 9000)),
            (&lens, (9000, 9000)),
            (&lens, (2000, 1500)),
        ] {
            let map = framing.output_to_stored();
            assert!(map.is_warped());
            let mut view = ViewState::new(framing.output_size(), window);
            view.apply_preset(ZoomPreset::Full);
            if window.0 < 9000 {
                // Off centre, towards the curved corner.
                view.pan(-2500.0, -2000.0);
            }
            let plan = plan_view(&pyramid, map, &view, Quality::Draft);
            assert_eq!(plan.target, LevelKey::FULL);
            assert_eq!(plan.settled_target, LevelKey::FULL);
            let level = pyramid.level(LevelKey::FULL).expect("full");
            let visible = view.visible_image_rect();
            for j in 0..=200 {
                for i in 0..=200 {
                    let point = (
                        visible.x0 + visible.width() * f64::from(i) / 200.0,
                        visible.y0 + visible.height() * f64::from(j) / 200.0,
                    );
                    let (x, y) = map.apply(point).expect("valid");
                    let bounds = plan.visible_stored.expand(1e-6);
                    assert!(bounds.x0 <= x && x <= bounds.x1 && bounds.y0 <= y && y <= bounds.y1);
                    let needed = level
                        .tiles_covering(RectF::new(x - 0.01, y - 0.01, x + 0.01, y + 0.01), 0.0);
                    for tile in needed {
                        assert!(plan.visible.contains(&tile), "{tile:?} for {point:?}");
                    }
                }
            }
            if framing != &keystone {
                continue;
            }
            let boxed = level.tiles_covering(plan.visible_stored, SAMPLE_REACH);
            assert!(plan.visible.len() < boxed.len(), "corners are skipped");
        }
    }
}
