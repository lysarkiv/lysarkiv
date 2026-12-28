//! Library indexing: discovering supported files under a folder, reading
//! their capture metadata and embedded previews through `raw-loader`,
//! caching oriented thumbnails, and recording everything in the unified
//! catalog (`catalog-sqlite`) on background threads.
//!
//! Originals are only ever opened for reading, with one exception: Move to
//! Trash ([`trash_photos`], #316) moves a photo's files to the Trash at the
//! user's request, and its undo moves them back. Nothing deletes them.
//! Thumbnails live in a cache
//! directory chosen by the caller (normally the app's cache dir), never next
//! to the originals. Edited photos also get developed thumbnails rendered
//! through `render-core` (#108); see [`render_developed`].
//!
//! The [`VolumeMonitor`] (#227) keeps the catalog's volumes in step with
//! what is mounted, so a scan never mistakes an unplugged disk or a dead
//! share for deleted photos.

mod copy;
mod developed;
mod discover;
mod holding;
mod import;
mod listing;
mod monitor;
mod mounts;
mod offline;
mod rebuild;
mod relink;
mod service;
mod thumbnail;
mod trash;

pub use copy::{
    BY_DATE, Copied, CopyError, CopyRequest, ImportNaming, Organise, Placement,
    RESERVE_SUFFIX as IMPORT_RESERVE_SUFFIX, SIDECAR_EXTENSIONS, TEMP_PREFIX as IMPORT_TEMP_PREFIX,
    TEMP_SUFFIX as IMPORT_TEMP_SUFFIX, copy_verified, free_space_for, remove_leftovers,
    remove_reservation_at, sidecars, sync_folder,
};
pub use developed::{
    DEVELOPED_BUDGET_BYTES, DEVELOPED_THUMBNAIL_VERSION, DevelopedSource, RenderPriority, Trimmed,
    camera_of, developed_entry, developed_key, developed_key_at, developed_look,
    develops_without_preview, photo_camera, photo_develops_without_preview, render_developed,
    render_developed_at, shows_develop_edits,
};
pub use discover::{
    Discovery, FINGERPRINT_SCHEME, FINGERPRINT_SPAN, file_identity, fingerprint, is_supported,
};
pub use holding::{
    HOLDING_FOLDER, HoldingJournal, ShareTrash, held_path, is_held, original_path,
    prune_holding_parents, share_key,
};
pub use import::{
    CANDIDATE_THUMBNAIL_EDGE, Candidate, CandidatePreview, Skipped, VIDEO_EXTENSIONS,
    candidate_preview, is_video, list_candidates, subfolders_of, suspected_duplicate,
};
pub use listing::{Entry, EntryKind, Method as ListingMethod, list, list_with_read_dir};
pub use monitor::{
    Holder, MonitorOptions, PROBE_FINGERPRINTS, PROBE_SAMPLES, ProbeResult, RefreshReason,
    VolumeEvent, VolumeHandle, VolumeMonitor, VolumeQuestion, VolumeStatus, content_probe,
};
pub use mounts::{
    Mount, MountKey, MountSource, PROBE_DEADLINE, Reach, SystemMounts, ask_system_until,
    forget_mount, identity_from_mount, identity_key, mount_of, mount_table, normalize_share_url,
    probe_directory, share_url_from_mount, touch_path, touch_volume, touch_volume_until,
    volume_not_responding, with_deadline,
};
pub use offline::{
    DEVELOP_WAIT_LIMIT, DevelopedLook, ESTIMATED_EMBEDDED_READ, ESTIMATED_PREVIEW_BYTES,
    ESTIMATED_RAW_READ, FREE_SPACE_FLOOR, FolderRender, FolderRenderState, LocalPreviewStatus,
    OfflineConfig, OfflinePreviews, OfflineStatus, PassActivity, PolicyCost, StoredView,
    VolumePreviewStatus, WantedPreview, free_bytes, preview_long_edge,
};
pub use rebuild::{RebuildOutcome, Rebuilt, ThumbnailRebuilder, ThumbnailRequest};
pub use relink::{
    Duplicate, Found, Mismatch, PLAN_WORKERS, PlanItem, PlanProgress, RelinkPlan, plan_relink,
};
pub use service::{
    ACCESS_HINT, BACKGROUND_WORKERS, EXTRACTOR_VERSION, FolderProblem, ImportHandle, IndexConfig,
    IndexEvent, IndexService, Notify, SUPPORT_VERSION, ScanGate, ScanGeneration, ScanHold,
    ScanProgress, SyncChange, VolumeSync, normalize_exif_time, offline_message, photo_metadata,
    preview_store_dir, set_background_priority, set_utility_priority,
};
pub use thumbnail::{
    EncodedPreview, LIGHTROOM_THUMBNAIL_PIPELINE_VERSION, MAX_PREVIEW_LONG_EDGE,
    MIN_PREVIEW_LONG_EDGE, PREVIEW_JPEG_QUALITY, PREVIEW_LONG_EDGE, PREVIEW_PIPELINE_VERSION,
    THUMBNAIL_LONG_EDGE, THUMBNAIL_PIPELINE_VERSION, ThumbnailPixels, ThumbnailStore,
    encode_preview, make_thumbnail, orient,
};
pub use trash::{
    FileStamp, FolderTrash, NoTrash, PAIRED_JPEG_EXTENSIONS, PhotoFiles, Trash, Trashed,
    TrashedPhoto, no_trash, photo_files, put_back, trash_photos,
};
