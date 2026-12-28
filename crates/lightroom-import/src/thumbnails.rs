//! Thumbnails from Lightroom's previews for photos imported while their
//! volume was not connected (#227 step 5).
//!
//! Such a photo has no file to read, so the grid would show a blank tile
//! until its share mounts. Lightroom kept a preview of it in
//! `Previews.lrdata` beside the `.lrcat`: a background task takes a 512 px
//! thumbnail (origin `lightroom`) from it, and then the reference preview
//! of the photos the volume's preview policy pins.
//!
//! The photos on screen (and a few rows ahead) are made at once, with
//! several threads. The others are made slowly, at background priority on
//! one thread that rests twice as long as it works, so an archive of
//! 100,000 photos does not keep the computer busy for minutes (#518).
//! The indexer replaces the thumbnail with its own when the share mounts.
//! Lightroom's files are only read.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use catalog_sqlite::{
    CacheEntry, CatalogError, Library, LibraryPhoto, LightroomThumbnailWork, PhotoId, PreviewNeed,
    Storage, ThumbnailKeeping, VolumeState,
};
use library_index::{
    BACKGROUND_WORKERS, Notify, THUMBNAIL_LONG_EDGE, ThumbnailStore, set_background_priority,
    set_utility_priority,
};

use crate::previews::{PreviewIndex, extract};
use crate::reference::ensure_reference;

/// Photos a batch takes: small enough that a newly visible tile waits
/// little, large enough that one transaction records many.
const BATCH: usize = 48;

/// Photos nobody is looking at go in smaller batches, so one shown
/// meanwhile waits little.
const BACKGROUND_BATCH: usize = 16;

/// After a batch of photos nobody is looking at, the task rests this many
/// times as long as the batch took.
const REST_FACTOR: u32 = 2;

/// What one batch, or a whole run, did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Made {
    /// The photos given a thumbnail.
    pub recorded: Vec<PhotoId>,
    /// Photos Lightroom has no preview of (never rendered, or its file is
    /// gone).
    pub without_preview: Vec<PhotoId>,
    /// Photos whose preview could not be read, with why.
    pub failed: Vec<(PhotoId, String)>,
    /// The thumbnails' size on disk.
    pub bytes: u64,
}

impl Made {
    fn absorb(&mut self, other: Made) {
        self.recorded.extend(other.recorded);
        self.without_preview.extend(other.without_preview);
        self.failed.extend(other.failed);
        self.bytes += other.bytes;
    }
}

/// Takes thumbnails from Lightroom's previews, reading each catalog's
/// `previews.db` once.
pub struct Extractor {
    workers: usize,
    indexes: HashMap<PathBuf, Arc<PreviewIndex>>,
}

impl Extractor {
    pub fn new(workers: usize) -> Self {
        Self {
            workers: workers.max(1),
            indexes: HashMap::new(),
        }
    }

    /// Forgets the previews read so far (Lightroom may have rendered more).
    pub fn forget_previews(&mut self) {
        self.indexes.clear();
    }

    fn index(&mut self, catalog: &Path) -> Arc<PreviewIndex> {
        self.indexes
            .entry(catalog.to_path_buf())
            .or_insert_with(|| Arc::new(PreviewIndex::read(catalog)))
            .clone()
    }

    /// Makes and records the thumbnails of `work`. A photo that has one by
    /// the time they are recorded keeps it, and the new file is removed.
    pub fn make(
        &mut self,
        library: &mut Library,
        store: &ThumbnailStore,
        work: &[LightroomThumbnailWork],
    ) -> Result<Made, CatalogError> {
        self.make_with(library, store, work, self.workers)
    }

