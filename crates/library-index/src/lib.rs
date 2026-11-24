//! Library indexing: discovering supported files under a folder, reading
//! their capture metadata and embedded previews through `raw-loader`,
//! caching oriented thumbnails, and recording everything in the unified
//! catalog (`catalog-sqlite`) on background threads.
//!
//! Originals are only ever opened for reading. Thumbnails live in a cache
//! directory chosen by the caller (normally the app's cache dir), never next
//! to the originals. Edited photos also get developed thumbnails rendered
//! through `render-core` (#108); see [`render_developed`].
//!
//! The [`VolumeMonitor`] (#227) keeps the catalog's volumes in step with
//! what is mounted, so a scan never mistakes an unplugged disk or a dead
//! share for deleted photos.

mod developed;
mod discover;
mod listing;
mod monitor;
mod mounts;
mod relink;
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
pub use listing::{Entry, EntryKind, Method as ListingMethod, list, list_with_read_dir};
pub use monitor::{
    Holder, MonitorOptions, PROBE_FINGERPRINTS, PROBE_SAMPLES, ProbeResult, RefreshReason,
    VolumeEvent, VolumeHandle, VolumeMonitor, VolumeQuestion, VolumeStatus, content_probe,
};
pub use mounts::{
    Mount, MountSource, PROBE_DEADLINE, Reach, SystemMounts, identity_from_mount, identity_key,
    mount_of, mount_table, normalize_share_url, probe_directory, share_url_from_mount,
    with_deadline,
};
pub use relink::{
    Duplicate, Found, Mismatch, PLAN_WORKERS, PlanItem, PlanProgress, RelinkPlan, plan_relink,
};
pub use service::{
    ACCESS_HINT, BACKGROUND_WORKERS, EXTRACTOR_VERSION, IndexConfig, IndexEvent, IndexService,
    Notify, ScanGeneration, ScanProgress, SyncChange, VolumeSync, normalize_exif_time,
    offline_message, photo_metadata,
};
pub use thumbnail::{
    THUMBNAIL_LONG_EDGE, THUMBNAIL_PIPELINE_VERSION, ThumbnailPixels, ThumbnailStore,
    make_thumbnail, orient,
};
