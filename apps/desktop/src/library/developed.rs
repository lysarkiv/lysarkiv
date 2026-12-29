//! Developed thumbnails' render queue (#108).
//!
//! Two threads render the thumbnails of photos whose develop settings
//! change their look ([`library_index::render_developed`]) and
//! store them in the thumbnail cache, or read them from it when they are
//! already there. The queue holds one job per photo:
//!
//! - a newer look of a photo replaces its queued job and cancels its
//!   render in flight, so only the last of a burst of edits is rendered;
//! - jobs wait out a debounce (`not_before`), so a run of commits (nudging
//!   a slider with the keyboard, mashing undo) renders once;
//! - while embedded thumbnails are being made (a scan or an import
//!   indexing, or missing ones made again), only the photos whose
//!   settings just changed and the one open in Develop render: every tile
//!   shows its embedded thumbnail first ([`DevelopedRenderer::set_held`]);
//! - photos on screen go first, newest first, at the user-initiated QoS
//!   class (the user is waiting for them); jobs only asked for because a
//!   cell showed them are dropped once it scrolls away, while photos whose
//!   settings just changed (Develop, paste, sync, undo) are rendered even
//!   off screen, at the utility class, so the grid is ready.
//!
//! The photo open in Develop is rendered from Develop's decoded mosaic
//! when the job carries it, so it is not decoded a second time. Results
//! come back as RGBA buffers for the UI thread to wrap; a background job
//! that finds its thumbnail already cached sends no pixels.

#[cfg(test)]
include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::collections::HashSet;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use catalog_sqlite::{PhotoId, VersionId};
use develop_settings::{DevelopSettings, RenderKey};
use library_index::{
    DEVELOPED_BUDGET_BYTES, DevelopedSource, ThumbnailStore, developed_entry, render_developed,
};
use raw_loader::MosaicSource;
use render_core::{RenderControl, RenderError};
use slint::{Rgba8Pixel, SharedPixelBuffer};

use super::thumbnails::Notify;

/// Render threads. Each renders with one strip worker, so at most this many
/// cores (and RAW decodes in memory) go to thumbnails.
const RENDER_THREADS: usize = 2;
/// Trims the developed cache to its budget after this many writes.
const TRIM_EVERY: usize = 64;

/// The longest developed looks wait for embedded thumbnails at a time.
pub(super) const HOLD_LIMIT: Duration = Duration::from_secs(10);

/// One photo's developed thumbnail to make.
#[derive(Clone, Debug)]
pub struct RenderJob {
    pub photo: PhotoId,
    /// An explicitly opened non-current look, separate from the grid job.
    pub version: Option<VersionId>,
    /// The image key ([`super::thumbnails::image_key`]) of its look.
    pub key: String,
    /// The cache key, [`library_index::developed_key`].
    pub cache_key: String,
    pub path: PathBuf,
    pub fingerprint: String,
    pub settings: DevelopSettings,
    /// The settings' render key with the camera profile resolved for
    /// `camera` (#254), as in `cache_key`.
    pub render_key: RenderKey,
    /// The photo's camera as camera profiles name it.
    pub camera: Option<String>,
    /// Not started before this, so a burst of changes renders once.
    pub not_before: Instant,
    /// Rendered even off screen: its settings just changed.
    pub eager: bool,
    /// The photo's decoded RAW, when Develop has it open: rendered from
    /// with no decode. A job holds it only until it starts.
    pub mosaic: Option<Arc<MosaicSource>>,
    /// Recorded as the photo's last developed thumbnail
    /// ([`ThumbnailStore::remember_developed`]): it has no embedded one to
    /// fall back on (#291).
    pub remember: bool,
}

/// A finished job.
pub struct Rendered {
    pub photo: PhotoId,
    pub key: String,
    /// The pixels; `None` for an off-screen photo already cached.
    pub pixels: Result<Option<SharedPixelBuffer<Rgba8Pixel>>, String>,
    /// Whether it was rendered rather than read from the cache.
    pub rendered: bool,
    pub took: Duration,
}

struct Pending {
    job: RenderJob,
    sequence: u64,
}

