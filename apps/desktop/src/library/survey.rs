//! Survey (#132): the selected photos side by side, N-up, for culling a
//! burst. A Library view like the grid (the header is its only panel): N
//! starts it from the grid's selection, the arrows move the active photo,
//! the culling keys cull it, `/` (Backspace, Delete, or a tile's ×) takes a
//! photo out of the survey while it stays selected in the grid, D opens the
//! active photo in Develop, and G, Esc or N go back to the grid with the
//! active photo current. One selected photo surveys 1-up; removing the
//! last photo returns to the grid.
//!
//! - **Layout.** [`arrange`] tries every column count and keeps the grid
//!   whose cells give the photos, fitted at their aspect ratios, the most
//!   area; an incomplete last row is centred. Fit only: no zoom or pan.
//! - **Pixels.** No Develop views, tile caches or GPU planes per photo:
//!   each tile shows the grid thumbnail at once, then a preview sized to
//!   its physical long edge, rounded up to one of [`PREVIEW_BUCKETS`], made
//!   off the UI thread by a [`SurveyLoader`]. An unedited (or
//!   geometry-only) photo's preview is its embedded camera JPEG, framed as
//!   in Develop's stand-in (#87), unless that is missing or smaller than
//!   the tile; otherwise (and for an edited photo) it is a render of the
//!   stored (or default) settings through render-core (#108's path at the
//!   tile's size), kept in the developed thumbnail cache under its own key
//!   so the cache's trim bounds and evicts it. Decoded previews live in [`Previews`], a
//!   byte-bounded LRU cleared when the survey ends.

use std::collections::{HashMap, HashSet, VecDeque};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use catalog_sqlite::{IndexState, LibraryPhoto, PhotoId};
use develop_settings::{DevelopSettings, RenderKey};
use image_domain::Geometry;
use library_index::{
    DEVELOPED_BUDGET_BYTES, DevelopedSource, RenderPriority, ThumbnailStore, developed_entry,
    developed_key_at, developed_look, photo_camera, photo_develops_without_preview,
    render_developed_at,
};
use preview_service::standin::{STANDIN_LONG_EDGE, StandinResult, StandinStore, load_standin_from};
use render_core::{RenderControl, RenderError};
use serde_json::{Value, json};
use slint::{ComponentHandle, Rgba8Pixel, SharedPixelBuffer, VecModel};

use super::culling::{CullCommand, flag_value, label_value};
use super::offline_view::OfflineShows;
use super::thumbnails::Notify;
use super::{Culled, LibraryController, publish_slots};
use crate::{AppWindow, SurveyState, SurveyTile};

/// The most photos a survey shows; a larger selection surveys its first
/// ones (at 1440×900 a tile of 24 is still about a grid cell).
pub const MAX_PHOTOS: usize = 24;
/// The long edges (physical pixels) previews are made at: a tile's long
/// edge rounded up, so a small resize reuses them.
pub const PREVIEW_BUCKETS: [u32; 6] = [512, 768, 1024, 1536, 2048, 3072];
/// Decoded previews kept at most; 12 tiles at 1440×900 on a Retina screen
/// take about 40 MiB.
const PREVIEW_BUDGET_BYTES: usize = 160 * 1024 * 1024;
/// Loader threads; each renders with one strip worker.
const LOADER_THREADS: usize = 2;

/// A rectangle in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    fn center(&self) -> (f32, f32) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }
}

/// Where the survey's tiles go.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Arrangement {
    pub columns: usize,
    pub rows: usize,
    /// Each photo's cell, in the stage.
    pub cells: Vec<Rect>,
    /// Each photo fitted in its cell, in the stage.
    pub images: Vec<Rect>,
}

/// `aspect` (width / height) fitted in `width` × `height`.
fn fit(aspect: f32, width: f32, height: f32) -> (f32, f32) {
    let aspect = if aspect.is_finite() && aspect > 0.0 {
        aspect
    } else {
        1.5
    };
    if width / height > aspect {
        (height * aspect, height)
    } else {
        (width, width / aspect)
    }
}

/// Tiles photos of `aspects` (width / height) in a `width` × `height`
/// stage with `gap` between cells and around them: the column count
/// whose equal cells show the most photo area (ties go to fewer columns).
pub fn arrange(aspects: &[f32], width: f32, height: f32, gap: f32) -> Arrangement {
    let count = aspects.len();
    if count == 0 || width <= 0.0 || height <= 0.0 {
        return Arrangement::default();
    }
    let cell_size = |columns: usize, rows: usize| {
        (
            (width - gap * (columns + 1) as f32) / columns as f32,
            (height - gap * (rows + 1) as f32) / rows as f32,
        )
    };
    let mut best: Option<(usize, usize, f32)> = None;
    for columns in 1..=count {
        let rows = count.div_ceil(columns);
        let (cell_width, cell_height) = cell_size(columns, rows);
        if cell_width <= 0.0 || cell_height <= 0.0 {
            continue;
        }
        let area: f32 = aspects
            .iter()
            .map(|&aspect| {
                let (w, h) = fit(aspect, cell_width, cell_height);
                w * h
            })
            .sum();
        if best.is_none_or(|(_, _, best_area)| area > best_area * 1.0001) {
            best = Some((columns, rows, area));
        }
    }
    let Some((columns, rows, _)) = best else {
        return Arrangement::default();
    };
    let (cell_width, cell_height) = cell_size(columns, rows);
    let mut arrangement = Arrangement {
        columns,
        rows,
        ..Arrangement::default()
    };
    for (index, &aspect) in aspects.iter().enumerate() {
        let (row, column) = (index / columns, index % columns);
        let in_row = (count - row * columns).min(columns);
        let indent = (columns - in_row) as f32 * (cell_width + gap) / 2.0;
        let cell = Rect {
            x: gap + indent + column as f32 * (cell_width + gap),
            y: gap + row as f32 * (cell_height + gap),
            width: cell_width,
            height: cell_height,
        };
        let (image_width, image_height) = fit(aspect, cell_width, cell_height);
        arrangement.images.push(Rect {
            x: cell.x + (cell_width - image_width) / 2.0,
            y: cell.y + (cell_height - image_height) / 2.0,
            width: image_width,
            height: image_height,
        });
        arrangement.cells.push(cell);
    }
    arrangement
}

/// The preview size for a tile `long_edge` physical pixels long.
pub fn bucket_for(long_edge: f32) -> u32 {
    PREVIEW_BUCKETS
        .into_iter()
        .find(|&bucket| bucket as f32 >= long_edge)
        .unwrap_or(PREVIEW_BUCKETS[PREVIEW_BUCKETS.len() - 1])
}

/// The embedded preview's requested long edge for `bucket`: twice it, as
/// the stand-in loader shrinks by whole factors and must not land below
/// the tile.
fn standin_edge(bucket: u32) -> u32 {
    (bucket * 2).min(STANDIN_LONG_EDGE * 2)
}

