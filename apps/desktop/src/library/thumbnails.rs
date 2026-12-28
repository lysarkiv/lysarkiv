//! Off-UI-thread thumbnail decoding.
//!
//! A small pool decodes cached thumbnail JPEGs into pixel buffers. Requests
//! are served newest first and can be narrowed to what is still wanted, so
//! a fast scroll does not leave a queue of tiles that already scrolled away.
//! `slint::Image` is not `Send`; the UI thread wraps the returned buffers.
//!
//! The cache holds the camera's whole frame; a [`Frame`] crops, turns and
//! straightens it like the developed photo (#87) on the decoding thread.
//! Requests and results are keyed by [`image_key`], so a photo framed
//! differently is a different image. Developed thumbnails (#108) are
//! decoded from the same cache as rendered, with no framing.

use std::collections::{HashSet, VecDeque};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

use catalog_sqlite::{CacheEntry, LibraryPhoto, PhotoId, PreviewOrigin};
use develop_pyramid::{Orientation, PreviewImage, frame_preview};
use image_domain::Geometry;
use library_index::ThumbnailStore;
use slint::{Rgba8Pixel, SharedPixelBuffer};

pub type Notify = Arc<dyn Fn() + Send + Sync>;

pub struct Decoded {
    pub photo: PhotoId,
    /// The request's [`image_key`].
    pub key: String,
    pub pixels: Result<SharedPixelBuffer<Rgba8Pixel>, String>,
    /// Whether the cached file does not exist (a developed thumbnail not
    /// rendered yet, or trimmed since).
    pub missing: bool,
    /// For a missing developed thumbnail asked for with
    /// [`ThumbnailLoader::request_with_fallback`], the photo's last one
    /// ([`ThumbnailStore::last_developed`]): its image key and pixels.
    pub fallback: Option<(String, SharedPixelBuffer<Rgba8Pixel>)>,
}

/// The key of a decoded image: the cache entry's, plus the framing, marked
/// when it is a developed thumbnail.
pub fn image_key(entry: &CacheEntry, frame: Option<&Frame>) -> String {
    match entry.origin {
        PreviewOrigin::Developed => format!("{DEVELOPED_PREFIX}{}", entry.cache_key),
        PreviewOrigin::Embedded => Frame::key(frame, &entry.cache_key),
        PreviewOrigin::Lightroom => format!("reference:{}", entry.cache_key),
    }
}

/// Starts the [`image_key`] of every developed thumbnail.
pub const DEVELOPED_PREFIX: &str = "developed:";

/// How a photo's cached (whole-frame, EXIF-oriented) thumbnail is framed
/// to match its developed look: its geometry, with the in-camera aspect as
/// the default crop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub exif: Orientation,
    pub geometry: Geometry,
    pub in_camera_aspect: Option<(u32, u32)>,
}

impl Frame {
    /// `photo`'s framing under `geometry`; `None` when it shows the whole
    /// frame as cached.
    pub fn of(photo: &LibraryPhoto, geometry: Geometry) -> Option<Self> {
        let metadata = photo.metadata.as_ref();
        let frame = Self {
            exif: Orientation::from_exif(metadata.map_or(1, |metadata| metadata.orientation)),
            geometry,
            in_camera_aspect: metadata.and_then(|metadata| metadata.in_camera_aspect),
        };
        let whole = geometry == Geometry::default() && frame.in_camera_aspect.is_none();
        (!whole).then_some(frame)
    }

    /// The decoded image's key: the cache entry's, plus the framing.
    pub fn key(frame: Option<&Self>, cache_key: &str) -> String {
        match frame {
            None => cache_key.to_owned(),
            Some(frame) => format!(
                "{cache_key}|{:?}|{:?}|{:?}",
                frame.exif, frame.geometry, frame.in_camera_aspect
            ),
        }
    }

    fn apply(&self, image: PreviewImage) -> PreviewImage {
        frame_preview(&image, self.exif, self.geometry, self.in_camera_aspect).unwrap_or(image)
    }
}