struct InFlight {
    photo: PhotoId,
    version: Option<VersionId>,
    key: String,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct Queue {
    pending: Vec<Pending>,
    in_flight: Vec<InFlight>,
    visible: HashSet<PhotoId>,
    sequence: u64,
    writes: usize,
    /// Until when jobs that are not eager and carry no mosaic are held
    /// back.
    held: Option<Instant>,
    closed: bool,
}

enum Next {
    Job(Box<RenderJob>, Arc<AtomicBool>, bool),
    Wait(Option<Duration>),
    Closed,
}

impl Queue {
    /// Queues `job`, replacing the photo's queued job (a job for the same
    /// look keeps its place and debounce and becomes eager if either was)
    /// and cancelling a render of another look in flight. Returns whether
    /// a thread should look at the queue.
    fn submit(&mut self, job: RenderJob) -> bool {
        if self.closed {
            return false;
        }
        for flight in &self.in_flight {
            if flight.photo == job.photo && flight.version == job.version && flight.key != job.key {
                flight.cancel.store(true, Ordering::Relaxed);
            }
        }
        if let Some(pending) = self
            .pending
            .iter_mut()
            .find(|pending| pending.job.photo == job.photo && pending.job.version == job.version)
        {
            if pending.job.key == job.key {
                pending.job.eager |= job.eager;
                if pending.job.mosaic.is_none() {
                    pending.job.mosaic = job.mosaic;
                }
                return false;
            }
            self.sequence += 1;
            *pending = Pending {
                job,
                sequence: self.sequence,
            };
            return true;
        }
        let rendering = self.in_flight.iter().any(|flight| {
            flight.photo == job.photo && flight.version == job.version && flight.key == job.key
        });
        if rendering {
            return false;
        }
        self.sequence += 1;
        self.pending.push(Pending {
            job,
            sequence: self.sequence,
        });
        true
    }

    /// Drops `photo`'s queued job and cancels its render: it no longer
    /// needs a developed thumbnail.
    fn forget(&mut self, photo: &PhotoId) {
        self.pending
            .retain(|pending| &pending.job.photo != photo || pending.job.version.is_some());
        for flight in &self.in_flight {
            if &flight.photo == photo && flight.version.is_none() {
                flight.cancel.store(true, Ordering::Relaxed);
            }
        }
    }

    /// Photos on screen now go first; jobs only a cell asked for are
    /// dropped once it is gone.
    fn set_visible(&mut self, visible: HashSet<PhotoId>) {
        self.pending
            .retain(|pending| pending.job.eager || visible.contains(&pending.job.photo));
        self.visible = visible;
    }

    /// The next job due at `now`: on screen first, then the newest.
    fn next(&mut self, now: Instant) -> Next {
        if self.closed {
            return Next::Closed;
        }
        let held = self.held.filter(|until| now < *until);
        let ready = |pending: &&Pending| {
            held.is_none() || pending.job.eager || pending.job.mosaic.is_some()
        };
        let due = self
            .pending
            .iter()
            .enumerate()
            .filter(|(_, pending)| ready(pending) && pending.job.not_before <= now)
            .max_by_key(|(_, pending)| {
                (self.visible.contains(&pending.job.photo), pending.sequence)
            })
            .map(|(index, _)| index);
        if let Some(index) = due {
            let job = self.pending.swap_remove(index).job;
            let cancel = Arc::new(AtomicBool::new(false));
            let visible = self.visible.contains(&job.photo);
            self.in_flight.push(InFlight {
                photo: job.photo.clone(),
                version: job.version.clone(),
                key: job.key.clone(),
                cancel: Arc::clone(&cancel),
            });
            return Next::Job(Box::new(job), cancel, visible);
        }
        let wait = self
            .pending
            .iter()
            .filter(ready)
            .map(|pending| pending.job.not_before.saturating_duration_since(now))
            .min();
        // Held jobs wake the worker when the hold runs out.
        let release = held
            .filter(|_| self.pending.len() > self.pending.iter().filter(ready).count())
            .map(|until| until.saturating_duration_since(now));
        Next::Wait(match (wait, release) {
            (Some(wait), Some(release)) => Some(wait.min(release)),
            (wait, release) => wait.or(release),
        })
    }