/// Where the active photo moves (the arrows, Home and End).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SurveyMove {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
}

impl SurveyMove {
    pub const NAMES: [&'static str; 6] = ["left", "right", "up", "down", "home", "end"];

    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "left" => Self::Left,
            "right" => Self::Right,
            "up" => Self::Up,
            "down" => Self::Down,
            "home" => Self::Home,
            "end" => Self::End,
            _ => return None,
        })
    }
}

/// The index `to` moves the active photo to in `arrangement`: Left and
/// Right go through the photos in order, Up and Down to the nearest photo
/// in the row above or below (an incomplete row is centred).
fn moved(arrangement: &Arrangement, active: usize, to: SurveyMove) -> usize {
    let count = arrangement.cells.len();
    if count == 0 {
        return 0;
    }
    let columns = arrangement.columns.max(1);
    match to {
        SurveyMove::Left => active.saturating_sub(1),
        SurveyMove::Right => (active + 1).min(count - 1),
        SurveyMove::Home => 0,
        SurveyMove::End => count - 1,
        SurveyMove::Up | SurveyMove::Down => {
            let row = active / columns;
            let target = match to {
                SurveyMove::Up if row > 0 => row - 1,
                SurveyMove::Down if (row + 1) * columns < count => row + 1,
                _ => return active,
            };
            let x = arrangement.cells[active].center().0;
            (target * columns..((target + 1) * columns).min(count))
                .min_by(|&a, &b| {
                    let distance = |index: usize| (arrangement.cells[index].center().0 - x).abs();
                    distance(a).total_cmp(&distance(b))
                })
                .unwrap_or(active)
        }
    }
}

/// How a photo's preview is made: what it looks like now.
#[derive(Clone, Debug, PartialEq)]
enum Source {
    /// The embedded camera preview, framed by the committed geometry; a
    /// render of `settings` (the stored ones, or the defaults) where the
    /// camera's preview is missing or smaller than the tile.
    Embedded {
        geometry: Geometry,
        settings: DevelopSettings,
        fingerprint: Option<String>,
    },
    /// A render of the stored settings (#108).
    Developed {
        settings: DevelopSettings,
        fingerprint: String,
    },
}

/// One photo's preview at one size.
#[derive(Clone, Debug)]
struct Job {
    photo: PhotoId,
    /// What the photo looks like ([`look_key`]).
    look: String,
    bucket: u32,
    /// The tile's long edge in physical pixels: an embedded preview
    /// smaller than this is not sharp enough.
    need: u32,
    path: PathBuf,
    source: Source,
    /// The photo's camera as camera profiles name it (#254).
    camera: Option<String>,
}

impl Job {
    fn new(photo: &LibraryPhoto, look: String, bucket: u32, need: u32, source: Source) -> Self {
        Self {
            photo: photo.id.clone(),
            look,
            bucket,
            need,
            path: photo.path.clone(),
            source,
            camera: photo_camera(photo.metadata.as_ref()),
        }
    }

    /// `settings`' render key with the camera profile resolved for the
    /// photo's camera (#254), as the disk cache keys it. Waits for the
    /// resolution: the worker's.
    fn disk_render_key(&self, settings: &DevelopSettings) -> RenderKey {
        settings.resolved_render_key_for(self.camera.as_deref())
    }

    fn same(&self, other: &Self) -> bool {
        self.photo == other.photo && self.look == other.look && self.bucket == other.bucket
    }
}

/// A finished job.
struct Made {
    photo: PhotoId,
    look: String,
    bucket: u32,
    /// The tile's long edge it was made for.
    need: u32,
    pixels: Result<SharedPixelBuffer<Rgba8Pixel>, String>,
    took: Duration,
}

#[derive(Default)]
struct Queue {
    pending: VecDeque<Job>,
    in_flight: Vec<(Job, Arc<AtomicBool>)>,
    writes: usize,
    closed: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    ready: Condvar,
    /// Results sent and not yet taken, so the loader is not idle while
    /// the UI has a preview still to show.
    unread: AtomicUsize,
}

/// Makes survey previews on [`LOADER_THREADS`] threads, the active photo
/// first. Each [`SurveyLoader::request`] replaces the queue and cancels
/// renders no longer wanted (a removed photo, a resized tile).
pub struct SurveyLoader {
    shared: Arc<Shared>,
    results: Receiver<Made>,
    threads: Vec<JoinHandle<()>>,
}

impl SurveyLoader {
    fn new(
        store: Option<ThumbnailStore>,
        standins: Option<Arc<dyn StandinStore>>,
        notify: Option<Notify>,
    ) -> Self {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue::default()),
            ready: Condvar::new(),
            unread: AtomicUsize::new(0),
        });
        let (sender, results) = mpsc::channel();
        let threads = (0..LOADER_THREADS)
            .map(|worker| {
                let shared = Arc::clone(&shared);
                let sender = sender.clone();
                let store = store.clone();
                let standins = standins.clone();
                let notify = notify.clone();
                thread::Builder::new()
                    .name(format!("library-survey-{worker}"))
                    .spawn(move || {
                        work(
                            &shared,
                            (store.as_ref(), standins.as_deref()),
                            &sender,
                            notify.as_deref(),
                        );
                    })
                    .expect("spawn survey loader")
            })
            .collect();
        Self {
            shared,
            results,
            threads,
        }
    }

    /// Makes `jobs` (most important first) and nothing else.
    fn request(&self, jobs: Vec<Job>) {
        let mut queue = self.queue();
        for (job, cancel) in &queue.in_flight {
            if !jobs.iter().any(|wanted| wanted.same(job)) {
                cancel.store(true, Ordering::Relaxed);
            }
        }
        let in_flight: Vec<Job> = queue.in_flight.iter().map(|(job, _)| job.clone()).collect();
        queue.pending = jobs
            .into_iter()
            .filter(|job| !in_flight.iter().any(|flight| flight.same(job)))
            .collect();
        let wake = !queue.pending.is_empty();
        drop(queue);
        if wake {
            self.shared.ready.notify_all();
        }
    }

    fn try_result(&self) -> Option<Made> {
        let made = self.results.try_recv().ok()?;
        self.shared.unread.fetch_sub(1, Ordering::AcqRel);
        Some(made)
    }

    fn is_idle(&self) -> bool {
        let queue = self.queue();
        queue.pending.is_empty()
            && queue.in_flight.is_empty()
            && self.shared.unread.load(Ordering::Acquire) == 0
    }

    fn queue(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.shared.queue.lock().expect("survey queue")
    }
}

