//! Developed thumbnails (#108): a photo whose develop settings change its
//! look gets a grid thumbnail rendered by `render-core` from the RAW, so the
//! grid, the filmstrip and Develop's stand-ins show every develop edit.
//!
//! - **What is developed.** [`shows_develop_edits`] decides: any adjustment
//!   other than geometry differs from the defaults. Unedited photos, photos
//!   reset to the defaults and geometry-only edits keep the embedded-preview
//!   thumbnail (framed by the decode workers, #87), which costs nothing to
//!   make and is byte for byte what it was. A photo the indexer read
//!   ([`IndexState::Indexed`]: Validated or Opens) but whose file has no
//!   embedded preview it could use has no such thumbnail, so it shows its
//!   developed look even unedited ([`develops_without_preview`], #291):
//!   the defaults, rendered the same way, never at index time.
//! - **How.** [`render_developed`] is a real render through render-core at
//!   [`THUMBNAIL_LONG_EDGE`] from the coarsest binned level that still has a
//!   block per output pixel ([`SourceScale::Binned`]). Every stage runs as
//!   in an export, so a new control is covered without work here.
//! - **Where.** In the thumbnail cache under `developed/`, sharded like the
//!   embedded thumbnails, keyed by [`developed_key`]: the photo, its file
//!   version, the settings' render key (process version plus every
//!   adjustment) and [`DEVELOPED_THUMBNAIL_VERSION`]. The catalog does not
//!   index them: a changed setting is a new key, a missing file is rendered
//!   again, and [`ThumbnailStore::trim_developed`] keeps the directory within
//!   a byte budget, oldest first. A photo with no embedded preview has its
//!   last developed thumbnail's key recorded beside them
//!   ([`ThumbnailStore::remember_developed`]), so it has something to show
//!   while its new look cannot be made (#291 review).
//! - **How many.** At most [`FILE_RENDERS`] renders decode their RAW at
//!   once, wherever they run; background ones ([`RenderPriority`]) hold at
//!   most one of them and wait while a tile on screen waits. Reading a file
//!   marks it recently used.

#[cfg(test)]
include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, SystemTime};

use catalog_sqlite::{
    CacheEntry, IndexState, LibraryPhoto, PhotoId, PhotoMetadata, PreviewKind, PreviewOrigin,
    Storage,
};
use develop_settings::{Adjustments, DevelopSettings, Geometry, RenderKey};
use image::RgbImage;
use image::codecs::jpeg::JpegEncoder;
use raw_loader::MosaicSource;
use render_core::{RenderControl, RenderError, RenderRequest, SourceScale};
use sha2::{Digest, Sha256};

use crate::discover::hex;
use crate::thumbnail::{
    JPEG_QUALITY, THUMBNAIL_LONG_EDGE, ThumbnailStore, move_file, sharded, write_atomically,
};

/// Bumped whenever developed thumbnail pixels would change for the same
/// file and settings in a way the settings' render key does not capture
/// (the size, the source scale policy, the encoding), so old files are
/// rendered again rather than reused. Process versions are in the render key.
pub const DEVELOPED_THUMBNAIL_VERSION: u32 = 1;

/// The developed thumbnails' default disk budget: about 10,000 thumbnails.
pub const DEVELOPED_BUDGET_BYTES: u64 = 512 * 1024 * 1024;

/// Whether `settings` change a photo's look beyond its framing, so its
/// thumbnail must be developed. Geometry alone is applied to the embedded
/// preview (#87).
pub fn shows_develop_edits(settings: &DevelopSettings) -> bool {
    let mut adjustments = settings.adjustments.for_render();
    adjustments.to_mut().geometry = Geometry::default();
    *adjustments != Adjustments::default()
}

/// Whether a photo shows its developed look even with no develop edits
/// (#291): it was indexed, so it can be developed (Validated or Opens), but
/// it has no thumbnail, because its file has no embedded preview the
/// indexer could use (for example Apple's ProRAW DNGs and film scanners'
/// LinearRaw DNGs). Unsupported files only ever show their embedded
/// preview (#282); a photo with a thumbnail (embedded or Lightroom's) is
/// never developed for want of one.
pub fn develops_without_preview(indexed: bool, thumbnail: Option<&CacheEntry>) -> bool {
    indexed && thumbnail.is_none()
}

/// [`develops_without_preview`] of a library photo.
pub fn photo_develops_without_preview(photo: &LibraryPhoto) -> bool {
    develops_without_preview(
        photo.index_state == IndexState::Indexed,
        photo.thumbnail.as_ref(),
    )
}

/// The settings a photo's look is developed with, or `None` when it shows
/// its embedded preview: its committed `settings` when they change its look
/// ([`shows_develop_edits`]), else the defaults (or its geometry-only
/// settings) when it has no preview ([`develops_without_preview`]).
pub fn developed_look(
    settings: Option<&DevelopSettings>,
    without_preview: bool,
) -> Option<DevelopSettings> {
    match settings {
        Some(settings) if without_preview || shows_develop_edits(settings) => {
            Some(settings.clone())
        }
        None if without_preview => Some(DevelopSettings::default()),
        _ => None,
    }
}

