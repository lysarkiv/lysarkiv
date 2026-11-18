//! Library indexing: discovering supported files under a folder, reading
//! their capture metadata and embedded previews through `raw-loader`,
//! caching oriented thumbnails, and recording everything in the unified
//! catalog (`catalog-sqlite`) on background threads.
//!
//! Originals are only ever opened for reading. Thumbnails live in a cache
//! directory chosen by the caller (normally the app's cache dir), never next
//! to the originals. Edited photos also get developed thumbnails rendered
//! through `render-core` (#108); see [`render_developed`].

mod developed;
mod discover;
mod service;
mod thumbnail;

pub use developed::{
    DEVELOPED_BUDGET_BYTES, DEVELOPED_THUMBNAIL_VERSION, DevelopedSource, Trimmed, developed_entry,
    developed_key, developed_key_at, render_developed, render_developed_at, shows_develop_edits,
};
pub use discover::{
    Discovery, FINGERPRINT_SCHEME, FINGERPRINT_SPAN, SUPPORTED_EXTENSIONS, file_identity,
    fingerprint, is_supported,
};
pub use service::{
    EXTRACTOR_VERSION, IndexConfig, IndexEvent, IndexService, Notify, ScanGeneration, ScanProgress,
    normalize_exif_time, photo_metadata,
};
pub use thumbnail::{
    THUMBNAIL_LONG_EDGE, THUMBNAIL_PIPELINE_VERSION, ThumbnailPixels, ThumbnailStore,
    make_thumbnail, orient,
};