impl SurveyLoader {
    /// Closes the queue, cancels the renders and hands the threads over
    /// without waiting (#234), as [`super::developed::DevelopedRenderer`]
    /// does: the only write, the cached preview, is atomic and refused once
    /// the app is quitting.
    fn stop_threads(&mut self) -> Vec<JoinHandle<()>> {
        {
            let mut queue = self.queue();
            queue.closed = true;
            queue.pending.clear();
            for (_, cancel) in &queue.in_flight {
                cancel.store(true, Ordering::Relaxed);
            }
        }
        self.shared.ready.notify_all();
        std::mem::take(&mut self.threads)
    }
}

impl Drop for SurveyLoader {
    /// Returns at once; see [`Self::stop_threads`].
    fn drop(&mut self) {
        self.stop_threads();
    }
}

fn work(
    shared: &Shared,
    stores: Stores<'_>,
    sender: &Sender<Made>,
    notify: Option<&(dyn Fn() + Send + Sync)>,
) {
    super::developed::on_screen_priority();
    loop {
        let (job, cancel) = {
            let mut queue = shared.queue.lock().expect("survey queue");
            loop {
                if queue.closed {
                    return;
                }
                if let Some(job) = queue.pending.pop_front() {
                    let cancel = Arc::new(AtomicBool::new(false));
                    queue.in_flight.push((job.clone(), Arc::clone(&cancel)));
                    break (job, cancel);
                }
                queue = shared.ready.wait(queue).expect("survey queue");
            }
        };
        let started = Instant::now();
        let outcome = make(stores, &job, &cancel);
        let trim = {
            let mut queue = shared.queue.lock().expect("survey queue");
            queue.in_flight.retain(|(flight, _)| !flight.same(&job));
            if matches!(outcome, Some((_, true))) {
                queue.writes += 1;
            }
            let trim = queue.writes > 0 && queue.pending.is_empty() && queue.in_flight.is_empty();
            if trim {
                queue.writes = 0;
            }
            trim
        };
        if trim
            && let Some(store) = stores.0
            && let Err(error) = store.trim_developed(DEVELOPED_BUDGET_BYTES)
        {
            eprintln!("library: could not trim developed previews: {error}");
        }
        let Some((pixels, _)) = outcome else {
            continue;
        };
        let made = Made {
            photo: job.photo,
            look: job.look,
            bucket: job.bucket,
            need: job.need,
            pixels,
            took: started.elapsed(),
        };
        shared.unread.fetch_add(1, Ordering::AcqRel);
        if sender.send(made).is_err() {
            return;
        }
        if let Some(notify) = notify {
            notify();
        }
    }
}

type Outcome = Option<(Result<SharedPixelBuffer<Rgba8Pixel>, String>, bool)>;

/// The developed thumbnails and the offline previews (#227, step 3).
type Stores<'a> = (Option<&'a ThumbnailStore>, Option<&'a dyn StandinStore>);

/// Makes `job`'s preview, and whether a new developed file was written;
/// `None` when it was cancelled. A photo whose original is offline shows
/// its offline preview.
fn make((store, standins): Stores<'_>, job: &Job, cancel: &AtomicBool) -> Outcome {
    let outcome = match &job.source {
        Source::Embedded {
            geometry,
            settings,
            fingerprint,
        } => match load_standin_from(standins, &job.path, *geometry, standin_edge(job.bucket)) {
            StandinResult::Ready(standin) if standin.width.max(standin.height) >= job.need => {
                Some((
                    Ok(SharedPixelBuffer::clone_from_slice(
                        &standin.rgba8,
                        standin.width,
                        standin.height,
                    )),
                    false,
                ))
            }
            _ => render(store, job, settings, fingerprint.as_deref(), cancel),
        },
        Source::Developed {
            settings,
            fingerprint,
        } => render(store, job, settings, Some(fingerprint), cancel),
    };
    match outcome {
        Some((Err(error), _)) => {
            let geometry = match &job.source {
                Source::Embedded { geometry, .. } => *geometry,
                Source::Developed { settings, .. } => settings.adjustments.for_render().geometry,
            };
            match load_standin_from(standins, &job.path, geometry, standin_edge(job.bucket)) {
                StandinResult::Ready(standin) => Some((
                    Ok(SharedPixelBuffer::clone_from_slice(
                        &standin.rgba8,
                        standin.width,
                        standin.height,
                    )),
                    false,
                )),
                StandinResult::Unavailable { .. } => Some((Err(error), false)),
            }
        }
        outcome => outcome,
    }
}

/// Survey's tiles are what the user is looking at, so their renders from
/// the file take their turn as tiles on screen do (#291 review), not as
/// background work.
const SURVEY_RENDER_PRIORITY: RenderPriority = RenderPriority::Interactive;
/// Renders `settings` at `job`'s size through #108's path, read from and
/// written to the developed thumbnail cache when the file has a
/// fingerprint.
fn render(
    store: Option<&ThumbnailStore>,
    job: &Job,
    settings: &DevelopSettings,
    fingerprint: Option<&str>,
    cancel: &AtomicBool,
) -> Outcome {
    // On this worker the camera profile is resolved for good (#254), so
    // the disk key names the profile file it renders with.
    let render_key = job.disk_render_key(settings);
    let cache = store.zip(fingerprint).map(|(store, fingerprint)| {
        let key = developed_key_at(&job.photo, fingerprint, &render_key, job.bucket);
        (store, key, fingerprint)
    });
    if let Some((store, key, fingerprint)) = &cache
        && store.contains_developed(key)
        && let Ok(pixels) = store.load(&developed_entry(key, fingerprint, &render_key))
    {
        let buffer =
            SharedPixelBuffer::clone_from_slice(&pixels.rgba8, pixels.width, pixels.height);
        return Some((Ok(buffer), false));
    }
    let control = RenderControl {
        workers: NonZeroUsize::new(1),
        cancel: Some(cancel),
        worker_start: Some(super::developed::on_screen_priority),
        progress: None,
    };
    let source = DevelopedSource::File(&job.path);
    let image = match render_developed_at(
        source,
        settings,
        job.bucket,
        SURVEY_RENDER_PRIORITY,
        &control,
    ) {
        Ok(image) => image,
        Err(RenderError::Cancelled) => return None,
        Err(error) => return Some((Err(error.to_string()), false)),
    };
    // Not kept when the profile changed while rendering.
    let still_keyed = job.disk_render_key(settings) == render_key;
    let written = still_keyed
        && cache.is_some_and(|(store, key, _)| store.write_developed(&key, &image).is_ok());
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(image.width(), image.height());
    for (pixel, rgb) in buffer.make_mut_slice().iter_mut().zip(image.pixels()) {
        *pixel = Rgba8Pixel::new(rgb[0], rgb[1], rgb[2], 255);
    }
    Some((Ok(buffer), written))
}

/// A decoded preview.
struct Preview {
    look: String,
    bucket: u32,
    /// The tile's long edge it was made for: an embedded stand-in only
    /// serves tiles up to its own size.
    need: u32,
    size: (u32, u32),
    image: slint::Image,
    bytes: usize,
    used: u64,
}