    /// [`Self::make`] with `workers` threads; with one, on this thread.
    pub fn make_with(
        &mut self,
        library: &mut Library,
        store: &ThumbnailStore,
        work: &[LightroomThumbnailWork],
        workers: usize,
    ) -> Result<Made, CatalogError> {
        let durable = library.thumbnail_keeping()? == ThumbnailKeeping::Durable;
        let indexes: Vec<Arc<PreviewIndex>> = work
            .iter()
            .map(|item| self.index(&item.catalog_path))
            .collect();
        let next = AtomicUsize::new(0);
        let results: Mutex<Vec<(usize, Outcome)>> = Mutex::new(Vec::with_capacity(work.len()));
        let make = || {
            loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(item) = work.get(index) else {
                    break;
                };
                let storage = if durable && item.offline_capable {
                    Storage::Durable
                } else {
                    Storage::Cache
                };
                let outcome = thumbnail(store, storage, item, &indexes[index]);
                results
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .push((index, outcome));
            }
        };
        if workers.max(1).min(work.len()) <= 1 {
            make();
        } else {
            thread::scope(|scope| {
                for _ in 0..workers.min(work.len()) {
                    scope.spawn(make);
                }
            });
        }
        let mut results = results
            .into_inner()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        results.sort_by_key(|(index, _)| *index);
        let mut made = Made::default();
        let mut entries = Vec::new();
        for (index, outcome) in results {
            let photo = work[index].photo.clone();
            match outcome {
                Outcome::Made(entry) => entries.push((photo, entry)),
                Outcome::NoPreview => made.without_preview.push(photo),
                Outcome::Failed(why) => made.failed.push((photo, why)),
            }
        }
        let recorded: HashSet<PhotoId> = library
            .set_lightroom_thumbnails(&entries)?
            .into_iter()
            .collect();
        for (photo, entry) in entries {
            if recorded.contains(&photo) {
                made.bytes += entry.byte_size;
                made.recorded.push(photo);
            } else {
                store.remove(&entry.cache_key);
            }
        }
        Ok(made)
    }
}

enum Outcome {
    Made(CacheEntry),
    NoPreview,
    Failed(String),
}

fn thumbnail(
    store: &ThumbnailStore,
    storage: Storage,
    item: &LightroomThumbnailWork,
    index: &PreviewIndex,
) -> Outcome {
    let Some(entry) = index.entry(item.image_id) else {
        return Outcome::NoPreview;
    };
    let Some(source) = entry.locate(&index.folder) else {
        return Outcome::NoPreview;
    };
    let extracted = match extract(
        &source,
        entry.exif_orientation(),
        entry.color_profile.as_deref(),
        THUMBNAIL_LONG_EDGE,
    ) {
        Ok(extracted) => extracted,
        Err(error) => return Outcome::Failed(error.to_string()),
    };
    match store.write_lightroom_thumbnail(storage, &item.photo, &entry.stem(), &extracted.image) {
        Ok(entry) => Outcome::Made(entry),
        Err(error) => Outcome::Failed(error.to_string()),
    }
}

/// The photos imported offline whose reference to take: those the preview
/// policy of their (not connected) volume pins, never indexed, without a
/// reference yet. `skip` are the ones that failed before.
pub fn reference_work(
    library: &Library,
    skip: &HashSet<PhotoId>,
) -> Result<Vec<PhotoId>, CatalogError> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64);
    let mut work = Vec::new();
    for volume in library.volumes()? {
        if volume.state == VolumeState::Online || !volume.kind.offline_capable() {
            continue;
        }
        for candidate in library.preview_candidates(volume.id, now)? {
            if candidate.need != PreviewNeed::Pinned
                || candidate.indexed
                || skip.contains(&candidate.id)
                || library.reference(&candidate.id)?.is_some()
                || library.lightroom_links(&candidate.id)?.is_empty()
            {
                continue;
            }
            work.push(candidate.id);
        }
    }
    Ok(work)
}

/// What a whole run did, for tests and measurements.
#[derive(Clone, Debug, Default)]
pub struct Run {
    pub thumbnails: Made,
    pub thumbnail_time: Duration,
    pub references: u64,
    pub reference_bytes: u64,
    pub references_without: u64,
    pub reference_time: Duration,
}