/// The camera of a photo with `metadata` as camera profiles name it
/// (#254), for [`DevelopSettings::settled_render_key_for`] and
/// [`DevelopSettings::resolved_render_key_for`]; `None` without a model.
pub fn photo_camera(metadata: Option<&PhotoMetadata>) -> Option<String> {
    let metadata = metadata?;
    camera_of(metadata.make.as_deref(), metadata.model.as_deref())
}

/// [`photo_camera`] from the make and model.
pub fn camera_of(make: Option<&str>, model: Option<&str>) -> Option<String> {
    let model = model.filter(|model| !model.trim().is_empty())?;
    Some(camera_profiles::camera_model(make.unwrap_or(""), model))
}

/// The cache key of `photo`'s developed thumbnail for one file version and
/// its settings' `render_key`: one that names the camera profile as
/// resolved ([`DevelopSettings::settled_render_key_for`] or
/// [`DevelopSettings::resolved_render_key_for`]), so a profile installed,
/// removed or replaced makes a new key (#254).
pub fn developed_key(photo: &PhotoId, source_fingerprint: &str, render_key: &RenderKey) -> String {
    developed_key_at(photo, source_fingerprint, render_key, THUMBNAIL_LONG_EDGE)
}

/// The cache key of a developed preview of `photo` at `long_edge` pixels
/// (Survey's tiles, #132): [`developed_key`] at another size. It lives in
/// the same directory, so [`ThumbnailStore::trim_developed`] bounds both.
pub fn developed_key_at(
    photo: &PhotoId,
    source_fingerprint: &str,
    render_key: &RenderKey,
    long_edge: u32,
) -> String {
    let mut hasher = Sha256::new();
    for part in [
        photo.as_str().as_bytes(),
        source_fingerprint.as_bytes(),
        render_key.as_bytes(),
        &DEVELOPED_THUMBNAIL_VERSION.to_le_bytes(),
        &long_edge.to_le_bytes(),
        b"developed",
    ] {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part);
    }
    hex(&hasher.finalize())
}

/// The cache entry for a developed thumbnail with `key`, rendered with
/// `render_key`: what [`ThumbnailStore::load`] reads. Its size is unknown
/// until it is loaded.
pub fn developed_entry(key: &str, source_fingerprint: &str, render_key: &RenderKey) -> CacheEntry {
    CacheEntry {
        kind: PreviewKind::Thumbnail,
        storage: Storage::Cache,
        cache_key: key.to_owned(),
        pipeline_version: DEVELOPED_THUMBNAIL_VERSION,
        origin: PreviewOrigin::Developed,
        width: 0,
        height: 0,
        byte_size: 0,
        source_fingerprint: source_fingerprint.to_owned(),
        edit_revision: Some(render_key.to_string()),
    }
}

/// What a developed thumbnail is rendered from.
#[derive(Clone, Copy)]
pub enum DevelopedSource<'a> {
    /// The RAW file, decoded for this render.
    File(&'a Path),
    /// A source already decoded under the settings' process, e.g. the photo
    /// open in Develop.
    Decoded(&'a MosaicSource),
}

/// Who is waiting for a developed render, which decides its turn for one of
/// [`FILE_RENDERS`] (#291 review).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderPriority {
    /// A tile the user is looking at: the grid's and the filmstrip's
    /// thumbnails, and Survey's tiles. Served before any background render
    /// that waits.
    Interactive,
    /// Work the user is not waiting on: the offline previews' pass. Holds
    /// at most [`BACKGROUND_FILE_RENDERS`] at once.
    Background,
}

/// Renders `settings` at thumbnail size, oriented and framed, as 8-bit sRGB,
/// for a tile on screen ([`RenderPriority::Interactive`]).
pub fn render_developed(
    source: DevelopedSource<'_>,
    settings: &DevelopSettings,
    control: &RenderControl<'_>,
) -> Result<RgbImage, RenderError> {
    render_developed_at(
        source,
        settings,
        THUMBNAIL_LONG_EDGE,
        RenderPriority::Interactive,
        control,
    )
}

/// [`render_developed`] at `long_edge` pixels, from the coarsest binned
/// level that still has a block per output pixel. A render from the file
/// waits for one of [`FILE_RENDERS`] first, in its `priority`'s turn.
pub fn render_developed_at(
    source: DevelopedSource<'_>,
    settings: &DevelopSettings,
    long_edge: u32,
    priority: RenderPriority,
    control: &RenderControl<'_>,
) -> Result<RgbImage, RenderError> {
    let request = RenderRequest {
        long_edge: Some(long_edge),
        ..RenderRequest::for_settings(settings)?
    };
    let rendered = match source {
        DevelopedSource::File(path) => {
            let _permit = FILE_RENDER_PERMITS.acquire(priority, control.cancel)?;
            render_core::render_scaled_with(path, &request, SourceScale::Binned, control)?
        }
        DevelopedSource::Decoded(source) => {
            render_core::render_source(source, &request, SourceScale::Binned, control)?
        }
    };
    let (width, height) = (rendered.dimensions.width(), rendered.dimensions.height());
    Ok(RgbImage::from_raw(width, height, rendered.rgb).expect("a render fills its dimensions"))
}