/// Survey's decoded previews, bounded in bytes: the least recently shown
/// go first, never one a tile shows now.
#[derive(Default)]
struct Previews {
    entries: HashMap<PhotoId, Vec<Preview>>,
    bytes: usize,
    tick: u64,
}

impl Previews {
    /// The best preview of `photo` for `look` at `bucket`: that one, else
    /// the largest of the same look, else its last look (while the new one
    /// is made). Marks it used.
    fn best(&mut self, photo: &PhotoId, look: &str, bucket: u32) -> Option<&Preview> {
        self.tick += 1;
        let tick = self.tick;
        let entries = self.entries.get_mut(photo)?;
        let index = entries
            .iter()
            .position(|preview| preview.look == look && preview.bucket == bucket)
            .or_else(|| {
                entries
                    .iter()
                    .enumerate()
                    .filter(|(_, preview)| preview.look == look)
                    .max_by_key(|(_, preview)| preview.bucket)
                    .map(|(index, _)| index)
            })
            .or_else(|| {
                entries
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, preview)| preview.used)
                    .map(|(index, _)| index)
            })?;
        entries[index].used = tick;
        Some(&entries[index])
    }

    /// Whether a preview in `bucket` serves a tile `need` pixels long. One
    /// made for a smaller tile in the same bucket (the stage grew) serves
    /// it only if it is large enough; otherwise it is made again.
    fn has(&self, photo: &PhotoId, look: &str, bucket: u32, need: u32) -> bool {
        self.entries.get(photo).is_some_and(|entries| {
            entries.iter().any(|preview| {
                preview.look == look
                    && preview.bucket == bucket
                    && (preview.need >= need || preview.size.0.max(preview.size.1) >= need)
            })
        })
    }

    fn insert(&mut self, photo: PhotoId, preview: Preview) {
        self.bytes += preview.bytes;
        let entries = self.entries.entry(photo).or_default();
        if let Some(old) = entries
            .iter()
            .position(|old| old.look == preview.look && old.bucket == preview.bucket)
        {
            self.bytes -= entries.swap_remove(old).bytes;
        }
        entries.push(preview);
    }

    /// Drops the least recently used previews over `budget`, keeping those
    /// used at or after `shown` (the last tile update's).
    fn trim(&mut self, budget: usize, shown: u64) {
        while self.bytes > budget {
            let oldest = self
                .entries
                .iter()
                .flat_map(|(photo, entries)| {
                    entries
                        .iter()
                        .enumerate()
                        .map(move |(index, preview)| (photo, index, preview.used))
                })
                .filter(|(_, _, used)| *used < shown)
                .min_by_key(|(_, _, used)| *used)
                .map(|(photo, index, _)| (photo.clone(), index));
            let Some((photo, index)) = oldest else {
                return;
            };
            let entries = self.entries.get_mut(&photo).expect("listed");
            self.bytes -= entries.swap_remove(index).bytes;
            if entries.is_empty() {
                self.entries.remove(&photo);
            }
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }
}

/// What a tile shows now, for `ui.inspect`.
#[derive(Clone, Debug, Default)]
struct Shown {
    /// The image's size in pixels, and whether it is the survey preview
    /// (rather than the grid thumbnail).
    pixels: Option<(u32, u32)>,
    preview: bool,
    /// The preview size wanted for the tile.
    bucket: u32,
    /// The tile's photo long edge in physical pixels.
    long_edge: f32,
}

/// The survey's state, owned by the [`LibraryController`].
#[derive(Default)]
pub(super) struct Survey {
    active: bool,
    /// The photos surveyed, in grid order.
    photos: Vec<PhotoId>,
    /// The grid selection when the survey started, restored when it ends
    /// (removing a photo from the survey leaves it selected).
    selection: Vec<PhotoId>,
    /// The active photo's index in `photos`.
    current: usize,
    /// The stage in logical pixels, the gap between tiles and the
    /// window's scale factor.
    viewport: (f32, f32),
    gap: f32,
    scale: f32,
    arrangement: Arrangement,
    tiles: Rc<VecModel<SurveyTile>>,
    previews: Previews,
    /// Previews that cannot be made: photo, look and why.
    failed: HashMap<(PhotoId, String), String>,
    shown: Vec<Shown>,
    loader: Option<SurveyLoader>,
    store: Option<ThumbnailStore>,
    /// The offline previews, read before the originals.
    standins: Option<Arc<dyn StandinStore>>,
    notify: Option<Notify>,
    /// When the survey started, and whether every tile's preview has been
    /// reported ready since.
    started: Option<Instant>,
    sharp_reported: bool,
    made: usize,
}

impl Survey {
    pub fn new(
        app: &AppWindow,
        store: Option<ThumbnailStore>,
        standins: Option<Arc<dyn StandinStore>>,
        notify: Option<Notify>,
    ) -> Self {
        let survey = Self {
            store,
            standins,
            notify,
            scale: 1.0,
            ..Self::default()
        };
        app.global::<SurveyState>()
            .set_tiles(survey.tiles.clone().into());
        survey
    }

    pub fn is_idle(&self) -> bool {
        self.loader.as_ref().is_none_or(SurveyLoader::is_idle)
    }

    /// Stops the loader and hands its threads over without waiting.
    pub fn stop_threads(&mut self) -> Vec<JoinHandle<()>> {
        self.loader
            .take()
            .map(|mut loader| loader.stop_threads())
            .unwrap_or_default()
    }
}

/// The key of what `photo` looks like under `settings`: a new key is a
/// new preview.
fn look_key(photo: &LibraryPhoto, source: &Source) -> String {
    let fingerprint = photo.fingerprint.as_deref().unwrap_or("");
    match source {
        Source::Embedded { geometry, .. } => format!("embedded|{fingerprint}|{geometry:?}"),
        Source::Developed { settings, .. } => {
            let camera = photo_camera(photo.metadata.as_ref());
            format!(
                "developed|{fingerprint}|{}",
                settings.render_key_for(camera.as_deref())
            )
        }
    }
}

/// A photo's aspect ratio before any image is decoded: its stored size,
/// turned by its orientation.
fn metadata_aspect(photo: &LibraryPhoto) -> Option<f32> {
    let metadata = photo.metadata.as_ref()?;
    let (width, height) = metadata
        .in_camera_aspect
        .or(metadata.width.zip(metadata.height))?;
    let (width, height) = if (5..=8).contains(&metadata.orientation) {
        (height, width)
    } else {
        (width, height)
    };
    (width > 0 && height > 0).then(|| width as f32 / height as f32)
}

