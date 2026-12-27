//! Making missing thumbnails again.
//!
//! The thumbnail cache lives where the system may empty it (on macOS
//! `~/Library/Caches`), so the catalog can name an embedded (or Lightroom)
//! thumbnail whose file is gone. A [`ThumbnailRebuilder`] reads it again
//! from the original, as a scan does, without walking a folder: first the
//! photos whose tile found the file gone ([`ThumbnailRebuilder::rebuild`]),
//! then the shown photos whose file is gone ([`ThumbnailRebuilder::check`]).
//! It works on as many threads as a scan, at background priority and
//! behind foreground scans, and only for online photos.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use catalog_sqlite::{
    Availability, CacheEntry, FileIdentity, IndexOutcome, Library, LibraryPhoto, PhotoId,
    PreviewKind, PreviewOrigin,
};
use raw_loader::RawDecoder;

use crate::service::{Job, Notify, ScanGate, WorkResult, index_file, set_utility_priority};
use crate::thumbnail::ThumbnailStore;

/// A photo whose embedded or Lightroom thumbnail may need making again.
#[derive(Clone, Debug)]
pub struct ThumbnailRequest {
    id: PhotoId,
    path: PathBuf,
    identity: FileIdentity,
    thumbnail: CacheEntry,
    orientation: Option<u16>,
}

impl ThumbnailRequest {
    /// The request for `photo`, if it is online and has an embedded or
    /// Lightroom thumbnail (a developed one is rendered again instead).
    pub fn of(photo: &LibraryPhoto) -> Option<Self> {
        if photo.availability != Availability::Online {
            return None;
        }
        let thumbnail = photo.thumbnail.clone().filter(|entry| {
            entry.kind == PreviewKind::Thumbnail
                && matches!(
                    entry.origin,
                    PreviewOrigin::Embedded | PreviewOrigin::Lightroom
                )
        })?;
        Some(Self {
            id: photo.id.clone(),
            path: photo.path.clone(),
            identity: photo.identity.clone()?,
            thumbnail,
            orientation: photo.metadata.as_ref().map(|metadata| metadata.orientation),
        })
    }
}

/// What became of a missing thumbnail.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RebuildOutcome {
    /// Its file is there now.
    Made,
    /// The original has none to read (no embedded preview, or a file the
    /// decoder cannot read).
    Unreadable,
    /// It cannot be made now: the photo's drive is away, its file changed
    /// since it was indexed (a scan reads it again), or the cache or the
    /// archive could not be written.
    Later,
}

/// A thumbnail made again, or one that could not be.
#[derive(Clone, Debug)]
pub struct Rebuilt {
    pub photo: PhotoId,
    pub outcome: RebuildOutcome,
    /// The photo with its new thumbnail, when the catalog recorded one.
    pub updated: Option<LibraryPhoto>,
}

#[derive(Default)]
struct State {
    /// Requests by photo, and whether a tile is waiting for each.
    requests: HashMap<PhotoId, (ThumbnailRequest, bool)>,
    urgent: VecDeque<PhotoId>,
    /// May hold photos already taken or made urgent; skipped when popped.
    checks: VecDeque<PhotoId>,
    /// Photos being looked at or made, and whether a tile waits for each.
    working: HashMap<PhotoId, bool>,
    /// Threads serving the queue.
    running: usize,
}

impl State {
    fn pop(&mut self) -> Option<(ThumbnailRequest, bool)> {
        while let Some(id) = self.urgent.pop_front() {
            if let Some(taken) = self.take(id, true) {
                return Some(taken);
            }
        }
        while let Some(id) = self.checks.pop_front() {
            if let Some(taken) = self.take(id, false) {
                return Some(taken);
            }
        }
        None
    }

    fn take(&mut self, id: PhotoId, urgent: bool) -> Option<(ThumbnailRequest, bool)> {
        if self
            .requests
            .get(&id)
            .is_none_or(|(_, queued)| *queued != urgent)
        {
            return None;
        }
        let taken = self.requests.remove(&id)?;
        self.working.insert(id, urgent);
        Some(taken)
    }
}

struct Shared {
    state: Mutex<State>,
    stop: AtomicBool,
    store: ThumbnailStore,
    catalog_path: PathBuf,
    scans: ScanGate,
    notify: Option<Notify>,
    workers: usize,
}