/// How many developed renders may decode their RAW at once, across the
/// grid's renderer, Survey's tiles and the offline previews' pass: each
/// holds a decoded RAW (a very large scan's reduced read takes up to about
/// a gigabyte, #285) while it renders. Renders from an already decoded
/// source (the photo open in Develop) do not count.
pub const FILE_RENDERS: usize = 2;

/// How many of [`FILE_RENDERS`] background renders
/// ([`RenderPriority::Background`]) may hold at once, so the other is
/// always there for a tile on screen. A background render stuck on a
/// network volume that stopped answering holds its permit until it gives
/// up (#234).
pub const BACKGROUND_FILE_RENDERS: usize = 1;

/// The permits of [`FILE_RENDERS`].
struct FileRenders {
    slots: Mutex<Slots>,
    freed: Condvar,
}

#[derive(Default)]
struct Slots {
    running: usize,
    background: usize,
    /// Interactive renders waiting for a permit: background ones wait
    /// behind them.
    waiting: usize,
}

static FILE_RENDER_PERMITS: FileRenders = FileRenders::new();

/// Held while a render decodes and renders its RAW.
struct FileRenderPermit<'a> {
    renders: &'a FileRenders,
    background: bool,
}

impl FileRenders {
    const fn new() -> Self {
        Self {
            slots: Mutex::new(Slots {
                running: 0,
                background: 0,
                waiting: 0,
            }),
            freed: Condvar::new(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Slots> {
        self.slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Waits for a permit in `priority`'s turn, checking `cancel` meanwhile.
    fn acquire(
        &self,
        priority: RenderPriority,
        cancel: Option<&AtomicBool>,
    ) -> Result<FileRenderPermit<'_>, RenderError> {
        let background = priority == RenderPriority::Background;
        let mut slots = self.lock();
        if !background {
            slots.waiting += 1;
        }
        let acquired = loop {
            if cancel.is_some_and(|cancel| cancel.load(Ordering::Relaxed)) {
                break Err(RenderError::Cancelled);
            }
            let free = slots.running < FILE_RENDERS;
            let turn =
                !background || (slots.background < BACKGROUND_FILE_RENDERS && slots.waiting == 0);
            if free && turn {
                slots.running += 1;
                if background {
                    slots.background += 1;
                }
                break Ok(FileRenderPermit {
                    renders: self,
                    background,
                });
            }
            slots = self
                .freed
                .wait_timeout(slots, Duration::from_millis(25))
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        };
        if !background {
            slots.waiting -= 1;
            // A background render may have waited for this one only.
            self.freed.notify_all();
        }
        acquired
    }
}

impl Drop for FileRenderPermit<'_> {
    fn drop(&mut self) {
        let mut slots = self.renders.lock();
        slots.running -= 1;
        if self.background {
            slots.background -= 1;
        }
        drop(slots);
        self.renders.freed.notify_all();
    }
}

impl ThumbnailStore {
    /// The developed thumbnails' directory in the cache.
    pub fn developed_root(&self) -> PathBuf {
        self.developed_root_in(Storage::Cache)
    }

    /// The developed thumbnails' directory in `storage` (#227, step 3:
    /// those of photos on network and external volumes are moved to the
    /// durable store by the offline previews' background pass).
    pub fn developed_root_in(&self, storage: Storage) -> PathBuf {
        self.thumbnail_root(storage).join("developed")
    }

    /// Where the developed thumbnail `key` is written in the cache.
    pub fn developed_path(&self, key: &str) -> PathBuf {
        sharded(&self.developed_root(), key)
    }

    /// Where the developed thumbnail `key` lives in `storage`.
    pub fn developed_path_in(&self, storage: Storage, key: &str) -> PathBuf {
        sharded(&self.developed_root_in(storage), key)
    }

    /// Where the developed thumbnail `key` is: in the durable store if it
    /// was moved there, otherwise in the cache.
    pub fn find_developed(&self, key: &str) -> PathBuf {
        if self.durable_dir().is_some() {
            let durable = self.developed_path_in(Storage::Durable, key);
            if durable.is_file() {
                return durable;
            }
        }
        self.developed_path(key)
    }

    /// Whether the developed thumbnail `key` is stored, in either place.
    pub fn contains_developed(&self, key: &str) -> bool {
        fs::metadata(self.find_developed(key)).is_ok_and(|metadata| metadata.is_file())
    }

    /// Moves the developed thumbnail `key` between storages; see
    /// [`ThumbnailStore::move_thumbnail`].
    pub fn move_developed(&self, key: &str, from: Storage, to: Storage) -> io::Result<()> {
        move_file(
            &self.developed_path_in(from, key),
            &self.developed_path_in(to, key),
        )
    }

    /// The keys of every developed thumbnail in `storage`, with their size.
    pub fn developed_keys_in(&self, storage: Storage) -> io::Result<Vec<(String, u64)>> {
        let mut files = Vec::new();
        collect_files(&self.developed_root_in(storage), &mut files)?;
        Ok(files
            .into_iter()
            .filter_map(|(path, size, _)| {
                let key = path.file_stem()?.to_str()?.to_owned();
                Some((key, size))
            })
            .collect())
    }

    /// Encodes and stores a developed thumbnail under `key`; returns its
    /// size in bytes.
    pub fn write_developed(&self, key: &str, image: &RgbImage) -> io::Result<u64> {
        let mut encoded = Vec::with_capacity(64 * 1024);
        JpegEncoder::new_with_quality(&mut encoded, JPEG_QUALITY)
            .encode(
                image.as_raw(),
                image.width(),
                image.height(),
                image::ExtendedColorType::Rgb8,
            )
            .map_err(io::Error::other)?;
        write_atomically(&self.developed_path(key), &encoded)?;
        Ok(encoded.len() as u64)
    }

    /// Where the last developed thumbnail of `photo` is recorded: in the
    /// durable store when there is one (a photo whose volume is away may
    /// have nothing else to show), else in the cache.
    pub(crate) fn last_developed_path(&self, photo: &PhotoId) -> PathBuf {
        let name = hex(&Sha256::digest(photo.as_str().as_bytes()));
        let shard = |range: std::ops::Range<usize>| name.get(range).unwrap_or("__").to_owned();
        self.last_developed_root()
            .join(shard(0..2))
            .join(shard(2..4))
            .join(format!("{name}.key"))
    }

    fn last_developed_root(&self) -> PathBuf {
        self.thumbnail_root(Storage::Durable).join("developed-last")
    }

    /// Deletes the records of [`Self::remember_developed`] other than
    /// `keep` (by [`Self::last_developed_path`]) that were written before
    /// `written_before`: those of photos that are gone or no longer need
    /// one. A record written since (a photo indexed meanwhile) is kept.
    /// Returns how many were deleted.
    pub(crate) fn forget_last_developed(
        &self,
        keep: &std::collections::HashSet<PathBuf>,
        written_before: SystemTime,
    ) -> usize {
        let mut records = Vec::new();
        collect_records(&self.last_developed_root(), &mut records);
        records
            .into_iter()
            .filter(|(path, written)| !keep.contains(path) && *written < written_before)
            .filter(|(path, _)| fs::remove_file(path).is_ok())
            .count()
    }

    /// Records `entry`, a developed thumbnail of `photo` just made or read,
    /// as the one it showed last, unless it is already (#291 review): what
    /// [`Self::last_developed`] finds once its settings, its process or
    /// its camera profile give it another key while its original is away.
    pub fn remember_developed(&self, photo: &PhotoId, entry: &CacheEntry) -> io::Result<()> {
        let path = self.last_developed_path(photo);
        let record = format!(
            "{}\n{}\n{}\n",
            entry.cache_key,
            entry.source_fingerprint,
            entry.edit_revision.as_deref().unwrap_or("")
        );
        if fs::read_to_string(&path).is_ok_and(|stored| stored == record) {
            return Ok(());
        }
        write_atomically(&path, record.as_bytes())
    }

    /// The developed thumbnail [`Self::remember_developed`] recorded for
    /// `photo` last, when it is still stored.
    pub fn last_developed(&self, photo: &PhotoId) -> Option<CacheEntry> {
        let record = fs::read_to_string(self.last_developed_path(photo)).ok()?;
        let mut lines = record.lines();
        let key = lines.next().filter(|key| is_key(key))?;
        let fingerprint = lines.next()?;
        let revision = lines.next().filter(|revision| !revision.is_empty());
        if !self.contains_developed(key) {
            return None;
        }
        Some(CacheEntry {
            kind: PreviewKind::Thumbnail,
            storage: Storage::Cache,
            cache_key: key.to_owned(),
            pipeline_version: DEVELOPED_THUMBNAIL_VERSION,
            origin: PreviewOrigin::Developed,
            width: 0,
            height: 0,
            byte_size: 0,
            source_fingerprint: fingerprint.to_owned(),
            edit_revision: revision.map(str::to_owned),
        })
    }

    /// The developed thumbnail `photo` can show: `current`, the one for its
    /// settings now, when it is stored, else the last one made for it
    /// ([`Self::last_developed`]).
    pub fn stored_developed(
        &self,
        photo: &PhotoId,
        current: Option<&CacheEntry>,
    ) -> Option<CacheEntry> {
        match current {
            Some(current) if self.contains_developed(&current.cache_key) => Some(current.clone()),
            _ => self.last_developed(photo),
        }
    }

    /// Deletes the least recently used developed thumbnails until the rest
    /// fit in `budget` bytes. Files that vanish meanwhile are ignored.
    pub fn trim_developed(&self, budget: u64) -> io::Result<Trimmed> {
        let mut files = Vec::new();
        collect_files(&self.developed_root(), &mut files)?;
        let mut kept: u64 = files.iter().map(|file| file.1).sum();
        let mut trimmed = Trimmed {
            removed: 0,
            kept_bytes: kept,
        };
        if kept <= budget {
            return Ok(trimmed);
        }
        files.sort_by_key(|file| file.2);
        for (path, size, _) in files {
            if kept <= budget {
                break;
            }
            if fs::remove_file(&path).is_ok() {
                kept -= size;
                trimmed.removed += 1;
            }
        }
        trimmed.kept_bytes = kept;
        Ok(trimmed)
    }
}

/// What [`ThumbnailStore::trim_developed`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trimmed {
    pub removed: usize,
    pub kept_bytes: u64,
}

/// Whether `key` looks like a cache key: 64 lowercase hex digits.
fn is_key(key: &str) -> bool {
    key.len() == 64
        && key
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Every record of [`ThumbnailStore::remember_developed`] below
/// `directory`, with when it was written.
fn collect_records(directory: &Path, records: &mut Vec<(PathBuf, SystemTime)>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let path = entry.path();
        if metadata.is_dir() {
            collect_records(&path, records);
        } else if path.extension().is_some_and(|extension| extension == "key")
            && let Ok(written) = metadata.modified()
        {
            records.push((path, written));
        }
    }
}

/// Every cached `.jpg` below `directory`: path, size and last use.
fn collect_files(directory: &Path, files: &mut Vec<(PathBuf, u64, SystemTime)>) -> io::Result<()> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries.flatten() {
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let path = entry.path();
        if metadata.is_dir() {
            collect_files(&path, files)?;
        } else if path.extension().is_some_and(|extension| extension == "jpg") {
            let used = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            files.push((path, metadata.len(), used));
        }
    }
    Ok(())
}