impl LibraryController {
    /// Whether the survey shows.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn surveying(&self) -> bool {
        self.survey.active
    }

    /// N in the grid: surveys the selection (its first [`MAX_PHOTOS`]).
    /// Returns how many photos it shows; an error when none is selected.
    pub fn start_survey(&mut self) -> Result<usize, String> {
        let selection: Vec<PhotoId> = self
            .selection_ids()
            .into_iter()
            .filter(|id| self.positions.contains_key(id))
            .collect();
        if selection.is_empty() {
            return Err("Survey needs a selected photo".to_owned());
        }
        let photos: Vec<PhotoId> = selection.iter().take(MAX_PHOTOS).cloned().collect();
        if selection.len() > MAX_PHOTOS {
            self.report(format!(
                "Survey shows the first {MAX_PHOTOS} of {} selected photos",
                selection.len()
            ));
        }
        let current = self
            .selected
            .as_ref()
            .and_then(|id| photos.iter().position(|photo| photo == id))
            .unwrap_or(0);
        Ok(self.show_survey(photos, selection, current))
    }

    pub(crate) fn resume_survey(&mut self, photos: Vec<PhotoId>, active: &PhotoId) {
        let current = photos.iter().position(|photo| photo == active).unwrap_or(0);
        self.show_survey(photos, self.selection_ids(), current);
    }

    fn show_survey(
        &mut self,
        photos: Vec<PhotoId>,
        selection: Vec<PhotoId>,
        current: usize,
    ) -> usize {
        let survey = &mut self.survey;
        survey.active = true;
        survey.current = current;
        survey.photos = photos;
        survey.selection = selection;
        survey.failed.clear();
        survey.started = Some(Instant::now());
        survey.sharp_reported = false;
        survey.made = 0;
        if survey.loader.is_none() {
            survey.loader = Some(SurveyLoader::new(
                survey.store.clone(),
                survey.standins.clone(),
                survey.notify.clone(),
            ));
        }
        eprintln!("library: surveying {} photos", survey.photos.len());
        for photo in self.survey.photos.clone() {
            self.shown_large(Some(&photo));
        }
        self.update_survey();
        self.survey.photos.len()
    }

    /// Ends the survey: the grid comes back with the selection it had and
    /// the active photo current. Returns the active photo.
    pub fn end_survey(&mut self) -> Option<PhotoId> {
        if !self.survey.active {
            return None;
        }
        let active = self.survey_active();
        let survey = &mut self.survey;
        survey.active = false;
        let selection = std::mem::take(&mut survey.selection);
        survey.photos.clear();
        survey.shown.clear();
        survey.previews.clear();
        survey.failed.clear();
        survey.arrangement = Arrangement::default();
        survey.tiles.set_vec(Vec::new());
        if let Some(loader) = &survey.loader {
            loader.request(Vec::new());
        }
        if let Some(app) = self.app.upgrade() {
            app.global::<SurveyState>().set_active(false);
        }
        match &active {
            // Re-selecting an unchanged current photo would reveal it even
            // when the user had scrolled it out of view before Survey.
            Some(active)
                if self.selected_id() != Some(active) || self.selection_ids() != selection =>
            {
                self.select_ids(&selection, active);
            }
            _ => self.update_ui(),
        }
        // Photos B took out of the shown collection leave the grid now.
        if self.sidebar.source_stale {
            self.sidebar.source_stale = false;
            self.reload_source();
            self.update_ui();
        }
        active
    }

    /// The active photo.
    pub fn survey_active(&self) -> Option<PhotoId> {
        self.survey
            .active
            .then(|| self.survey.photos.get(self.survey.current).cloned())
            .flatten()
    }

    /// The photos surveyed, in order.
    pub fn survey_photos(&self) -> &[PhotoId] {
        &self.survey.photos
    }

    /// The arrows, Home and End: moves the active photo.
    pub fn survey_move(&mut self, to: SurveyMove) {
        if self.survey.active {
            self.survey.current = moved(&self.survey.arrangement, self.survey.current, to);
            self.update_survey();
        }
    }

    /// A click: `index` becomes the active photo.
    pub fn survey_activate(&mut self, index: usize) -> Result<(), String> {
        if index >= self.survey.photos.len() {
            return Err(self.survey_range(index));
        }
        self.survey.current = index;
        self.update_survey();
        Ok(())
    }

    /// `/` or a tile's ×: takes the photo at `index` (the active one by
    /// default) out of the survey; it stays selected in the grid. Returns
    /// how many photos are left.
    pub fn survey_remove(&mut self, index: Option<usize>) -> Result<usize, String> {
        let index = index.unwrap_or(self.survey.current);
        if !self.survey.active || index >= self.survey.photos.len() {
            return Err(self.survey_range(index));
        }
        let survey = &mut self.survey;
        let removed = survey.photos.remove(index);
        survey.previews.entries.remove(&removed);
        if index < survey.current || survey.current >= survey.photos.len() {
            survey.current = survey.current.saturating_sub(1);
        }
        let left = survey.photos.len();
        self.update_survey();
        Ok(left)
    }

    fn survey_range(&self, index: usize) -> String {
        match self.survey.photos.len() {
            0 => format!("no survey photo {index}: nothing is surveyed"),
            count => format!(
                "no survey photo {index}: the survey shows {count} (0..={})",
                count - 1
            ),
        }
    }

    /// A culling key: culls the active photo. With auto-advance (or
    /// `advance`, Shift) the next photo becomes active.
    pub fn survey_cull(&mut self, command: CullCommand, advance: bool) -> Result<Culled, String> {
        let active = self.survey_active().ok_or("nothing is surveyed")?;
        let mut culled = self.cull(std::slice::from_ref(&active), command, advance)?;
        if culled.advance {
            culled.advance = false;
            if self.survey.current + 1 < self.survey.photos.len() {
                self.survey.current += 1;
            }
        }
        self.update_survey();
        Ok(culled)
    }

    /// Moves the survey's active photo on to the next one (Shift-B, #228).
    pub(super) fn survey_next(&mut self) {
        if self.survey.active && self.survey.current + 1 < self.survey.photos.len() {
            self.survey.current += 1;
        }
        self.update_survey();
    }

    /// The survey's stage was resized (logical pixels), with `gap` between
    /// tiles.
    pub fn survey_viewport_changed(&mut self, width: f32, height: f32, gap: f32) {
        let scale = self
            .app
            .upgrade()
            .map_or(1.0, |app| app.window().scale_factor());
        let survey = &mut self.survey;
        if (width, height, gap, scale)
            == (
                survey.viewport.0,
                survey.viewport.1,
                survey.gap,
                survey.scale,
            )
        {
            return;
        }
        survey.viewport = (width, height);
        survey.gap = gap;
        survey.scale = scale;
        self.update_survey();
    }

    /// Applies finished previews; whether any arrived.
    pub(super) fn drain_survey(&mut self) -> bool {
        let mut changed = false;
        while let Some(made) = self
            .survey
            .loader
            .as_ref()
            .and_then(SurveyLoader::try_result)
        {
            if !self.survey.photos.contains(&made.photo) {
                continue;
            }
            self.survey.made += 1;
            match made.pixels {
                Ok(buffer) => {
                    let size = (buffer.width(), buffer.height());
                    let preview = Preview {
                        look: made.look,
                        bucket: made.bucket,
                        need: made.need,
                        size,
                        bytes: size.0 as usize * size.1 as usize * 4,
                        image: slint::Image::from_rgba8(buffer),
                        used: 0,
                    };
                    self.survey.previews.insert(made.photo, preview);
                }
                Err(reason) => {
                    eprintln!(
                        "library: no survey preview for {} ({} ms): {reason}",
                        made.photo,
                        made.took.as_millis()
                    );
                    self.survey.failed.insert((made.photo, made.look), reason);
                }
            }
            changed = true;
        }
        if changed {
            self.update_survey();
        }
        changed
    }

    /// How `id` looks now and where it is read from.
    fn survey_source(&self, photo: &LibraryPhoto) -> Source {
        let settings = self.looks.settings(&photo.id);
        let developed = developed_look(settings, photo_develops_without_preview(photo));
        match (developed, &photo.fingerprint) {
            // A photo with no embedded preview is developed even unedited
            // (#291).
            (Some(developed), Some(fingerprint)) => Source::Developed {
                settings: developed,
                fingerprint: fingerprint.clone(),
            },
            _ => {
                let settings = settings.cloned().unwrap_or_default();
                let geometry = settings.adjustments.for_render().geometry;
                Source::Embedded {
                    geometry,
                    settings,
                    fingerprint: photo.fingerprint.clone(),
                }
            }
        }
    }

    /// Lays the tiles out, publishes them and asks for the previews they
    /// still need.
    pub(super) fn update_survey(&mut self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<SurveyState>();
        if !self.survey.active {
            return;
        }
        let count = self.survey.photos.len();
        state.set_active(true);
        state.set_count(i32::try_from(count).unwrap_or(i32::MAX));
        state.set_active_index(i32::try_from(self.survey.current).unwrap_or(-1));
        state.set_label(
            match count {
                1 => "Survey: 1 photo".to_owned(),
                count => format!("Survey: {count} photos"),
            }
            .into(),
        );
        let photos: Vec<LibraryPhoto> = self
            .photos_of(&self.survey.photos)
            .into_iter()
            .map(std::borrow::Cow::into_owned)
            .collect();
        if photos.len() != count {
            // A rescan dropped a photo: survey the rest.
            let kept: HashSet<PhotoId> = photos.iter().map(|photo| photo.id.clone()).collect();
            self.survey.photos.retain(|id| kept.contains(id));
            self.survey.current = self.survey.current.min(photos.len().saturating_sub(1));
        }
        let sources: Vec<(Source, String)> = photos
            .iter()
            .map(|photo| {
                let source = self.survey_source(photo);
                let look = look_key(photo, &source);
                (source, look)
            })
            .collect();
        let thumbnails: Vec<Option<(slint::Image, bool)>> = photos
            .iter()
            .map(|photo| self.looks.thumbnail(photo))
            .collect();
        // Aspect ratios from the best image each photo has.
        let aspects: Vec<f32> = photos
            .iter()
            .zip(&sources)
            .zip(&thumbnails)
            .map(|((photo, (_, look)), thumbnail)| {
                let preview = self
                    .survey
                    .previews
                    .entries
                    .get(&photo.id)
                    .and_then(|entries| entries.iter().find(|preview| &preview.look == look))
                    .map(|preview| preview.size);
                let thumbnail = thumbnail.as_ref().map(|(image, _)| {
                    let size = image.size();
                    (size.width, size.height)
                });
                preview
                    .or(thumbnail)
                    .filter(|(width, height)| *width > 0 && *height > 0)
                    .map(|(width, height)| width as f32 / height as f32)
                    .or_else(|| metadata_aspect(photo))
                    .unwrap_or(1.5)
            })
            .collect();
        let (width, height) = self.survey.viewport;
        self.survey.arrangement = arrange(&aspects, width, height, self.survey.gap);
        let arrangement = self.survey.arrangement.clone();
        let scale = self.survey.scale;
        let mut tiles = Vec::with_capacity(photos.len());
        let mut shown = Vec::with_capacity(photos.len());
        let mut jobs = Vec::new();
        let mut active_job = None;
        self.survey.previews.tick += 1;
        let first_use = self.survey.previews.tick;
        for (index, photo) in photos.iter().enumerate() {
            let (Some(cell), Some(fitted)) =
                (arrangement.cells.get(index), arrangement.images.get(index))
            else {
                break;
            };
            let (source, look) = &sources[index];
            let long_edge = fitted.width.max(fitted.height) * scale;
            let bucket = bucket_for(long_edge);
            let failure = self.survey.failed.get(&(photo.id.clone(), look.clone()));
            let need = long_edge.ceil() as u32;
            let ready = self.survey.previews.has(&photo.id, look, bucket, need);
            if !ready && failure.is_none() && photo.index_state != IndexState::Unsupported {
                let job = Job::new(photo, look.clone(), bucket, need, source.clone());
                if index == self.survey.current {
                    active_job = Some(job);
                } else {
                    jobs.push(job);
                }
            }
            let preview = self
                .survey
                .previews
                .best(&photo.id, look, bucket)
                .map(|preview| (preview.image.clone(), preview.size));
            let (image, pixels, is_preview) = match (preview, &thumbnails[index]) {
                (Some((image, size)), _) => (Some(image), Some(size), true),
                (None, Some((image, _))) => {
                    let size = image.size();
                    (Some(image.clone()), Some((size.width, size.height)), false)
                }
                (None, None) => (None, None, false),
            };
            let placeholder = match failure {
                Some(_) if image.is_none() => "No preview",
                _ if photo.index_state == IndexState::Unsupported => "Unsupported camera or format",
                _ => "Loading…",
            };
            tiles.push(SurveyTile {
                index: index as i32,
                x: cell.x,
                y: cell.y,
                width: cell.width,
                height: cell.height,
                image_x: fitted.x - cell.x,
                image_y: fitted.y - cell.y,
                image_width: fitted.width,
                image_height: fitted.height,
                has_image: image.is_some(),
                image: image.unwrap_or_default(),
                placeholder: placeholder.into(),
                name: photo.file_name.as_str().into(),
                active: index == self.survey.current,
                flag: flag_value(photo.culling.flag),
                rating: i32::from(photo.culling.rating),
                label: label_value(photo.culling.color_label),
                in_target: self.in_target(&photo.id),
                offline: self
                    .row(&photo.id)
                    .and_then(|row| self.offline_shows(row))
                    .map_or("", OfflineShows::short)
                    .into(),
            });
            shown.push(Shown {
                pixels,
                preview: is_preview && self.survey.previews.has(&photo.id, look, bucket, need),
                bucket,
                long_edge,
            });
        }
        self.survey.previews.trim(PREVIEW_BUDGET_BYTES, first_use);
        publish_slots(&self.survey.tiles, tiles);
        if let Some(job) = active_job {
            jobs.insert(0, job);
        }
        if let Some(loader) = &self.survey.loader {
            loader.request(jobs);
        }
        let sharp = !shown.is_empty() && shown.iter().all(|tile| tile.preview);
        if sharp
            && !self.survey.sharp_reported
            && let Some(started) = self.survey.started
        {
            self.survey.sharp_reported = true;
            eprintln!(
                "library: survey of {} sharp after {} ms ({} previews, {:.1} MiB)",
                shown.len(),
                started.elapsed().as_millis(),
                self.survey.made,
                self.survey.previews.bytes as f64 / (1024.0 * 1024.0),
            );
        }
        self.survey.shown = shown;
    }

    /// The survey for `ui.inspect`: its photos, the active one, the grid
    /// and each tile's rectangles (stage logical pixels) and pixels.
    pub fn survey_report(&self) -> Option<Value> {
        let survey = &self.survey;
        if !survey.active {
            return None;
        }
        let rect = |rect: &Rect| {
            json!({
                "x": rect.x.round(),
                "y": rect.y.round(),
                "width": rect.width.round(),
                "height": rect.height.round(),
            })
        };
        let tiles: Vec<Value> = survey
            .photos
            .iter()
            .enumerate()
            .map(|(index, id)| {
                let photo = self.row_of.get(id).map(|&row| &self.rows[row]);
                let shown = survey.shown.get(index).cloned().unwrap_or_default();
                json!({
                    "index": index,
                    "id": id.as_str(),
                    "name": photo.map(|photo| photo.file_name()),
                    "active": index == survey.current,
                    "selected": self.selection.contains(id),
                    "in_target": self.in_target(id),
                    "culling": self.culling_of(id).map(|culling| crate::control::inspect::culling(&culling)),
                    "cell": survey.arrangement.cells.get(index).map(rect),
                    "image": survey.arrangement.images.get(index).map(rect),
                    "long_edge_px": shown.long_edge.round(),
                    "preview_bucket": shown.bucket,
                    "pixels": shown.pixels.map(|(width, height)| json!([width, height])),
                    "sharp": shown.preview,
                })
            })
            .collect();
        Some(json!({
            "count": survey.photos.len(),
            "active": survey.current,
            "active_name": self
                .survey_active()
                .and_then(|id| self.row_of.get(&id).map(|&row| self.rows[row].file_name().to_owned())),
            "columns": survey.arrangement.columns,
            "rows": survey.arrangement.rows,
            "stage": { "width": survey.viewport.0, "height": survey.viewport.1 },
            "scale_factor": survey.scale,
            "sharp": !survey.shown.is_empty() && survey.shown.iter().all(|tile| tile.preview),
            "preview_bytes": survey.previews.bytes,
            "previews_made": survey.made,
            "idle": survey.loader.as_ref().is_none_or(SurveyLoader::is_idle),
            "tiles": tiles,
        }))
    }
}