pub struct ThumbnailRebuilder {
    shared: Arc<Shared>,
    sender: Sender<Rebuilt>,
    results: Receiver<Rebuilt>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl ThumbnailRebuilder {
    pub fn new(
        catalog_path: PathBuf,
        store: ThumbnailStore,
        scans: ScanGate,
        notify: Option<Notify>,
    ) -> Self {
        let (sender, results) = mpsc::channel();
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State::default()),
                stop: AtomicBool::new(false),
                store,
                catalog_path,
                scans,
                notify,
                workers: thread::available_parallelism()
                    .map_or(2, usize::from)
                    .saturating_sub(1)
                    .clamp(1, 6),
            }),
            sender,
            results,
            threads: Mutex::new(Vec::new()),
        }
    }

    /// Makes the thumbnail again, before any [`Self::check`]: a tile found
    /// its file gone. Always answered with a [`Rebuilt`].
    pub fn rebuild(&self, request: ThumbnailRequest) {
        let mut state = self.shared.state.lock().expect("rebuild state");
        if let Some(urgent) = state.working.get_mut(&request.id) {
            *urgent = true;
            return;
        }
        let id = request.id.clone();
        match state.requests.get_mut(&id) {
            Some((_, true)) => return,
            Some((_, urgent)) => *urgent = true,
            None => {
                state.requests.insert(id.clone(), (request, true));
            }
        }
        state.urgent.push_back(id);
        self.run(state);
    }

    /// Makes again the thumbnails of these photos whose file is gone,
    /// replacing the photos of an earlier check not taken yet. Answers
    /// only for those it made again or could not.
    pub fn check(&self, requests: impl IntoIterator<Item = ThumbnailRequest>) {
        let mut state = self.shared.state.lock().expect("rebuild state");
        state.requests.retain(|_, (_, urgent)| *urgent);
        state.checks.clear();
        for request in requests {
            if state.working.contains_key(&request.id) || state.requests.contains_key(&request.id) {
                continue;
            }
            state.checks.push_back(request.id.clone());
            state.requests.insert(request.id.clone(), (request, false));
        }
        self.run(state);
    }

    pub fn try_result(&self) -> Option<Rebuilt> {
        self.results.try_recv().ok()
    }

    /// Whether a tile waits for a thumbnail whose file was found gone.
    pub fn making_visible(&self) -> bool {
        let state = self.shared.state.lock().expect("rebuild state");
        state.requests.values().any(|(_, urgent)| *urgent)
            || state.working.values().any(|urgent| *urgent)
    }

    /// Whether nothing is queued or being made.
    pub fn is_idle(&self) -> bool {
        let state = self.shared.state.lock().expect("rebuild state");
        state.requests.is_empty() && state.working.is_empty()
    }

    /// Starts threads, as many as a scan has, for what is queued.
    fn run(&self, mut state: std::sync::MutexGuard<'_, State>) {
        if self.shared.stop.load(Ordering::Acquire) {
            return;
        }
        let wanted = state.requests.len().min(self.shared.workers);
        let start = wanted.saturating_sub(state.running);
        state.running += start;
        drop(state);
        let mut threads = self.threads.lock().expect("rebuild threads");
        threads.retain(|thread| !thread.is_finished());
        for _ in 0..start {
            let shared = Arc::clone(&self.shared);
            let sender = self.sender.clone();
            threads.push(
                thread::Builder::new()
                    .name("library-thumbnail-rebuild".to_owned())
                    .spawn(move || work(&shared, &sender))
                    .expect("spawn thumbnail rebuild thread"),
            );
        }
    }

    /// Drops what is queued and hands the threads over without waiting:
    /// each stops after the photo it is on.
    pub fn stop_threads(&mut self) -> Vec<JoinHandle<()>> {
        self.shared.stop.store(true, Ordering::Release);
        let mut state = self.shared.state.lock().expect("rebuild state");
        state.requests.clear();
        state.urgent.clear();
        state.checks.clear();
        drop(state);
        std::mem::take(&mut *self.threads.lock().expect("rebuild threads"))
    }
}

impl Drop for ThumbnailRebuilder {
    fn drop(&mut self) {
        self.stop_threads();
    }
}

fn work(shared: &Shared, sender: &Sender<Rebuilt>) {
    set_utility_priority();
    let decoder = RawDecoder;
    let mut library = None;
    loop {
        let next = {
            let mut state = shared.state.lock().expect("rebuild state");
            let next = if shared.stop.load(Ordering::Acquire) {
                None
            } else {
                state.pop()
            };
            if next.is_none() {
                state.running -= 1;
            }
            next
        };
        let Some((request, urgent)) = next else {
            return;
        };
        let id = request.id.clone();
        // Looking costs one stat, so it does not wait for scans; only
        // making a thumbnail does.
        let made = if shared.store.contains(&request.thumbnail) {
            None
        } else {
            shared.scans.wait_idle(&shared.stop);
            if shared.stop.load(Ordering::Acquire) {
                return;
            }
            Some(make(shared, &decoder, &mut library, request))
        };
        // A tile may have started waiting for it meanwhile.
        let urgent = shared
            .state
            .lock()
            .expect("rebuild state")
            .working
            .remove(&id)
            .unwrap_or(urgent);
        let rebuilt = made.or_else(|| {
            urgent.then_some(Rebuilt {
                photo: id,
                outcome: RebuildOutcome::Made,
                updated: None,
            })
        });
        if let Some(rebuilt) = rebuilt {
            if sender.send(rebuilt).is_err() {
                return;
            }
            if let Some(notify) = &shared.notify {
                notify();
            }
        }
    }
}