    fn finish(&mut self, key: &str, version: Option<&VersionId>) {
        if let Some(index) = self
            .in_flight
            .iter()
            .position(|flight| flight.key == key && flight.version.as_ref() == version)
        {
            self.in_flight.swap_remove(index);
        }
    }
}

struct Shared {
    queue: Mutex<Queue>,
    ready: Condvar,
    develop: Mutex<DevelopSlot>,
    decoded: Condvar,
}

/// The photo open in Develop and, once Develop has decoded it, its mosaic:
/// a job for that photo renders from it rather than decoding the file a
/// second time (#291 review).
#[derive(Default)]
struct DevelopSlot {
    photo: Option<PhotoId>,
    mosaic: Option<Weak<MosaicSource>>,
}

/// How long a job for the photo Develop is decoding waits for its mosaic
/// before decoding the file itself (Develop failed, or shows a stand-in).
const DEVELOP_DECODE_WAIT: Duration = Duration::from_secs(5);

impl Shared {
    /// The mosaic Develop decoded for `photo`, waiting for it while Develop
    /// is decoding it; `None` for another photo, or once `cancel`led or
    /// tired of waiting.
    fn develop_mosaic(&self, photo: &PhotoId, cancel: &AtomicBool) -> Option<Arc<MosaicSource>> {
        let deadline = Instant::now() + DEVELOP_DECODE_WAIT;
        let mut slot = self.develop.lock().expect("develop slot");
        loop {
            if slot.photo.as_ref() != Some(photo) {
                return None;
            }
            if let Some(mosaic) = slot.mosaic.as_ref().and_then(Weak::upgrade) {
                return Some(mosaic);
            }
            let now = Instant::now();
            if cancel.load(Ordering::Relaxed) || now >= deadline {
                return None;
            }
            let wait = (deadline - now).min(Duration::from_millis(50));
            slot = self
                .decoded
                .wait_timeout(slot, wait)
                .expect("develop slot")
                .0;
        }
    }
}

pub struct DevelopedRenderer {
    shared: Arc<Shared>,
    results: Receiver<Rendered>,
    threads: Vec<JoinHandle<()>>,
}

impl DevelopedRenderer {
    pub fn new(store: ThumbnailStore, notify: Option<Notify>) -> Self {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue::default()),
            ready: Condvar::new(),
            develop: Mutex::new(DevelopSlot::default()),
            decoded: Condvar::new(),
        });
        let (sender, results) = mpsc::channel();
        let threads = (0..RENDER_THREADS)
            .map(|worker| {
                let shared = Arc::clone(&shared);
                let sender = sender.clone();
                let store = store.clone();
                let notify = notify.clone();
                thread::Builder::new()
                    .name(format!("library-develop-{worker}"))
                    .spawn(move || {
                        if worker == 0 {
                            trim(&store);
                        }
                        render_loop(&shared, &store, &sender, notify.as_deref());
                    })
                    .expect("spawn thumbnail renderer")
            })
            .collect();
        Self {
            shared,
            results,
            threads,
        }
    }

    pub fn request(&self, job: RenderJob) {
        let wake = self.queue().submit(job);
        if wake {
            self.shared.ready.notify_all();
        }
    }

    pub fn forget(&self, photo: &PhotoId) {
        self.queue().forget(photo);
    }

    /// The photo open in Develop (or the Loupe), which Develop decodes:
    /// its job waits for [`Self::develop_decoded`] rather than decoding
    /// the file too.
    pub fn set_develop_photo(&self, photo: Option<PhotoId>) {
        let mut slot = self.shared.develop.lock().expect("develop slot");
        if slot.photo != photo {
            *slot = DevelopSlot {
                photo,
                mosaic: None,
            };
        }
        drop(slot);
        self.shared.decoded.notify_all();
    }

    /// Develop decoded `photo`, the photo open in it.
    pub fn develop_decoded(&self, photo: &PhotoId, mosaic: &Arc<MosaicSource>) {
        let mut slot = self.shared.develop.lock().expect("develop slot");
        if slot.photo.as_ref() == Some(photo) {
            slot.mosaic = Some(Arc::downgrade(mosaic));
        }
        drop(slot);
        self.shared.decoded.notify_all();
    }

    pub fn set_visible(&self, visible: HashSet<PhotoId>) {
        let changed = {
            let mut queue = self.queue();
            let changed = queue.visible != visible;
            if changed {
                queue.set_visible(visible);
            }
            changed
        };
        if changed {
            self.shared.ready.notify_all();
        }
    }

    /// Holds back the renders of photos whose settings did not just
    /// change, other than the one open in Develop, while `held`: embedded
    /// thumbnails are being made, and go first. A hold lasts at most
    /// [`HOLD_LIMIT`], so a slow or stuck read never keeps the developed
    /// looks back for long.
    pub fn set_held(&self, held: bool) {
        let released = {
            let mut queue = self.queue();
            let released = queue.held.is_some() && !held;
            if !held {
                queue.held = None;
            } else if queue.held.is_none() {
                queue.held = Some(Instant::now() + HOLD_LIMIT);
            }
            released
        };
        if released {
            self.shared.ready.notify_all();
        }
    }

    /// Whether renders are held back now ([`Self::set_held`]).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_held(&self) -> bool {
        self.queue()
            .held
            .is_some_and(|until| Instant::now() < until)
    }

    pub fn try_result(&self) -> Option<Rendered> {
        self.results.try_recv().ok()
    }

    /// Whether nothing is queued or rendering.
    pub fn is_idle(&self) -> bool {
        let queue = self.queue();
        queue.pending.is_empty() && queue.in_flight.is_empty()
    }

    fn queue(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.shared.queue.lock().expect("thumbnail render queue")
    }
}