#[cfg(test)]
mod tests {
    /// Survey decodes as many files at once as the grid does, and never
    /// waits behind the offline previews' pass.
    #[test]
    fn survey_renders_take_their_turn_as_tiles_on_screen() {
        assert_eq!(
            super::SURVEY_RENDER_PRIORITY,
            library_index::RenderPriority::Interactive
        );
    }

    use super::*;

    /// A decode that cannot be interrupted (#234): dropping the loader
    /// cancels it and returns without waiting.
    #[cfg(unix)]
    #[test]
    fn dropping_the_loader_does_not_wait_for_a_stuck_decode() {
        use crate::quit::stuck::{DROP_BOUND, StuckFile, settle, time_drop};
        let workspace =
            std::env::temp_dir().join(format!("lysarkiv-survey-stuck-{}", std::process::id()));
        let stuck = StuckFile::at(workspace.join("stuck.RAF"));
        let loader = SurveyLoader::new(None, None, None);
        loader.request(vec![Job {
            photo: PhotoId::from_catalog("stuck"),
            look: "developed|stuck".to_owned(),
            bucket: 512,
            need: 512,
            path: stuck.path.clone(),
            source: Source::Developed {
                settings: DevelopSettings::default(),
                fingerprint: "stuck".to_owned(),
            },
            camera: None,
        }]);
        settle(|| !loader.queue().in_flight.is_empty());
        let shared = Arc::clone(&loader.shared);
        let took = time_drop(loader);
        drop(stuck);
        let took = took.expect("dropping the loader waited for the decode");
        assert!(took < DROP_BOUND, "{took:?}");
        let queue = shared.queue.lock().unwrap();
        assert!(queue.closed);
        assert!(
            queue
                .in_flight
                .iter()
                .all(|(_, cancel)| cancel.load(Ordering::Relaxed))
        );
        drop(queue);
        let _ = std::fs::remove_dir_all(&workspace);
    }