/// Marks a developed thumbnail as just used, for the trim's LRU order.
pub(crate) fn touch(path: &Path) {
    if let Ok(file) = fs::File::options().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use develop_settings::{CropRect, ProcessVersion, SectionSwitch};

    #[test]
    fn only_edits_beyond_the_framing_are_developed() {
        let mut settings = DevelopSettings::default();
        assert!(!shows_develop_edits(&settings));
        settings.adjustments.geometry.crop = Some(CropRect::new(0.1, 0.1, 0.5, 0.5));
        settings.adjustments.geometry.perspective_vertical = -30.0;
        assert!(!shows_develop_edits(&settings), "framing alone");
        settings.adjustments.light.exposure_ev = 0.5;
        assert!(shows_develop_edits(&settings));
        settings
            .adjustments
            .set_section_enabled(SectionSwitch::Light, false);
        assert!(
            !shows_develop_edits(&settings),
            "a bypassed adjustment keeps the same thumbnail path as its default"
        );
        let mut colour = DevelopSettings::default();
        colour.adjustments.color.saturation = -100.0;
        assert!(shows_develop_edits(&colour));
        let older = DevelopSettings {
            process_version: ProcessVersion::ALL[0],
            ..DevelopSettings::default()
        };
        assert!(!shows_develop_edits(&older), "an older process alone");
    }

    #[test]
    fn a_sharpen_only_edit_is_developed_and_shows() {
        require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
        let mut sharpened = DevelopSettings::default();
        sharpened.adjustments.detail.sharpen_amount = 100.0;
        assert!(shows_develop_edits(&sharpened), "Detail is a develop edit");
        let photo = PhotoId::from_catalog("a");
        assert_ne!(
            developed_key(&photo, "fp", &sharpened.render_key()),
            developed_key(&photo, "fp", &DevelopSettings::default().render_key()),
            "Detail is in the render key"
        );
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef");
        let control = RenderControl::default();
        let render = |settings| {
            render_developed(DevelopedSource::File(&path), settings, &control).expect("renders")
        };
        let (plain, sharp) = (render(&DevelopSettings::default()), render(&sharpened));
        let changed = plain
            .as_raw()
            .iter()
            .zip(sharp.as_raw())
            .filter(|(a, b)| a != b)
            .count();
        assert!(changed > 0, "the thumbnail shows the sharpening");
    }

    #[test]
    fn a_texture_or_clarity_edit_is_developed_and_shows() {
        require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
        let photo = PhotoId::from_catalog("a");
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef");
        let control = RenderControl::default();
        let render = |settings: &DevelopSettings| {
            render_developed(DevelopedSource::File(&path), settings, &control).expect("renders")
        };
        let plain = render(&DevelopSettings::default());
        let mut texture = DevelopSettings::default();
        texture.adjustments.detail.texture = 60.0;
        let mut clarity = DevelopSettings::default();
        clarity.adjustments.detail.clarity = 60.0;
        for (what, settings) in [("Texture", &texture), ("Clarity", &clarity)] {
            assert!(shows_develop_edits(settings), "{what} is a develop edit");
            assert_ne!(
                developed_key(&photo, "fp", &settings.render_key()),
                developed_key(&photo, "fp", &DevelopSettings::default().render_key()),
                "{what} is in the render key"
            );
            let edited = render(settings);
            let changed = plain
                .as_raw()
                .iter()
                .zip(edited.as_raw())
                .filter(|(a, b)| a != b)
                .count();
            assert!(changed > 0, "the thumbnail shows {what}");
        }
        assert_ne!(
            developed_key(&photo, "fp", &texture.render_key()),
            developed_key(&photo, "fp", &clarity.render_key())
        );
    }

    #[test]
    fn a_black_white_only_edit_is_developed_grey() {
        require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
        let mut grey = DevelopSettings::default();
        grey.adjustments.black_white = develop_settings::BlackWhiteAdjustments::with_filter(
            develop_settings::BlackWhiteFilter::Red,
        );
        assert!(
            shows_develop_edits(&grey),
            "Black & White is a develop edit"
        );
        let photo = PhotoId::from_catalog("a");
        let key = developed_key(&photo, "fp", &grey.render_key());
        assert_ne!(
            key,
            developed_key(&photo, "fp", &DevelopSettings::default().render_key())
        );
        let mut other = grey.clone();
        other.adjustments.black_white.red = 0.0;
        assert_ne!(
            key,
            developed_key(&photo, "fp", &other.render_key()),
            "the mix is keyed"
        );
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef");
        let thumbnail = render_developed(
            DevelopedSource::File(&path),
            &grey,
            &RenderControl::default(),
        )
        .expect("renders");
        assert!(
            thumbnail
                .pixels()
                .all(|pixel| pixel[0] == pixel[1] && pixel[1] == pixel[2]),
            "the thumbnail is black and white"
        );
    }

    /// A camera profile (#254) installed after a developed thumbnail was
    /// cached makes a new key: the cached one is never shown for it.
    #[test]
    fn a_profile_installed_after_the_thumbnail_was_cached_changes_its_key() {
        let base = std::env::temp_dir().join(format!("lysarkiv254-index-{}", std::process::id()));
        std::fs::remove_dir_all(&base).ok();
        let profiles = base.join("profiles");
        std::fs::create_dir_all(&profiles).expect("profiles folder");
        camera_profiles::set_dirs(vec![profiles.clone()]);
        let photo = PhotoId::from_catalog("a");
        let mut settings = DevelopSettings::default();
        settings.adjustments.profile =
            develop_settings::ProfileAdjustments::named("Lysarkiv Synthetic");
        let metadata = PhotoMetadata {
            make: Some("Lysarkiv".into()),
            model: Some("Index Camera".into()),
            ..PhotoMetadata::default()
        };
        let camera = photo_camera(Some(&metadata));
        assert_eq!(camera.as_deref(), Some("Lysarkiv Index Camera"));
        let missing = settings.resolved_render_key_for(camera.as_deref());
        assert_eq!(
            settings.settled_render_key_for(camera.as_deref()),
            Some(missing)
        );
        let store = ThumbnailStore::new(&base.join("cache"));
        let cached = developed_key(&photo, "fp", &missing);
        store
            .write_developed(&cached, &RgbImage::new(4, 4))
            .expect("cached");
        assert!(store.contains_developed(&cached));

        let parts =
            camera_profiles::synthetic_parts("Lysarkiv Synthetic", "Lysarkiv Index Camera", 1.0);
        std::fs::write(
            profiles.join("synthetic.dcp"),
            camera_profiles::write(&parts),
        )
        .expect("profile");
        camera_profiles::refresh();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let installed = loop {
            if let Some(key) = settings.settled_render_key_for(camera.as_deref())
                && key != missing
            {
                break key;
            }
            assert!(std::time::Instant::now() < deadline, "never resolved");
            camera_profiles::refresh();
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert_eq!(
            settings.resolved_render_key_for(camera.as_deref()),
            installed
        );
        let key = developed_key(&photo, "fp", &installed);
        assert_ne!(key, cached);
        assert!(!store.contains_developed(&key), "rendered again");
        assert_eq!(
            developed_entry(&key, "fp", &installed).edit_revision,
            Some(installed.to_string())
        );
        // Without the photo's camera the profile is not resolved at all.
        assert_eq!(
            settings.resolved_render_key_for(None),
            settings.render_key()
        );
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn keys_follow_the_photo_file_settings_and_process() {
        let photo = PhotoId::from_catalog("a");
        let mut settings = DevelopSettings::default();
        settings.adjustments.light.exposure_ev = 1.0;
        let key = developed_key(&photo, "fp", &settings.render_key());
        assert_eq!(
            key,
            developed_key(&photo, "fp", &settings.clone().render_key())
        );
        assert_ne!(
            key,
            developed_key(&PhotoId::from_catalog("b"), "fp", &settings.render_key())
        );
        assert_ne!(key, developed_key(&photo, "fp2", &settings.render_key()));
        let mut other = settings.clone();
        other.adjustments.light.exposure_ev = 1.5;
        assert_ne!(key, developed_key(&photo, "fp", &other.render_key()));
        let mut framed = settings.clone();
        framed.adjustments.geometry.quarter_turns = 1;
        assert_ne!(key, developed_key(&photo, "fp", &framed.render_key()));
        let older = DevelopSettings {
            process_version: ProcessVersion::ALL[0],
            ..settings.clone()
        };
        assert_ne!(key, developed_key(&photo, "fp", &older.render_key()));
        assert_ne!(
            key,
            ThumbnailStore::key(&photo, "fp"),
            "apart from embedded"
        );
        assert_eq!(
            key,
            developed_key_at(&photo, "fp", &settings.render_key(), THUMBNAIL_LONG_EDGE)
        );
        assert_ne!(
            key,
            developed_key_at(&photo, "fp", &settings.render_key(), 1024),
            "each size has its own key"
        );
        let store = ThumbnailStore::new(Path::new("/cache"));
        assert!(
            store
                .developed_path(&key)
                .starts_with(Path::new("/cache/thumbnails/developed").join(&key[0..2]))
        );
    }

    #[test]
    fn develops_decoded_open_photo_like_the_file() {
        require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef");
        let mut settings = DevelopSettings::default();
        settings.adjustments.light.exposure_ev = 0.7;
        settings.adjustments.color.saturation = -100.0;
        let control = RenderControl::default();
        let file = render_developed(DevelopedSource::File(&path), &settings, &control)
            .expect("from the file");
        assert_eq!(file.width().max(file.height()), THUMBNAIL_LONG_EDGE);
        let decode = |process| {
            let camera = raw_loader::RawDecoder.decode(&path).expect("decode");
            MosaicSource::for_process(camera, process).expect("mosaic")
        };
        let process = settings.to_edit_parameters().expect("edits").process;
        let open = decode(process);
        let decoded = render_developed(DevelopedSource::Decoded(&open), &settings, &control)
            .expect("from the decode");
        assert_eq!(decoded, file, "the same pixels with no second decode");
        let older = decode(ProcessVersion::V1);
        assert!(matches!(
            render_developed(DevelopedSource::Decoded(&older), &settings, &control),
            Err(RenderError::SourceProcess)
        ));
    }

    #[test]
    fn the_trim_keeps_the_most_recently_used_within_the_budget() {
        let workspace =
            std::env::temp_dir().join(format!("library-index-trim-{}", std::process::id()));
        let store = ThumbnailStore::new(&workspace);
        let image = RgbImage::from_pixel(64, 48, image::Rgb([200, 120, 40]));
        let keys: Vec<String> = (0..6)
            .map(|index| format!("{index:02}").repeat(32))
            .collect();
        let mut size = 0;
        for (age, key) in keys.iter().enumerate() {
            size = store.write_developed(key, &image).unwrap();
            let file = fs::File::options()
                .write(true)
                .open(store.developed_path(key))
                .unwrap();
            let when = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000 + age as u64);
            file.set_modified(when).unwrap();
        }
        // The oldest file was read since.
        touch(&store.developed_path(&keys[0]));
        let trimmed = store.trim_developed(size * 3).unwrap();
        assert_eq!(trimmed.removed, 3);
        assert!(trimmed.kept_bytes <= size * 3);
        let kept: Vec<bool> = keys
            .iter()
            .map(|key| store.contains_developed(key))
            .collect();
        assert_eq!(kept, [true, false, false, false, true, true]);
        assert_eq!(store.trim_developed(size * 3).unwrap().removed, 0);
        let _ = fs::remove_dir_all(&workspace);
    }

    #[test]
    fn the_last_developed_thumbnail_is_found_without_its_key() {
        let workspace =
            std::env::temp_dir().join(format!("lysarkiv291-last-developed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&workspace);
        let store =
            ThumbnailStore::new(&workspace.join("cache")).with_durable(&workspace.join("store"));
        let photo = PhotoId::from_catalog("photo-1");
        let render_key = DevelopSettings::default().render_key();
        let old = developed_entry(&developed_key(&photo, "fp", &render_key), "fp", &render_key);
        assert_eq!(store.last_developed(&photo), None);
        store.remember_developed(&photo, &old).unwrap();
        assert_eq!(store.last_developed(&photo), None, "not stored");
        store
            .write_developed(&old.cache_key, &RgbImage::new(4, 3))
            .unwrap();
        assert_eq!(store.last_developed(&photo), Some(old.clone()));
        let other = PhotoId::from_catalog("photo-2");
        assert_eq!(store.last_developed(&other), None);

        // A new look, not made yet: the last one stands in.
        let mut edited = DevelopSettings::default();
        edited.adjustments.light.exposure_ev = 1.0;
        let new_key = edited.render_key();
        let new = developed_entry(&developed_key(&photo, "fp", &new_key), "fp", &new_key);
        assert_eq!(
            store.stored_developed(&photo, Some(&new)),
            Some(old.clone())
        );
        assert_eq!(store.stored_developed(&photo, None), Some(old.clone()));
        store
            .write_developed(&new.cache_key, &RgbImage::new(4, 3))
            .unwrap();
        assert_eq!(
            store.stored_developed(&photo, Some(&new)),
            Some(new.clone())
        );
        store.remember_developed(&photo, &new).unwrap();
        assert_eq!(store.last_developed(&photo), Some(new));
        assert!(
            store
                .thumbnail_root(Storage::Durable)
                .join("developed-last")
                .is_dir(),
            "recorded in the durable store"
        );

        // Records of photos no longer kept go; one written since stays.
        store
            .remember_developed(&other, &new_entry_for(&other))
            .unwrap();
        let kept: std::collections::HashSet<PathBuf> = [store.last_developed_path(&photo)].into();
        let before = SystemTime::now() + Duration::from_secs(1);
        assert_eq!(
            store.forget_last_developed(&kept, SystemTime::UNIX_EPOCH),
            0
        );
        assert_eq!(store.forget_last_developed(&kept, before), 1);
        assert!(!store.last_developed_path(&other).exists());
        assert!(store.last_developed(&photo).is_some());
        let _ = fs::remove_dir_all(&workspace);

        fn new_entry_for(photo: &PhotoId) -> CacheEntry {
            let render_key = DevelopSettings::default().render_key();
            developed_entry(&developed_key(photo, "fp", &render_key), "fp", &render_key)
        }
    }

    #[test]
    fn at_most_two_renders_decode_a_file_at_once() {
        use RenderPriority::Interactive;
        let renders = FileRenders::new();
        let first = renders.acquire(Interactive, None).unwrap();
        let second = renders.acquire(Interactive, None).unwrap();
        let cancel = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let third = scope.spawn(|| renders.acquire(Interactive, Some(&cancel)).is_ok());
            std::thread::sleep(Duration::from_millis(100));
            assert!(!third.is_finished(), "waits for a permit");
            cancel.store(true, Ordering::Relaxed);
            assert!(!third.join().unwrap(), "cancelled while waiting");
        });
        std::thread::scope(|scope| {
            let third = scope.spawn(|| renders.acquire(Interactive, None).is_ok());
            std::thread::sleep(Duration::from_millis(50));
            drop(first);
            assert!(third.join().unwrap(), "a freed permit is taken");
        });
        drop(second);
        assert_eq!(renders.lock().running, 0);
    }

    #[test]
    fn background_renders_leave_a_permit_for_the_tiles_on_screen() {
        use RenderPriority::{Background, Interactive};
        let renders = FileRenders::new();
        let offline = renders.acquire(Background, None).unwrap();
        let cancel = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| renders.acquire(Background, Some(&cancel)).is_ok());
            std::thread::sleep(Duration::from_millis(100));
            assert!(!waiting.is_finished(), "at most one background render");
            let tile = renders
                .acquire(Interactive, None)
                .expect("the other is free");
            cancel.store(true, Ordering::Relaxed);
            assert!(!waiting.join().unwrap());
            drop(tile);
        });
        drop(offline);

        // Both permits busy, a tile and a background render waiting: the
        // tile is served first, the background one only after it. Each step
        // waits for the state it needs rather than for time to pass.
        let until = |what: &str, done: &dyn Fn() -> bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(30);
            while !done() {
                assert!(std::time::Instant::now() < deadline, "never {what}");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let first = renders.acquire(Interactive, None).unwrap();
        let second = renders.acquire(Interactive, None).unwrap();
        let order = Mutex::new(Vec::new());
        let release = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let (order, renders, release) = (&order, &renders, &release);
            scope.spawn(move || {
                let permit = renders.acquire(Background, None).unwrap();
                order.lock().unwrap().push("background");
                drop(permit);
            });
            scope.spawn(move || {
                let permit = renders.acquire(Interactive, None).unwrap();
                order.lock().unwrap().push("tile");
                while !release.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                drop(permit);
            });
            until("waiting", &|| renders.lock().waiting == 1);
            drop(first);
            until("served", &|| !order.lock().unwrap().is_empty());
            assert_eq!(*order.lock().unwrap(), ["tile"], "the tile goes first");
            // The background render waits for a permit, not for time.
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(*order.lock().unwrap(), ["tile"], "both permits held");
            drop(second);
            until("served", &|| order.lock().unwrap().len() == 2);
            release.store(true, Ordering::Relaxed);
        });
        assert_eq!(*order.lock().unwrap(), ["tile", "background"]);
        assert_eq!(renders.lock().running, 0);
    }
}