/// Makes every thumbnail [`Library::lightroom_thumbnail_work`] lists, and
/// with `references` the references [`reference_work`] lists, on this
/// thread (with `workers` for the thumbnails).
pub fn run(
    library: &mut Library,
    store: &ThumbnailStore,
    workers: usize,
    references: bool,
) -> Result<Run, CatalogError> {
    let mut run = Run::default();
    let started = Instant::now();
    let work = library.lightroom_thumbnail_work()?;
    let mut extractor = Extractor::new(workers);
    for batch in work.chunks(BATCH) {
        run.thumbnails
            .absorb(extractor.make(library, store, batch)?);
    }
    run.thumbnail_time = started.elapsed();
    if references {
        let started = Instant::now();
        for photo in reference_work(library, &HashSet::new())? {
            match ensure_reference(library, store, &photo)? {
                Ok(reference) => {
                    run.references += 1;
                    run.reference_bytes += reference.entry.byte_size;
                }
                Err(_) => run.references_without += 1,
            }
        }
        run.reference_time = started.elapsed();
    }
    Ok(run)
}

/// Moves `photos` to the front of `queue`, in their order; the rest keep
/// theirs.
fn prioritize(queue: &mut VecDeque<LightroomThumbnailWork>, photos: &[PhotoId]) {
    let order: HashMap<&PhotoId, usize> = photos
        .iter()
        .enumerate()
        .map(|(index, photo)| (photo, index))
        .collect();
    let (mut first, rest): (Vec<_>, Vec<_>) = queue
        .drain(..)
        .partition(|item| order.contains_key(&item.photo));
    first.sort_by_key(|item| order[&item.photo]);
    queue.extend(first.into_iter().chain(rest));
}

/// The background task's progress, for `ui.inspect`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    /// Whether it is working.
    pub busy: bool,
    /// Thumbnails still to make.
    pub queued: usize,
    pub made: u64,
    pub without_preview: u64,
    pub failed: u64,
    /// References still to take, and taken.
    pub references_queued: usize,
    pub references: u64,
    /// Time spent working since it started.
    pub elapsed_ms: u64,
    pub last_error: Option<String>,
}

enum Command {
    Wake,
    Prioritize(Vec<PhotoId>),
    Stop,
}

/// The background task: one thread with its own catalog connection.
pub struct LightroomThumbnails {
    commands: Sender<Command>,
    updates: Receiver<Vec<LibraryPhoto>>,
    progress: Arc<Mutex<Progress>>,
    thread: Option<JoinHandle<()>>,
}

impl LightroomThumbnails {
    /// Starts the task on `catalog`; it looks for work at once. `notify`
    /// is called when updated photos are ready ([`Self::try_updates`]).
    /// With `references`, it also takes the references the volume's
    /// preview policy pins once every thumbnail is made.
    pub fn start(
        catalog: PathBuf,
        store: ThumbnailStore,
        notify: Option<Notify>,
        references: bool,
    ) -> Self {
        let (commands, receiver) = mpsc::channel();
        let (sender, updates) = mpsc::channel();
        let progress = Arc::new(Mutex::new(Progress::default()));
        let task = Task {
            catalog,
            store,
            notify,
            references,
            commands: receiver,
            updates: sender,
            progress: progress.clone(),
            queue: VecDeque::new(),
            references_queue: VecDeque::new(),
            failed: HashSet::new(),
            urgent: HashSet::new(),
            rest_until: None,
            extractor: Extractor::new(BACKGROUND_WORKERS),
            stopped: false,
            woken: true,
        };
        let thread = thread::Builder::new()
            .name("lightroom-thumbnails".to_owned())
            .spawn(move || task.run())
            .ok();
        Self {
            commands,
            updates,
            progress,
            thread,
        }
    }

    /// Looks for work again (after an import, or a volume going away).
    pub fn wake(&self) {
        let _ = self.commands.send(Command::Wake);
    }

    /// Makes these photos' thumbnails next (the visible ones), in order.
    pub fn prioritize(&self, photos: Vec<PhotoId>) {
        if !photos.is_empty() {
            let _ = self.commands.send(Command::Prioritize(photos));
        }
    }