    /// Survey's disk key (#254) names the profile file the photo's own
    /// camera resolves to: installing it renders the tile again.
    #[test]
    fn the_disk_key_follows_a_profile_installed_for_the_photos_camera() {
        crate::camera_profile::synthetic_profiles_for_tests();
        let mut photo = crate::library::info::tests::photo(IndexState::Indexed);
        if let Some(metadata) = &mut photo.metadata {
            metadata.make = Some("Lysarkiv".into());
            metadata.model = Some("Survey Camera Z3".into());
        }
        let mut settings = DevelopSettings::default();
        settings.adjustments.light.exposure_ev = 0.5;
        settings.adjustments.profile =
            develop_settings::ProfileAdjustments::named("Lysarkiv Survey Later");
        let source = Source::Developed {
            settings: settings.clone(),
            fingerprint: "fp".into(),
        };
        let job = Job::new(&photo, look_key(&photo, &source), 512, 400, source);
        let before = job.disk_render_key(&settings);
        crate::camera_profile::install_later_for_tests(
            "survey-later.dcp",
            "Lysarkiv Survey Later",
            "Lysarkiv Survey Camera Z3",
        );
        let after = job.disk_render_key(&settings);
        assert_ne!(after, before, "keyed on the photo's camera");
        assert_ne!(
            developed_key_at(&job.photo, "fp", &after, job.bucket),
            developed_key_at(&job.photo, "fp", &before, job.bucket)
        );
    }

    fn area(arrangement: &Arrangement) -> f32 {
        arrangement
            .images
            .iter()
            .map(|image| image.width * image.height)
            .sum()
    }

