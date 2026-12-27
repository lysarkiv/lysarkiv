//! Slint-, GPU- and RAW-free planning for the zoomable Develop view.
//!
//! This crate owns the geometry and policy that decide *what* the Develop
//! view must show, independent of how pixels are produced or drawn:
//!
//! - [`Orientation`]: the EXIF display orientation as an exact mapping between
//!   displayed and stored (developed-frame) coordinates;
//! - [`Framing`]: crop, straighten, quarter turns and flip resolved into
//!   affine maps between the output, the oriented frame and the stored
//!   frame, and [`CropTool`], the crop tool's interaction model (#61);
//! - [`frame_preview`]: the same framing applied to a camera preview, for
//!   thumbnails and stand-ins (#87);
//! - [`ViewState`]: physical-pixel Fit / 1:2 / 100 % / free zoom, zoom around
//!   an anchor, pan and clamping, and the click-to-zoom toggle;
//! - [`PointerGesture`]: the click-versus-drag decision (a click toggles the
//!   zoom, a drag pans and never zooms);
//! - [`Pyramid`] and [`LevelKey`]: the level ladder (binned draft and fit
//!   planes from the mosaic, developed 1:2 and 1:1 tiles) and level selection
//!   for [`Quality::Draft`] and [`Quality::Settled`];
//! - [`TileGrid`] and [`plan_view`]: fixed tile cores with a halo, and the
//!   visible and overscan tiles of a view in priority order;
//! - [`StageParams`] and the stage keys ([`SourceKey`] → [`LinearKey`] →
//!   [`SpatialKey`]) plus the non-keyed final pass ([`FinalParams`]);
//! - [`ByteLru`]: the byte-bounded, evict-before-insert cache used for both
//!   the CPU and GPU tile caches;
//! - [`PresentationGate`]: a settled presentation is never replaced by an
//!   older or draft one.
//!
//! The design is the one adopted in the zoom-level editing decision record
//! (`docs/viability-checkpoint.md`), rewritten for durability.

mod affine;
mod crop_tool;
mod framing;
mod gesture;
mod keys;
mod levels;
mod lru;
mod mask_tool;
mod orientation;
mod presentation;
mod preview;
mod rect;
mod tiles;
mod view;

pub use affine::{Affine, map_bounds, quad_intersects_rect};
pub use crop_tool::{AspectPreset, CropHit, CropTool, CustomAspect};
pub use framing::Framing;
pub use gesture::{GestureAction, PointerGesture};
pub use keys::{
    DetailFields, DevelopKey, FinalParams, LinearKey, LinearParams, PIPELINE_VERSION, SourceId,
    SourceKey, SpatialKey, SpatialParams, SpatialPlane, SpotKey, StageParams, WhiteBalanceKey,
};
pub use levels::{
    BinnedLevelSpec, DRAFT_UPSCALE_TOLERANCE, LevelKey, LevelSpec, LevelStorage, Pyramid, Quality,
    SETTLED_UPSCALE_TOLERANCE,
};
pub use lru::{ByteLru, LruStats, UNPROTECTED};
pub use mask_tool::{
    BrushSettings, MaskFrame, MaskHit, MaskKind, MaskMarks, MaskPart, MaskRelease, MaskTool, dashes,
};
pub use orientation::Orientation;
pub use presentation::{PresentationGate, PresentationKey, PresentationRejection};
pub use preview::{PreviewImage, frame_preview};
pub use rect::{LevelRect, RectF};
pub use tiles::{
    SAMPLE_REACH, TEXEL_BYTES, TILE_CORE, TILE_HALO, TileGeometry, TileGrid, TileId, ViewPlan,
    film_margin, plan_view, plan_view_within, tiles_bytes, visible_tile_bytes,
};
pub use view::{BoundsEase, MAX_ZOOM, ViewEase, ViewState, ZoomMode, ZoomPreset, ease_out};