    /// Photos given a thumbnail since the last call. Their batch progress is
    /// published before the photos become available.
    pub fn try_updates(&self) -> Vec<LibraryPhoto> {
        let mut photos = Vec::new();
        while let Ok(batch) = self.updates.try_recv() {
            photos.extend(batch);
        }
        photos
    }

    pub fn progress(&self) -> Progress {
        self.progress
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Stops after the current batch and waits for the thread.
    pub fn shutdown(&mut self) {
        for thread in self.stop_threads() {
            let _ = thread.join();
        }
    }

    /// Asks the task to stop after the current batch and hands its thread
    /// over without waiting (#234): thumbnails are written atomically and
    /// a batch is recorded in one transaction.
    pub fn stop_threads(&mut self) -> Vec<JoinHandle<()>> {
        let _ = self.commands.send(Command::Stop);
        self.thread.take().into_iter().collect()
    }
}

impl Drop for LightroomThumbnails {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct Task {
    catalog: PathBuf,
    store: ThumbnailStore,
    notify: Option<Notify>,
    references: bool,
    commands: Receiver<Command>,
    updates: Sender<Vec<LibraryPhoto>>,
    progress: Arc<Mutex<Progress>>,
    queue: VecDeque<LightroomThumbnailWork>,
    references_queue: VecDeque<PhotoId>,
    /// Photos whose preview could not be used: not tried again until the
    /// app restarts.
    failed: HashSet<PhotoId>,
    /// The photos the app last said were on screen: made first, at once.
    urgent: HashSet<PhotoId>,
    /// After a batch nobody waited for: no other until then.
    rest_until: Option<Instant>,
    extractor: Extractor,
    stopped: bool,
    woken: bool,
}

impl Task {
    fn run(mut self) {
        let mut library = None;
        while !self.stopped {
            if self.woken {
                self.woken = false;
                if library.is_none() {
                    match Library::open(&self.catalog) {
                        Ok(opened) => library = Some(opened),
                        Err(error) => self.note_error(error.to_string()),
                    }
                }
                if let Some(library) = &library {
                    self.requeue(library);
                }
            }
            let has_work = !self.queue.is_empty() || !self.references_queue.is_empty();
            let wait = if !has_work {
                Duration::from_secs(3600)
            } else if self.urgent_next() {
                Duration::ZERO
            } else {
                self.rest_until.map_or(Duration::ZERO, |until| {
                    until.saturating_duration_since(Instant::now())
                })
            };
            match self.commands.recv_timeout(wait) {
                Ok(command) => {
                    self.handle(command);
                    while let Ok(command) = self.commands.try_recv() {
                        self.handle(command);
                    }
                    continue;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if let (Some(library), true) = (library.as_mut(), has_work) {
                let started = Instant::now();
                let photos = self.step(library);
                self.lock().elapsed_ms += started.elapsed().as_millis() as u64;
                if let Some(photos) = photos {
                    let _ = self.updates.send(photos);
                }
                // The window shows how far the work is, so it hears of
                // every step, the last one too (#518).
                if let Some(notify) = &self.notify {
                    notify();
                }
            }
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Progress> {
        self.progress
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn note_error(&self, error: String) {
        self.lock().last_error = Some(error);
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Wake => {
                self.woken = true;
                self.extractor.forget_previews();
            }
            Command::Stop => self.stopped = true,
            Command::Prioritize(photos) => {
                prioritize(&mut self.queue, &photos);
                self.urgent = photos.into_iter().collect();
            }
        }
    }

    fn requeue(&mut self, library: &Library) {
        match library.lightroom_thumbnail_work() {
            Ok(work) => {
                self.queue = work
                    .into_iter()
                    .filter(|item| !self.failed.contains(&item.photo))
                    .collect();
            }
            Err(error) => self.note_error(error.to_string()),
        }
        self.references_queue.clear();
        if self.references && self.queue.is_empty() {
            self.queue_references(library);
        }
        self.publish_queues();
    }

    fn queue_references(&mut self, library: &Library) {
        match reference_work(library, &self.failed) {
            Ok(work) => self.references_queue = work.into(),
            Err(error) => self.note_error(error.to_string()),
        }
    }

    fn publish_queues(&self) {
        let mut progress = self.lock();
        progress.queued = self.queue.len();
        progress.references_queued = self.references_queue.len();
        progress.busy = !self.queue.is_empty() || !self.references_queue.is_empty();
    }

    /// Whether the next photo is one on screen.
    fn urgent_next(&self) -> bool {
        self.queue
            .front()
            .is_some_and(|item| self.urgent.contains(&item.photo))
    }

    fn step(&mut self, library: &mut Library) -> Option<Vec<LibraryPhoto>> {
        let started = Instant::now();
        let urgent = self.urgent_next();
        if urgent {
            set_utility_priority();
        } else {
            set_background_priority();
        }
        let photos = self.step_at(library, urgent);
        self.rest_until = (!urgent).then(|| Instant::now() + started.elapsed() * REST_FACTOR);
        photos
    }

    fn step_at(&mut self, library: &mut Library, urgent: bool) -> Option<Vec<LibraryPhoto>> {
        if self.queue.is_empty() {
            if let Some(photo) = self.references_queue.pop_front() {
                match ensure_reference(library, &self.store, &photo) {
                    Ok(Ok(_)) => self.lock().references += 1,
                    Ok(Err(_)) => {
                        self.failed.insert(photo);
                    }
                    Err(error) => {
                        self.failed.insert(photo);
                        self.note_error(error.to_string());
                    }
                }
            }
            self.publish_queues();
            return None;
        }
        let (take, workers) = if urgent {
            let shown = self
                .queue
                .iter()
                .take(BATCH)
                .take_while(|item| self.urgent.contains(&item.photo))
                .count();
            (shown, self.extractor.workers)
        } else {
            (self.queue.len().min(BACKGROUND_BATCH), 1)
        };
        let batch: Vec<LightroomThumbnailWork> = self.queue.drain(..take).collect();
        let mut photos = None;
        match self
            .extractor
            .make_with(library, &self.store, &batch, workers)
        {
            Ok(made) => {
                {
                    let mut progress = self.lock();
                    // With the counts, so made and still to make always
                    // add up to the same total while the catalog is read
                    // below.
                    progress.queued = self.queue.len();
                    progress.made += made.recorded.len() as u64;
                    progress.without_preview += made.without_preview.len() as u64;
                    progress.failed += made.failed.len() as u64;
                    if let Some((_, why)) = made.failed.last() {
                        progress.last_error = Some(why.clone());
                    }
                }
                self.failed.extend(made.without_preview);
                self.failed
                    .extend(made.failed.into_iter().map(|(photo, _)| photo));
                if !made.recorded.is_empty() {
                    match library.photos(&made.recorded) {
                        Ok(updated) => photos = Some(updated),
                        Err(error) => self.note_error(error.to_string()),
                    }
                }
            }
            Err(error) => {
                self.failed.extend(batch.into_iter().map(|item| item.photo));
                self.note_error(error.to_string());
            }
        }
        if self.references && self.queue.is_empty() {
            self.queue_references(library);
        }
        self.publish_queues();
        photos
    }
}

#[cfg(test)]
mod tests {
    use catalog_sqlite::VolumeId;

    use super::*;

    #[test]
    fn visible_photos_go_first_in_their_order() {
        let item = |id: &str| LightroomThumbnailWork {
            photo: PhotoId::from_catalog(id.to_owned()),
            catalog_path: PathBuf::from("/x.lrcat"),
            image_id: 1,
            volume: VolumeId::from_catalog(2),
            offline_capable: true,
        };
        let mut queue: VecDeque<_> = ["a", "b", "c", "d", "e"].map(item).into();
        prioritize(
            &mut queue,
            &["d", "zz", "b"].map(|id| PhotoId::from_catalog(id.to_owned())),
        );
        let order: Vec<&str> = queue.iter().map(|item| item.photo.as_str()).collect();
        assert_eq!(order, ["d", "b", "a", "c", "e"]);
    }
}
