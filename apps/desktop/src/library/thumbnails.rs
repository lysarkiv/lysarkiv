//! Off-UI-thread thumbnail decoding.
//!
//! A small pool decodes cached thumbnail JPEGs into pixel buffers. Requests
//! are served newest first and can be narrowed to what is still wanted, so
//! a fast scroll does not leave a queue of tiles that already scrolled away.
//! `slint::Image` is not `Send`; the UI thread wraps the returned buffers.

use std::collections::{HashSet, VecDeque};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

use catalog_sqlite::{CacheEntry, PhotoId};
use library_index::ThumbnailStore;
use slint::{Rgba8Pixel, SharedPixelBuffer};

pub type Notify = Arc<dyn Fn() + Send + Sync>;

pub struct Decoded {
    pub photo: PhotoId,
    pub cache_key: String,
    pub pixels: Result<SharedPixelBuffer<Rgba8Pixel>, String>,
}

struct Request {
    photo: PhotoId,
    entry: CacheEntry,
}

#[derive(Default)]
struct Queue {
    requests: VecDeque<Request>,
    queued: HashSet<String>,
    in_flight: usize,
    closed: bool,
}

impl Queue {
    /// Queues a request unless its cache entry is already queued.
    fn push(&mut self, request: Request) -> bool {
        if self.closed || !self.queued.insert(request.entry.cache_key.clone()) {
            return false;
        }
        self.requests.push_back(request);
        true
    }

    /// The newest request.
    fn pop(&mut self) -> Option<Request> {
        let request = self.requests.pop_back()?;
        self.queued.remove(&request.entry.cache_key);
        Some(request)
    }

    fn retain(&mut self, wanted: &HashSet<String>) {
        self.requests
            .retain(|request| wanted.contains(&request.entry.cache_key));
        self.queued.retain(|key| wanted.contains(key));
    }
}

struct Shared {
    queue: Mutex<Queue>,
    ready: Condvar,
}

pub struct ThumbnailLoader {
    shared: Arc<Shared>,
    results: Receiver<Decoded>,
    threads: Vec<JoinHandle<()>>,
}

impl ThumbnailLoader {
    pub fn new(store: ThumbnailStore, workers: usize, notify: Option<Notify>) -> Self {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue::default()),
            ready: Condvar::new(),
        });
        let (sender, results) = mpsc::channel();
        let threads = (0..workers.max(1))
            .map(|worker| {
                let shared = Arc::clone(&shared);
                let sender = sender.clone();
                let store = store.clone();
                let notify = notify.clone();
                thread::Builder::new()
                    .name(format!("library-thumbnail-{worker}"))
                    .spawn(move || decode_loop(&shared, &store, &sender, notify.as_deref()))
                    .expect("spawn thumbnail decoder")
            })
            .collect();
        Self {
            shared,
            results,
            threads,
        }
    }

    /// Queues a decode unless the same cache entry is already queued. Later
    /// requests are served first.
    pub fn request(&self, photo: PhotoId, entry: CacheEntry) {
        let pushed = self
            .shared
            .queue
            .lock()
            .expect("thumbnail queue")
            .push(Request { photo, entry });
        if pushed {
            self.shared.ready.notify_one();
        }
    }

    /// Drops queued (not yet started) requests whose cache key is not in
    /// `wanted`.
    pub fn retain(&self, wanted: &HashSet<String>) {
        self.shared
            .queue
            .lock()
            .expect("thumbnail queue")
            .retain(wanted);
    }

    pub fn try_result(&self) -> Option<Decoded> {
        self.results.try_recv().ok()
    }

    /// Whether nothing is queued or being decoded.
    pub fn is_idle(&self) -> bool {
        let queue = self.shared.queue.lock().expect("thumbnail queue");
        queue.requests.is_empty() && queue.in_flight == 0
    }
}