impl DevelopedRenderer {
    /// Closes the queue, cancels the renders and hands the threads over
    /// without waiting (#234). A render stops at its next check (a decode
    /// between its stages); the one write, the cached thumbnail, is atomic
    /// and refused once the app is quitting
    /// ([`render_core::writes::WRITES`]).
    pub fn stop_threads(&mut self) -> Vec<JoinHandle<()>> {
        {
            let mut queue = self.queue();
            queue.closed = true;
            queue.pending.clear();
            for flight in &queue.in_flight {
                flight.cancel.store(true, Ordering::Relaxed);
            }
        }
        self.shared.ready.notify_all();
        std::mem::take(&mut self.threads)
    }
}

impl Drop for DevelopedRenderer {
    /// Returns at once; see [`Self::stop_threads`].
    fn drop(&mut self) {
        self.stop_threads();
    }
}

fn trim(store: &ThumbnailStore) {
    match store.trim_developed(DEVELOPED_BUDGET_BYTES) {
        Ok(trimmed) if trimmed.removed > 0 => eprintln!(
            "library: removed {} old developed thumbnails ({} MiB kept)",
            trimmed.removed,
            trimmed.kept_bytes / (1024 * 1024)
        ),
        Ok(_) => {}
        Err(error) => eprintln!("library: could not trim developed thumbnails: {error}"),
    }
}

fn render_loop(
    shared: &Shared,
    store: &ThumbnailStore,
    sender: &Sender<Rendered>,
    notify: Option<&(dyn Fn() + Send + Sync)>,
) {
    loop {
        let (job, cancel, visible) = {
            let mut queue = shared.queue.lock().expect("thumbnail render queue");
            loop {
                match queue.next(Instant::now()) {
                    Next::Closed => return,
                    Next::Job(job, cancel, visible) => break (*job, cancel, visible),
                    Next::Wait(None) => {
                        queue = shared.ready.wait(queue).expect("thumbnail render queue");
                    }
                    Next::Wait(Some(wait)) => {
                        queue = shared
                            .ready
                            .wait_timeout(queue, wait)
                            .expect("thumbnail render queue")
                            .0;
                    }
                }
            }
        };
        let started = Instant::now();
        let priority = if visible {
            on_screen_priority
        } else {
            crate::export::lower_priority
        };
        priority();
        let outcome = make(shared, store, &job, &cancel, visible, priority);
        let trim_now = {
            let mut queue = shared.queue.lock().expect("thumbnail render queue");
            queue.finish(&job.key, job.version.as_ref());
            if matches!(outcome, Outcome::Rendered(_)) {
                queue.writes += 1;
            }
            matches!(outcome, Outcome::Rendered(_)) && queue.writes.is_multiple_of(TRIM_EVERY)
        };
        let (pixels, rendered) = match outcome {
            Outcome::Cancelled => continue,
            Outcome::Cached(pixels) => (Ok(pixels), false),
            Outcome::Rendered(pixels) => (Ok(Some(pixels)), true),
            Outcome::Failed(error) => (Err(error), true),
        };
        let result = Rendered {
            photo: job.photo,
            key: job.key,
            pixels,
            rendered,
            took: started.elapsed(),
        };
        if sender.send(result).is_err() {
            return;
        }
        if let Some(notify) = notify {
            notify();
        }
        if trim_now {
            trim(store);
        }
    }
}