    #[test]
    fn landscape_photos_fill_a_wide_stage() {
        let stage = (1440.0, 840.0);
        let shapes = |count: usize| {
            let arrangement = arrange(&vec![1.5; count], stage.0, stage.1, 8.0);
            (arrangement.columns, arrangement.rows)
        };
        assert_eq!(shapes(1), (1, 1));
        assert_eq!(shapes(2), (2, 1));
        assert_eq!(shapes(4), (2, 2));
        assert_eq!(shapes(6), (3, 2));
        assert_eq!(shapes(12), (4, 3));
    }

    #[test]
    fn the_chosen_grid_shows_the_most_photo_area() {
        let aspects = [1.5, 0.667, 1.5, 1.0, 1.5, 0.75, 1.33];
        let (width, height, gap) = (1200.0, 760.0, 8.0);
        let best = arrange(&aspects, width, height, gap);
        for columns in 1..=aspects.len() {
            let rows = aspects.len().div_ceil(columns);
            let cell = (
                (width - gap * (columns + 1) as f32) / columns as f32,
                (height - gap * (rows + 1) as f32) / rows as f32,
            );
            let other: f32 = aspects
                .iter()
                .map(|&aspect| {
                    let (w, h) = fit(aspect, cell.0, cell.1);
                    w * h
                })
                .sum();
            assert!(area(&best) >= other * 0.999, "{columns} columns beat it");
        }
    }

    #[test]
    fn tiles_stay_in_the_stage_apart_and_the_last_row_is_centred() {
        let (width, height, gap) = (1000.0, 600.0, 8.0);
        let arrangement = arrange(&[1.5; 5], width, height, gap);
        assert_eq!((arrangement.columns, arrangement.rows), (3, 2));
        for (cell, image) in arrangement.cells.iter().zip(&arrangement.images) {
            assert!(cell.x >= gap - 0.01 && cell.y >= gap - 0.01);
            assert!(cell.x + cell.width <= width - gap + 0.01);
            assert!(cell.y + cell.height <= height - gap + 0.01);
            assert!(
                image.x >= cell.x - 0.01 && image.x + image.width <= cell.x + cell.width + 0.01
            );
            assert!((image.width / image.height - 1.5).abs() < 0.01);
        }
        for pair in arrangement.cells.windows(2) {
            let [a, b] = pair else { unreachable!() };
            if (a.y - b.y).abs() < 0.01 {
                assert!((b.x - (a.x + a.width) - gap).abs() < 0.01);
            }
        }
        let last_row: Vec<&Rect> = arrangement.cells[3..].iter().collect();
        let left = last_row[0].x;
        let right = width - (last_row[1].x + last_row[1].width);
        assert!((left - right).abs() < 0.01, "centred: {left} vs {right}");
    }

    #[test]
    fn nothing_to_arrange() {
        assert_eq!(arrange(&[], 800.0, 600.0, 8.0), Arrangement::default());
        assert_eq!(arrange(&[1.5], 0.0, 600.0, 8.0), Arrangement::default());
    }

    #[test]
    fn arrows_move_through_rows_and_columns() {
        // 3 + 2 (centred): 0 1 2 / 3 4
        let arrangement = arrange(&[1.5; 5], 1000.0, 600.0, 8.0);
        assert_eq!(moved(&arrangement, 0, SurveyMove::Left), 0);
        assert_eq!(moved(&arrangement, 0, SurveyMove::Right), 1);
        assert_eq!(moved(&arrangement, 2, SurveyMove::Right), 3);
        assert_eq!(moved(&arrangement, 4, SurveyMove::Right), 4);
        assert_eq!(moved(&arrangement, 0, SurveyMove::Down), 3);
        assert_eq!(moved(&arrangement, 2, SurveyMove::Down), 4);
        assert_eq!(moved(&arrangement, 3, SurveyMove::Up), 0);
        assert_eq!(moved(&arrangement, 4, SurveyMove::Up), 1);
        assert_eq!(moved(&arrangement, 4, SurveyMove::Down), 4);
        assert_eq!(moved(&arrangement, 1, SurveyMove::Up), 1);
        assert_eq!(moved(&arrangement, 3, SurveyMove::Home), 0);
        assert_eq!(moved(&arrangement, 0, SurveyMove::End), 4);
        for name in SurveyMove::NAMES {
            assert!(SurveyMove::from_name(name).is_some(), "{name}");
        }
    }

    #[test]
    fn previews_are_sized_to_the_tile() {
        assert_eq!(bucket_for(300.0), 512);
        assert_eq!(bucket_for(700.0), 768);
        assert_eq!(bucket_for(1100.0), 1536);
        assert_eq!(bucket_for(9000.0), 3072);
        assert!(standin_edge(768) >= 768 * 2);
    }

    #[test]
    fn previews_stay_within_their_budget_but_keep_what_shows() {
        let mut previews = Previews::default();
        let image = |bytes| Preview {
            look: "a".to_owned(),
            bucket: 512,
            need: 500,
            size: (1, 1),
            image: slint::Image::default(),
            bytes,
            used: 0,
        };
        for photo in ["a", "b", "c"] {
            previews.insert(PhotoId::from_catalog(photo), image(100));
        }
        let (a, b, c) = (
            PhotoId::from_catalog("a"),
            PhotoId::from_catalog("b"),
            PhotoId::from_catalog("c"),
        );
        previews.tick += 1;
        let shown = previews.tick;
        assert!(previews.best(&c, "a", 512).is_some());
        assert!(previews.best(&a, "a", 512).is_some());
        previews.trim(150, shown);
        assert!(!previews.has(&b, "a", 512, 500), "the unused one goes");
        assert!(previews.has(&a, "a", 512, 500) && previews.has(&c, "a", 512, 500));
        assert_eq!(previews.bytes, 200, "what shows is kept over the budget");
        // Another look of a photo falls back to the old one until made.
        assert!(previews.best(&a, "b", 768).is_some());
        assert!(!previews.has(&a, "b", 768, 700));
    }

    #[test]
    fn a_stand_in_made_for_a_smaller_tile_is_made_again_when_the_tile_grows() {
        let mut previews = Previews::default();
        let photo = PhotoId::from_catalog("a");
        let preview = |need, size| Preview {
            look: "a".to_owned(),
            bucket: 768,
            need,
            size,
            image: slint::Image::default(),
            bytes: 1,
            used: 0,
        };
        // A 640 px embedded stand-in served a 600 px tile, not a 700 px one
        // in the same bucket.
        previews.insert(photo.clone(), preview(600, (640, 480)));
        assert!(previews.has(&photo, "a", 768, 600));
        assert!(!previews.has(&photo, "a", 768, 700));
        // A render at the bucket's size serves any tile in it.
        previews.insert(photo.clone(), preview(600, (768, 512)));
        assert!(previews.has(&photo, "a", 768, 760));
        // One made for the larger tile is enough even if smaller (a small
        // original), so it is not asked for again and again.
        previews.insert(photo.clone(), preview(700, (640, 480)));
        assert!(previews.has(&photo, "a", 768, 700));
    }
}