impl Drop for ThumbnailLoader {
    fn drop(&mut self) {
        {
            let mut queue = self.shared.queue.lock().expect("thumbnail queue");
            queue.closed = true;
            queue.requests.clear();
        }
        self.shared.ready.notify_all();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

fn decode_loop(
    shared: &Shared,
    store: &ThumbnailStore,
    sender: &Sender<Decoded>,
    notify: Option<&(dyn Fn() + Send + Sync)>,
) {
    loop {
        let request = {
            let mut queue = shared.queue.lock().expect("thumbnail queue");
            loop {
                if queue.closed {
                    return;
                }
                if let Some(request) = queue.pop() {
                    queue.in_flight += 1;
                    break request;
                }
                queue = shared.ready.wait(queue).expect("thumbnail queue");
            }
        };
        let pixels = store
            .load(&request.entry)
            .map_err(|error| error.to_string())
            .map(|pixels| {
                SharedPixelBuffer::clone_from_slice(&pixels.rgba8, pixels.width, pixels.height)
            });
        let decoded = Decoded {
            photo: request.photo,
            cache_key: request.entry.cache_key,
            pixels,
        };
        let sent = sender.send(decoded).is_ok();
        shared.queue.lock().expect("thumbnail queue").in_flight -= 1;
        if !sent {
            return;
        }
        if let Some(notify) = notify {
            notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use catalog_sqlite::{PreviewKind, PreviewOrigin};
    use std::time::{Duration, Instant};

    fn entry(key: &str) -> CacheEntry {
        CacheEntry {
            kind: PreviewKind::Thumbnail,
            cache_key: key.to_owned(),
            pipeline_version: 1,
            origin: PreviewOrigin::Embedded,
            width: 2,
            height: 1,
            byte_size: 0,
            source_fingerprint: String::new(),
            edit_revision: None,
        }
    }

    #[test]
    fn decodes_off_thread_and_reports_missing_files() {
        let workspace =
            std::env::temp_dir().join(format!("desktop-thumbnails-{}", std::process::id()));
        let store = ThumbnailStore::new(&workspace);
        let key = "ab".repeat(32);
        let path = store.path(&key);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
            .encode(
                &[255, 0, 0, 0, 0, 255],
                2,
                1,
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
        std::fs::write(&path, jpeg).unwrap();

        let loader = ThumbnailLoader::new(store, 2, None);
        let photo = PhotoId::from_catalog("photo");
        loader.request(photo.clone(), entry(&key));
        loader.request(photo.clone(), entry(&key));
        loader.request(photo.clone(), entry("missing"));
        let mut results = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while results.len() < 2 && Instant::now() < deadline {
            match loader.try_result() {
                Some(result) => results.push(result),
                None => thread::sleep(Duration::from_millis(5)),
            }
        }
        assert_eq!(results.len(), 2, "duplicate request was coalesced");
        let ok = results
            .iter()
            .find(|result| result.cache_key == key)
            .unwrap();
        let pixels = ok.pixels.as_ref().expect("decoded");
        assert_eq!((pixels.width(), pixels.height()), (2, 1));
        let missing = results.iter().find(|result| result.cache_key == "missing");
        assert!(missing.unwrap().pixels.is_err());
        thread::sleep(Duration::from_millis(20));
        assert!(loader.is_idle());
        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[test]
    fn the_queue_serves_newest_first_coalesces_and_narrows() {
        let request = |key: &str| Request {
            photo: PhotoId::from_catalog(key),
            entry: entry(key),
        };
        let mut queue = Queue::default();
        for key in ["a", "b", "c", "d"] {
            assert!(queue.push(request(key)));
        }
        assert!(!queue.push(request("b")), "already queued");
        assert_eq!(queue.pop().unwrap().entry.cache_key, "d");
        assert!(queue.push(request("d")), "requeued after it started");
        let wanted: HashSet<String> = ["b".to_owned(), "d".to_owned()].into();
        queue.retain(&wanted);
        let keys: Vec<_> = std::iter::from_fn(|| queue.pop())
            .map(|request| request.entry.cache_key)
            .collect();
        assert_eq!(keys, ["d", "b"]);
        assert!(queue.queued.is_empty());
        queue.closed = true;
        assert!(!queue.push(request("e")));
    }
}
