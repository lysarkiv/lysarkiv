//! The zoomable Develop view (#51): a binned draft first, then a level
//! pyramid of regional 1:2 and 1:1 tiles, composed on the GPU per frame.

mod pool;
mod produce;
mod service;
mod session;

pub use pool::{
    DevelopPool, MAX_DECODES, NextDecode, PhotoRequest, PoolConfig, PoolPump, PoolStats, Shown,
    VisibleState, next_decode, prefetch_offsets,
};
pub use service::{
    DEVELOP_OPEN_THREAD_NAME, DEVELOP_TILE_THREAD_NAME, DevelopConfig, DevelopEvent,
    DevelopService, DevelopServiceError, OpenedImage, ReadyClarity, ReadyTile, ServiceStats,
    SourceVariant,
};
pub use session::{
    ComposeOutcome, ComposeReport, ComposedFrame, DevelopStats, DevelopView, FilmMargin,
    FrameHistogram, FrameImage, FrameMode, GPU_CACHE_BYTES, PICK_RADIUS_MAX, PICK_RADIUS_MIN,
    PickError, PumpResult, SETTLE_DELAY, StageKey, StageRuns, WhiteBalancePick,
};