/// Reads the thumbnail again from the original and records it, if the
/// photo still has the file the catalog knows.
fn make(
    shared: &Shared,
    decoder: &RawDecoder,
    library: &mut Option<Library>,
    request: ThumbnailRequest,
) -> Rebuilt {
    let old = request.thumbnail;
    let failed = |outcome| Rebuilt {
        photo: request.id.clone(),
        outcome,
        updated: None,
    };
    let job = Job {
        id: request.id.clone(),
        path: request.path,
        identity: request.identity.clone(),
        previous_thumbnail: Some(old.cache_key.clone()),
        previous_lightroom: old.origin == PreviewOrigin::Lightroom,
        previous_orientation: request.orientation,
        refresh: true,
    };
    let entry = match index_file(decoder, &shared.store, old.storage, None, job) {
        WorkResult::Done { indexed, .. } => match indexed.outcome {
            IndexOutcome::Indexed { thumbnail, .. }
            | IndexOutcome::Unsupported { thumbnail, .. } => thumbnail,
            IndexOutcome::Failed(_) => None,
        },
        WorkResult::Deferred => return failed(RebuildOutcome::Later),
    };
    let Some(entry) = entry else {
        return failed(RebuildOutcome::Unreadable);
    };
    if library.is_none() {
        *library = Library::open(&shared.catalog_path)
            .inspect_err(|error| eprintln!("library: cannot record rebuilt thumbnails: {error}"))
            .ok();
    }
    let recorded = library.as_mut().and_then(|library| {
        library
            .replace_thumbnail(&request.id, &request.identity, &entry)
            .inspect_err(|error| eprintln!("library: cannot record a rebuilt thumbnail: {error}"))
            .ok()
            .flatten()
    });
    let changed_key = entry.cache_key != old.cache_key;
    match recorded {
        Some(photo) => {
            if changed_key {
                shared.store.remove(&old.cache_key);
            }
            Rebuilt {
                photo: request.id,
                outcome: RebuildOutcome::Made,
                updated: Some(photo),
            }
        }
        None => {
            // The file changed since it was indexed: a scan reads it again.
            if changed_key {
                shared.store.remove(&entry.cache_key);
            }
            failed(RebuildOutcome::Later)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use catalog_sqlite::Storage;

    fn request(id: &str) -> ThumbnailRequest {
        ThumbnailRequest {
            id: PhotoId::from_catalog(id),
            path: PathBuf::from(format!("/photos/{id}.raf")),
            identity: FileIdentity {
                byte_size: 1,
                modified_ns: 0,
                change_token: String::new(),
            },
            thumbnail: CacheEntry {
                kind: PreviewKind::Thumbnail,
                storage: Storage::Cache,
                cache_key: id.to_owned(),
                pipeline_version: 1,
                origin: PreviewOrigin::Embedded,
                width: 1,
                height: 1,
                byte_size: 1,
                source_fingerprint: String::new(),
                edit_revision: None,
            },
            orientation: None,
        }
    }

    fn queue(state: &mut State, id: &str, urgent: bool) {
        let id = PhotoId::from_catalog(id);
        if urgent {
            state.urgent.push_back(id.clone());
        } else {
            state.checks.push_back(id.clone());
        }
        let request = request(id.as_str());
        state.requests.insert(id, (request, urgent));
    }

    fn order(state: &mut State) -> Vec<(String, bool)> {
        std::iter::from_fn(|| state.pop())
            .map(|(request, urgent)| (request.id.as_str().to_owned(), urgent))
            .collect()
    }

    /// Tiles waiting for a thumbnail go before the shown photos checked;
    /// a photo checked and then waited for is made once, as urgent.
    #[test]
    fn waiting_tiles_go_first_and_nothing_is_made_twice() {
        let mut state = State::default();
        for id in ["a", "b", "c"] {
            queue(&mut state, id, false);
        }
        state
            .requests
            .get_mut(&PhotoId::from_catalog("b"))
            .unwrap()
            .1 = true;
        state.urgent.push_back(PhotoId::from_catalog("b"));
        queue(&mut state, "d", true);
        assert_eq!(
            order(&mut state),
            [
                ("b".to_owned(), true),
                ("d".to_owned(), true),
                ("a".to_owned(), false),
                ("c".to_owned(), false),
            ]
        );
        assert_eq!(state.working.len(), 4);
    }
}