struct Request {
    photo: PhotoId,
    entry: CacheEntry,
    frame: Option<Frame>,
    key: String,
    fallback: bool,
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
        if self.closed || !self.queued.insert(request.key.clone()) {
            return false;
        }
        self.requests.push_back(request);
        true
    }

    /// The newest request.
    fn pop(&mut self) -> Option<Request> {
        let request = self.requests.pop_back()?;
        self.queued.remove(&request.key);
        Some(request)
    }

    fn retain(&mut self, wanted: &HashSet<String>) {
        self.requests
            .retain(|request| wanted.contains(&request.key));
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

    /// Queues a decode, framed by `frame`, unless the same one is already
    /// queued. Later requests are served first.
    pub fn request(&self, photo: PhotoId, entry: CacheEntry, frame: Option<Frame>) {
        self.push(photo, entry, frame, false);
    }

    /// Queues the decode of a developed thumbnail, `entry`, that the photo
    /// has nothing else to show for (#291): when it is missing, the photo's
    /// last developed thumbnail comes back with the miss.
    pub fn request_with_fallback(&self, photo: PhotoId, entry: CacheEntry) {
        self.push(photo, entry, None, true);
    }

    fn push(&self, photo: PhotoId, entry: CacheEntry, frame: Option<Frame>, fallback: bool) {
        let key = image_key(&entry, frame.as_ref());
        let pushed = self
            .shared
            .queue
            .lock()
            .expect("thumbnail queue")
            .push(Request {
                photo,
                entry,
                frame,
                key,
                fallback,
            });
        if pushed {
            self.shared.ready.notify_one();
        }
    }

    /// Drops queued (not yet started) requests whose key is not in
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

impl ThumbnailLoader {
    /// Closes the queue and hands the threads over without waiting (#234).
    /// They only read cached files, so they may be left running: each
    /// stops after the file it is reading.
    pub fn stop_threads(&mut self) -> Vec<JoinHandle<()>> {
        {
            let mut queue = self.shared.queue.lock().expect("thumbnail queue");
            queue.closed = true;
            queue.requests.clear();
        }
        self.shared.ready.notify_all();
        std::mem::take(&mut self.threads)
    }
}

impl Drop for ThumbnailLoader {
    /// Returns at once; see [`Self::stop_threads`].
    fn drop(&mut self) {
        self.stop_threads();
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
        let loaded = store.load(&request.entry);
        if shared.queue.lock().expect("thumbnail queue").closed {
            return;
        }
        let missing = loaded
            .as_ref()
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
        let pixels = loaded.map_err(|error| error.to_string()).map(|pixels| {
            let image = PreviewImage {
                width: pixels.width,
                height: pixels.height,
                rgba8: pixels.rgba8,
            };
            let image = match &request.frame {
                Some(frame) => frame.apply(image),
                None => image,
            };
            SharedPixelBuffer::clone_from_slice(&image.rgba8, image.width, image.height)
        });
        let fallback = (missing && request.fallback)
            .then(|| store.last_developed(&request.photo))
            .flatten()
            .filter(|last| last.cache_key != request.entry.cache_key)
            .and_then(|last| {
                let pixels = store.load(&last).ok()?;
                let buffer =
                    SharedPixelBuffer::clone_from_slice(&pixels.rgba8, pixels.width, pixels.height);
                Some((image_key(&last, None), buffer))
            });
        let decoded = Decoded {
            photo: request.photo,
            key: request.key,
            pixels,
            missing,
            fallback,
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
    use catalog_sqlite::PreviewKind;
    use std::time::{Duration, Instant};

    fn entry(key: &str) -> CacheEntry {
        CacheEntry {
            kind: PreviewKind::Thumbnail,
            storage: catalog_sqlite::Storage::Cache,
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

    /// A cached file that cannot be read (#234): dropping the loader
    /// returns without waiting, and the worker sends nothing after.
    #[cfg(unix)]
    #[test]
    fn dropping_the_loader_does_not_wait_for_a_stuck_read() {
        use crate::quit::stuck::{DROP_BOUND, StuckFile, settle, time_drop};
        let workspace =
            std::env::temp_dir().join(format!("lysarkiv-thumbnails-stuck-{}", std::process::id()));
        let store = ThumbnailStore::new(&workspace);
        let key = "cd".repeat(32);
        let stuck = StuckFile::at(store.path(&key));
        let loader = ThumbnailLoader::new(store, 1, None);
        loader.request(PhotoId::from_catalog("stuck"), entry(&key), None);
        settle(|| loader.shared.queue.lock().unwrap().in_flight > 0);
        let took = time_drop(loader);
        drop(stuck);
        let took = took.expect("dropping the loader waited for the read");
        assert!(took < DROP_BOUND, "{took:?}");
        let _ = std::fs::remove_dir_all(&workspace);
    }

    /// A missing developed thumbnail asked for with its fallback comes back
    /// with the photo's last one (#291 review); without, it does not.
    #[test]
    fn a_missing_developed_thumbnail_brings_back_the_last_one() {
        let workspace =
            std::env::temp_dir().join(format!("desktop-thumbnails-last-{}", std::process::id()));
        let store = ThumbnailStore::new(&workspace);
        let photo = PhotoId::from_catalog("photo");
        let developed = |key: &str| CacheEntry {
            origin: PreviewOrigin::Developed,
            ..entry(key)
        };
        let (old, new) = ("ab".repeat(32), "cd".repeat(32));
        store
            .write_developed(&old, &image::RgbImage::new(3, 2))
            .unwrap();
        store.remember_developed(&photo, &developed(&old)).unwrap();
        let loader = ThumbnailLoader::new(store, 1, None);
        let next = || {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if let Some(result) = loader.try_result() {
                    return result;
                }
                assert!(Instant::now() < deadline, "no result");
                thread::sleep(Duration::from_millis(5));
            }
        };
        loader.request_with_fallback(photo.clone(), developed(&new));
        let result = next();
        assert!(result.missing);
        let (key, pixels) = result.fallback.expect("the last one");
        assert_eq!(key, format!("{DEVELOPED_PREFIX}{old}"));
        assert_eq!((pixels.width(), pixels.height()), (3, 2));
        loader.request(photo, developed(&new), None);
        let result = next();
        assert!(result.missing && result.fallback.is_none());
        let _ = std::fs::remove_dir_all(&workspace);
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
        loader.request(photo.clone(), entry(&key), None);
        loader.request(photo.clone(), entry(&key), None);
        loader.request(photo.clone(), entry("missing"), None);
        let mut results = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while results.len() < 2 && Instant::now() < deadline {
            match loader.try_result() {
                Some(result) => results.push(result),
                None => thread::sleep(Duration::from_millis(5)),
            }
        }
        assert_eq!(results.len(), 2, "duplicate request was coalesced");
        let ok = results.iter().find(|result| result.key == key).unwrap();
        let pixels = ok.pixels.as_ref().expect("decoded");
        assert_eq!((pixels.width(), pixels.height()), (2, 1));
        let missing = results.iter().find(|result| result.key == "missing");
        assert!(missing.unwrap().pixels.is_err());
        assert!(missing.unwrap().missing);
        assert!(!ok.missing);
        thread::sleep(Duration::from_millis(20));
        assert!(loader.is_idle());
        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[test]
    fn the_queue_serves_newest_first_coalesces_and_narrows() {
        let request = |key: &str| Request {
            photo: PhotoId::from_catalog(key),
            entry: entry(key),
            frame: None,
            key: key.to_owned(),
            fallback: false,
        };
        let mut queue = Queue::default();
        for key in ["a", "b", "c", "d"] {
            assert!(queue.push(request(key)));
        }
        assert!(!queue.push(request("b")), "already queued");
        assert_eq!(queue.pop().unwrap().key, "d");
        assert!(queue.push(request("d")), "requeued after it started");
        let wanted: HashSet<String> = ["b".to_owned(), "d".to_owned()].into();
        queue.retain(&wanted);
        let keys: Vec<_> = std::iter::from_fn(|| queue.pop())
            .map(|request| request.key)
            .collect();
        assert_eq!(keys, ["d", "b"]);
        assert!(queue.queued.is_empty());
        queue.closed = true;
        assert!(!queue.push(request("e")));
    }

    /// The cache holds the whole frame; a framed request crops it (here to
    /// the in-camera 1:1 aspect, then a quarter turn of a 1:2 user crop),
    /// and each framing is its own image.
    #[test]
    fn framed_requests_crop_and_turn_the_cached_frame() {
        let workspace = std::env::temp_dir().join(format!("desktop-framed-{}", std::process::id()));
        let store = ThumbnailStore::new(&workspace);
        let key = "cd".repeat(32);
        let path = store.path(&key);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        image::RgbImage::from_pixel(80, 60, image::Rgb([90, 120, 150]))
            .save_with_format(&path, image::ImageFormat::Jpeg)
            .unwrap();

        let loader = ThumbnailLoader::new(store, 1, None);
        let photo = PhotoId::from_catalog("photo");
        let square = Frame {
            exif: Orientation::NORMAL,
            geometry: Geometry::default(),
            in_camera_aspect: Some((1, 1)),
        };
        let turned = Frame {
            geometry: Geometry {
                crop: Some(image_domain::CropRect::new(0.0, 0.0, 0.5, 0.5)),
                quarter_turns: 1,
                ..Geometry::default()
            },
            ..square
        };
        let keys = [
            Frame::key(None, &key),
            Frame::key(Some(&square), &key),
            Frame::key(Some(&turned), &key),
        ];
        assert_eq!(keys.iter().collect::<HashSet<_>>().len(), 3);
        for frame in [None, Some(square), Some(turned)] {
            loader.request(photo.clone(), entry(&key), frame);
        }
        let mut sizes = std::collections::HashMap::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while sizes.len() < 3 && Instant::now() < deadline {
            match loader.try_result() {
                Some(result) => {
                    let pixels = result.pixels.expect("decoded");
                    sizes.insert(result.key, (pixels.width(), pixels.height()));
                }
                None => thread::sleep(Duration::from_millis(5)),
            }
        }
        assert_eq!(sizes[&keys[0]], (80, 60));
        assert_eq!(sizes[&keys[1]], (60, 60));
        // Turned a quarter (60 × 80), then half of that each way.
        assert_eq!(sizes[&keys[2]], (30, 40));
        let _ = std::fs::remove_dir_all(&workspace);
    }
}