enum Outcome {
    Cached(Option<SharedPixelBuffer<Rgba8Pixel>>),
    Rendered(SharedPixelBuffer<Rgba8Pixel>),
    Cancelled,
    Failed(String),
}

/// Reads `job`'s thumbnail from the cache (only its pixels when the photo
/// is on screen) or renders and stores it.
fn make(
    shared: &Shared,
    store: &ThumbnailStore,
    job: &RenderJob,
    cancel: &AtomicBool,
    visible: bool,
    priority: fn(),
) -> Outcome {
    let entry = developed_entry(&job.cache_key, &job.fingerprint, &job.render_key);
    let remember = || {
        if job.remember
            && let Err(error) = store.remember_developed(&job.photo, &entry)
        {
            eprintln!(
                "library: could not record the developed thumbnail of {}: {error}",
                job.photo.as_str()
            );
        }
    };
    if store.contains_developed(&job.cache_key) {
        remember();
        if !visible {
            return Outcome::Cached(None);
        }
        if let Ok(pixels) = store.load(&entry) {
            let buffer =
                SharedPixelBuffer::clone_from_slice(&pixels.rgba8, pixels.width, pixels.height);
            return Outcome::Cached(Some(buffer));
        }
    }
    let control = RenderControl {
        workers: NonZeroUsize::new(1),
        cancel: Some(cancel),
        worker_start: Some(priority),
        progress: None,
    };
    let mosaic = job
        .mosaic
        .clone()
        .or_else(|| shared.develop_mosaic(&job.photo, cancel));
    if cancel.load(Ordering::Relaxed) {
        return Outcome::Cancelled;
    }
    let decoded = mosaic
        .as_deref()
        .map(|mosaic| render_developed(DevelopedSource::Decoded(mosaic), &job.settings, &control));
    let rendered = match decoded {
        // Decoded under another process (it changed meanwhile): decode.
        None | Some(Err(RenderError::SourceProcess)) => {
            render_developed(DevelopedSource::File(&job.path), &job.settings, &control)
        }
        Some(rendered) => rendered,
    };
    let image = match rendered {
        Ok(image) => image,
        Err(RenderError::Cancelled) => return Outcome::Cancelled,
        Err(error) => return Outcome::Failed(error.to_string()),
    };
    // Rendered with the camera profile as resolved now (#254): when that
    // is not the one the key names (installed or removed meanwhile), the
    // image is shown but not kept under the key.
    let still_keyed = job.settings.resolved_render_key_for(job.camera.as_deref()) == job.render_key;
    if still_keyed {
        match store.write_developed(&job.cache_key, &image) {
            // Shown as cached, so a relaunch shows the very same pixels.
            Ok(_) => {
                remember();
                if let Ok(pixels) = store.load(&entry) {
                    let buffer = SharedPixelBuffer::clone_from_slice(
                        &pixels.rgba8,
                        pixels.width,
                        pixels.height,
                    );
                    return Outcome::Rendered(buffer);
                }
            }
            Err(error) => eprintln!(
                "library: could not cache the developed thumbnail of {}: {error}",
                job.photo.as_str()
            ),
        }
    }
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(image.width(), image.height());
    for (pixel, rgb) in buffer.make_mut_slice().iter_mut().zip(image.pixels()) {
        *pixel = Rgba8Pixel::new(rgb[0], rgb[1], rgb[2], 255);
    }
    Outcome::Rendered(buffer)
}

/// Runs the calling thread at the user-initiated QoS class: a thumbnail on
/// screen that the user just changed. Utility threads can wait seconds on
/// a busy machine.
#[cfg(target_os = "macos")]
pub(super) fn on_screen_priority() {
    // SAFETY: changes only the calling thread's own QoS class; no memory is
    // passed.
    let status = unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INITIATED, 0)
    };
    if status != 0 {
        eprintln!("library: could not set a thumbnail thread's priority ({status})");
    }
}

#[cfg(not(target_os = "macos"))]
pub(super) fn on_screen_priority() {}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(photo: &str, key: &str, eager: bool, not_before: Instant) -> RenderJob {
        RenderJob {
            version: None,
            photo: PhotoId::from_catalog(photo),
            key: key.to_owned(),
            cache_key: key.to_owned(),
            path: PathBuf::new(),
            fingerprint: String::new(),
            settings: DevelopSettings::default(),
            render_key: DevelopSettings::default().render_key(),
            camera: None,
            not_before,
            eager,
            mosaic: None,
            remember: false,
        }
    }

    fn key_of(next: Next) -> String {
        match next {
            Next::Job(job, ..) => job.key,
            _ => panic!("expected a job"),
        }
    }

    /// While embedded thumbnails are being made, only the photos whose
    /// settings just changed render; the others wait to be released.
    #[test]
    fn held_renders_wait_for_the_embedded_thumbnails_but_edits_do_not() {
        let now = Instant::now();
        let mut queue = Queue::default();
        queue.set_visible(["a"].map(PhotoId::from_catalog).into());
        queue.submit(job("a", "a1", false, now));
        queue.submit(job("b", "b1", true, now));
        queue.held = Some(now + HOLD_LIMIT);
        assert_eq!(key_of(queue.next(now)), "b1", "an edit is not held");
        assert!(
            matches!(queue.next(now), Next::Wait(Some(wait)) if wait == HOLD_LIMIT),
            "held, until the hold runs out"
        );
        assert_eq!(key_of(queue.next(now + HOLD_LIMIT)), "a1", "a hold ends");
        queue.submit(job("c", "c1", false, now));
        queue.held = None;
        assert_eq!(key_of(queue.next(now)), "c1");
    }

    #[test]
    fn the_queue_keeps_one_look_per_photo_on_screen_first() {
        let now = Instant::now();
        let mut queue = Queue::default();
        assert!(queue.submit(job("a", "a1", true, now)));
        assert!(queue.submit(job("b", "b1", false, now)));
        assert!(queue.submit(job("c", "c1", true, now)));
        // A newer look replaces the queued one; the same look is merged.
        assert!(queue.submit(job("a", "a2", false, now)));
        assert!(!queue.submit(job("c", "c1", false, now)));
        assert_eq!(queue.pending.len(), 3);
        queue.set_visible(["b"].map(PhotoId::from_catalog).into());
        // "a2" was only asked for by a cell that is gone; "c1" is eager.
        assert_eq!(queue.pending.len(), 2);
        assert_eq!(key_of(queue.next(now)), "b1", "on screen first");
        assert_eq!(key_of(queue.next(now)), "c1");
        assert!(matches!(queue.next(now), Next::Wait(None)));
    }

    #[test]
    fn a_newer_look_cancels_the_render_in_flight_and_debounces() {
        let now = Instant::now();
        let mut queue = Queue::default();
        queue.submit(job("a", "a1", true, now));
        let Next::Job(_, cancel, _) = queue.next(now) else {
            panic!("expected a job");
        };
        assert!(
            !queue.submit(job("a", "a1", true, now)),
            "already rendering"
        );
        let later = now + Duration::from_millis(300);
        assert!(queue.submit(job("a", "a2", true, later)));
        assert!(cancel.load(Ordering::Relaxed), "superseded");
        match queue.next(now) {
            Next::Wait(Some(wait)) => assert_eq!(wait, Duration::from_millis(300)),
            _ => panic!("debounced"),
        }
        assert_eq!(key_of(queue.next(later)), "a2");
        queue.finish("a1", None);
        assert_eq!(queue.in_flight.len(), 1);
        let Next::Job(..) = ({
            queue.submit(job("b", "b1", true, now));
            queue.next(later)
        }) else {
            panic!("expected a job");
        };
        queue.forget(&PhotoId::from_catalog("b"));
        assert!(queue.in_flight[1].cancel.load(Ordering::Relaxed));
    }

    /// A job for the photo open in Develop waits for the mosaic Develop is
    /// decoding rather than decoding the file a second time (#291 review);
    /// a job for another photo, or once Develop moves on, does not wait.
    #[test]
    fn a_job_for_the_photo_in_develop_renders_from_its_mosaic() {
        require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
        let workspace =
            std::env::temp_dir().join(format!("lysarkiv-developed-mosaic-{}", std::process::id()));
        let renderer = DevelopedRenderer::new(ThumbnailStore::new(&workspace.join("cache")), None);
        let (open, other) = (
            PhotoId::from_catalog("open"),
            PhotoId::from_catalog("other"),
        );
        let cancel = AtomicBool::new(false);
        let shared = &renderer.shared;
        assert!(shared.develop_mosaic(&open, &cancel).is_none(), "none open");
        renderer.set_develop_photo(Some(open.clone()));
        let started = Instant::now();
        assert!(shared.develop_mosaic(&other, &cancel).is_none());
        assert!(started.elapsed() < Duration::from_secs(1), "no wait");

        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/raw/pentax-k10d-iso100.pef");
        let camera = raw_loader::RawDecoder.decode(&fixture).expect("decodes");
        let mosaic = Arc::new(MosaicSource::new(camera).expect("a mosaic"));
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| shared.develop_mosaic(&open, &cancel));
            std::thread::sleep(Duration::from_millis(100));
            assert!(!waiting.is_finished(), "waits while Develop decodes");
            renderer.develop_decoded(&open, &mosaic);
            let handed = waiting.join().unwrap().expect("Develop's mosaic");
            assert!(Arc::ptr_eq(&handed, &mosaic));
        });
        std::thread::scope(|scope| {
            renderer.set_develop_photo(Some(other.clone()));
            let waiting = scope.spawn(|| shared.develop_mosaic(&open, &cancel));
            assert!(waiting.join().unwrap().is_none(), "Develop moved on");
            let waiting = scope.spawn(|| shared.develop_mosaic(&other, &cancel));
            std::thread::sleep(Duration::from_millis(50));
            cancel.store(true, Ordering::Relaxed);
            assert!(waiting.join().unwrap().is_none(), "cancelled");
        });
        drop(renderer);
        let _ = std::fs::remove_dir_all(&workspace);
    }

    /// A decode that cannot be interrupted (#234): dropping the renderer
    /// cancels it and returns without waiting.
    #[cfg(unix)]
    #[test]
    fn dropping_the_renderer_does_not_wait_for_a_stuck_decode() {
        use crate::quit::stuck::{DROP_BOUND, StuckFile, settle, time_drop};
        let workspace =
            std::env::temp_dir().join(format!("lysarkiv-developed-stuck-{}", std::process::id()));
        let stuck = StuckFile::at(workspace.join("stuck.RAF"));
        let renderer = DevelopedRenderer::new(ThumbnailStore::new(&workspace.join("cache")), None);
        renderer.set_visible([PhotoId::from_catalog("stuck")].into());
        let mut stuck_job = job("stuck", "stuck-1", true, Instant::now());
        stuck_job.path = stuck.path.clone();
        renderer.request(stuck_job);
        settle(|| !renderer.queue().in_flight.is_empty());
        let shared = Arc::clone(&renderer.shared);
        let took = time_drop(renderer);
        drop(stuck);
        let took = took.expect("dropping the renderer waited for the decode");
        assert!(took < DROP_BOUND, "{took:?}");
        let queue = shared.queue.lock().unwrap();
        assert!(queue.closed);
        assert!(
            queue
                .in_flight
                .iter()
                .all(|flight| flight.cancel.load(Ordering::Relaxed))
        );
        drop(queue);
        let _ = std::fs::remove_dir_all(&workspace);
    }
}
