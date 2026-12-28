//! Stand-ins for fast stepping (#52): a RAW file's embedded camera preview,
//! oriented for display and bounded in size, decoded off the UI thread.
//!
//! A stand-in is shown the moment the user steps to a photo and is replaced
//! by the developed draft, then by settled tiles. It is display-referred
//! camera output, never a develop result, and is not edited, but it is
//! framed like the photo (#87): its crop (or the in-camera aspect crop),
//! turns, flip and straighten, so the developed result does not jump.
//!
//! [`StandinLoader`] runs one worker. Each [`StandinLoader::request`]
//! replaces the queue (most important first), so photos the user has
//! already stepped past are dropped before they are decoded.
//!
//! With a [`StandinStore`] (#227, step 3), a photo's offline preview is
//! read first, so stepping through photos on a share is instant for those
//! that have one, and photos whose share is away still show; and each
//! embedded preview read from a file is handed to the store, which may
//! keep it as the photo's viewed offline preview.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use develop_pyramid::{Orientation, PreviewImage, frame_preview};
use image_domain::Geometry;
use raw_loader::{InspectOptions, RawDecoder};

pub const STANDIN_THREAD_NAME: &str = "develop-standin";
/// Long edge of a stand-in: enough to fill a large viewport at Fit without
/// holding a full-size camera JPEG (a 4000x3000 GFX preview is 48 MB as
/// RGBA8; at this size it is 12 MB).
pub const STANDIN_LONG_EDGE: u32 = 2048;

/// A stand-in to prepare: a photo and its committed geometry.
#[derive(Clone, Debug, PartialEq)]
pub struct StandinRequest {
    pub path: PathBuf,
    pub geometry: Geometry,
    pub version: Option<String>,
    /// Only the photo's saved preview will do (an edited photo, whose
    /// embedded preview would show it unedited, #526): the file is not
    /// read.
    pub stored_only: bool,
    /// A digest of the photo's edits when asked for, if the caller knows
    /// them: a stand-in kept under other edits is outdated (#526). Not
    /// read here; it comes back with the result.
    pub look: Option<u64>,
}

impl StandinRequest {
    pub fn new(path: PathBuf, geometry: Geometry) -> Self {
        Self {
            path,
            geometry,
            version: None,
            stored_only: false,
            look: None,
        }
    }

    pub fn with_look(mut self, look: Option<u64>) -> Self {
        self.look = look;
        self
    }

    pub fn stored_only(mut self) -> Self {
        self.stored_only = true;
        self
    }

    pub fn with_version(mut self, version: Option<&str>) -> Self {
        self.version = version.map(str::to_owned);
        self
    }
}

/// An embedded preview in display orientation, framed by `geometry`.
#[derive(Clone, Debug, PartialEq)]
pub struct Standin {
    pub path: PathBuf,
    pub version: Option<String>,
    /// The geometry it is framed with.
    pub geometry: Geometry,
    pub width: u32,
    pub height: u32,
    /// Tightly packed RGBA8 (opaque), row-major.
    pub rgba8: Vec<u8>,
    /// Read, decode, orient and downscale time.
    pub decoded_in: Duration,
    /// Where it came from.
    pub origin: StandinOrigin,
    /// The request's [`StandinRequest::look`].
    pub look: Option<u64>,
}

/// Where a stand-in came from.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum StandinOrigin {
    /// The RAW file's embedded preview.
    #[default]
    Embedded,
    /// The photo's offline preview, made from the embedded preview.
    OfflinePreview,
    /// The photo's offline preview rendered with its develop settings.
    DevelopedPreview,
    /// The Library's thumbnail: the original is offline and has no offline
    /// preview.
    Thumbnail,
}

/// A photo's stored offline preview, decoded.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredStandin {
    /// In display orientation.
    pub image: PreviewImage,
    /// Already framed with the photo's geometry (a developed preview);
    /// otherwise it is framed like an embedded preview.
    pub framed: bool,
    /// The photo's EXIF orientation and in-camera aspect, for framing.
    pub orientation: Orientation,
    pub in_camera_aspect: Option<(u32, u32)>,
    pub origin: StandinOrigin,
}

/// The offline previews, as the stand-in loader sees them. Called on the
/// loader's thread.
pub trait StandinStore: Send + Sync {
    /// The stored preview to show for `path` instead of reading the file,
    /// if there is a suitable one.
    fn stored(&self, path: &Path) -> Option<StoredStandin>;

    fn stored_version(&self, _path: &Path, _version: &str) -> Option<StoredStandin> {
        None
    }

    /// The embedded preview just read from `path` (display orientation,
    /// unframed, bounded), which may become its viewed offline preview.
    fn captured(&self, path: &Path, oriented: &PreviewImage);
}

impl Standin {
    pub fn bytes(&self) -> u64 {
        self.rgba8.len() as u64
    }
}

/// A finished stand-in job.
#[derive(Debug)]
pub enum StandinResult {
    Ready(Standin),
    /// The file has no usable embedded preview, or could not be read.
    Unavailable {
        path: PathBuf,
        version: Option<String>,
        geometry: Geometry,
        reason: String,
        /// Only a saved preview was asked for, and there is none yet: one
        /// may be made later (#526).
        stored_only: bool,
    },
}

impl StandinResult {
    pub fn path(&self) -> &Path {
        match self {
            Self::Ready(standin) => &standin.path,
            Self::Unavailable { path, .. } => path,
        }
    }
}

/// Reads the embedded preview of `path`, orients and bounds it, and frames
/// it with `geometry` (the in-camera aspect being the default crop).
pub fn load_standin(path: &Path, geometry: Geometry, long_edge: u32) -> StandinResult {
    load_standin_from(None, path, geometry, long_edge)
}

/// [`load_standin`], reading `store`'s offline preview first and handing
/// it what was read from the file.
pub fn load_standin_from(
    store: Option<&dyn StandinStore>,
    path: &Path,
    geometry: Geometry,
    long_edge: u32,
) -> StandinResult {
    load_request(
        store,
        &StandinRequest::new(path.to_path_buf(), geometry),
        long_edge,
    )
}

fn load_request(
    store: Option<&dyn StandinStore>,
    request: &StandinRequest,
    long_edge: u32,
) -> StandinResult {
    let path = &request.path;
    let geometry = request.geometry;
    let started = Instant::now();
    if let Some(stored) = store.and_then(|store| match request.version.as_deref() {
        Some(version) => store.stored_version(path, version),
        None => store.stored(path),
    }) {
        let image = bound_rgba(stored.image, long_edge);
        let framed = if stored.framed {
            image
        } else {
            frame_preview(
                &image,
                stored.orientation,
                geometry,
                stored.in_camera_aspect,
            )
            .unwrap_or(image)
        };
        return StandinResult::Ready(Standin {
            path: path.to_path_buf(),
            version: request.version.clone(),
            geometry,
            width: framed.width,
            height: framed.height,
            rgba8: framed.rgba8,
            decoded_in: started.elapsed(),
            origin: stored.origin,
            look: request.look,
        });
    }
    if request.stored_only {
        return StandinResult::Unavailable {
            path: path.to_path_buf(),
            version: request.version.clone(),
            geometry,
            reason: "no saved preview".to_owned(),
            stored_only: true,
        };
    }
    let inspected = RawDecoder
        .inspect(
            path,
            InspectOptions {
                embedded_preview: true,
            },
        )
        .map_err(|error| error.to_string())
        .and_then(|inspection| match inspection.preview {
            Some(preview) => Ok((
                preview,
                inspection.capture.orientation,
                inspection.capture.in_camera_aspect,
            )),
            None => Err("no embedded preview".to_owned()),
        });
    // A file the decoder refuses may still carry a preview (#282).
    let read = inspected.or_else(|reason| {
        RawDecoder
            .unsupported_preview(path)
            .map(|(preview, orientation)| (preview, orientation, None))
            .ok_or(reason)
    });
    let (preview, orientation, in_camera_aspect) = match read {
        Ok(read) => read,
        Err(reason) => {
            return StandinResult::Unavailable {
                path: path.to_path_buf(),
                version: request.version.clone(),
                geometry,
                reason,
                stored_only: false,
            };
        }
    };
    let orientation = Orientation::from_exif(orientation.exif_value());
    let dimensions = preview.dimensions();
    let (width, height, rgba8) = orient_and_bound(
        (dimensions.width(), dimensions.height()),
        preview.rgb8(),
        orientation,
        long_edge,
    );
    let oriented = PreviewImage {
        width,
        height,
        rgba8,
    };
    if let Some(store) = store {
        store.captured(path, &oriented);
    }
    let aspect =
        in_camera_aspect.map(|aspect| (u32::from(aspect.width()), u32::from(aspect.height())));
    let framed = frame_preview(&oriented, orientation, geometry, aspect).unwrap_or(oriented);
    StandinResult::Ready(Standin {
        path: path.to_path_buf(),
        version: request.version.clone(),
        geometry,
        width: framed.width,
        height: framed.height,
        rgba8: framed.rgba8,
        decoded_in: started.elapsed(),
        origin: StandinOrigin::Embedded,
        look: request.look,
    })
}

/// Box-reduces `image` by the smallest integer factor that brings its long
/// edge within `long_edge`.
fn bound_rgba(image: PreviewImage, long_edge: u32) -> PreviewImage {
    let (width, height) = (image.width.max(1), image.height.max(1));
    let factor = width.max(height).div_ceil(long_edge.max(1)).max(1);
    if factor == 1 || image.rgba8.len() != width as usize * height as usize * 4 {
        return image;
    }
    let (reduced_width, reduced_height) = ((width / factor).max(1), (height / factor).max(1));
    let mut reduced = vec![255_u8; reduced_width as usize * reduced_height as usize * 4];
    let samples = factor * factor;
    for y in 0..reduced_height {
        for x in 0..reduced_width {
            let mut sum = [0_u32; 3];
            for sy in 0..factor {
                let row = ((y * factor + sy).min(height - 1) * width) as usize;
                for sx in 0..factor {
                    let at = (row + (x * factor + sx).min(width - 1) as usize) * 4;
                    for (channel, total) in sum.iter_mut().enumerate() {
                        *total += u32::from(image.rgba8[at + channel]);
                    }
                }
            }
            let at = ((y * reduced_width + x) * 4) as usize;
            for (channel, total) in sum.into_iter().enumerate() {
                reduced[at + channel] = ((total + samples / 2) / samples) as u8;
            }
        }
    }
    PreviewImage {
        width: reduced_width,
        height: reduced_height,
        rgba8: reduced,
    }
}

/// Box-reduces packed RGB8 `rgb` of stored size `(width, height)` by the
/// smallest integer factor that brings its long edge within `long_edge`,
/// then applies `orientation`. Returns the displayed width, height and
/// RGBA8 pixels.
pub fn orient_and_bound(
    (width, height): (u32, u32),
    rgb: &[u8],
    orientation: Orientation,
    long_edge: u32,
) -> (u32, u32, Vec<u8>) {
    assert_eq!(rgb.len(), width as usize * height as usize * 3);
    let factor = width.max(height).div_ceil(long_edge.max(1)).max(1);
    let (reduced_width, reduced_height) = (width / factor, height / factor);
    let (reduced_width, reduced_height) = (reduced_width.max(1), reduced_height.max(1));
    let mut reduced = vec![0_u8; reduced_width as usize * reduced_height as usize * 3];
    let samples = factor * factor;
    for y in 0..reduced_height {
        for x in 0..reduced_width {
            let mut sum = [0_u32; 3];
            for sy in 0..factor {
                let row = ((y * factor + sy).min(height - 1) * width) as usize;
                for sx in 0..factor {
                    let at = (row + (x * factor + sx).min(width - 1) as usize) * 3;
                    for (channel, total) in sum.iter_mut().enumerate() {
                        *total += u32::from(rgb[at + channel]);
                    }
                }
            }
            let at = ((y * reduced_width + x) * 3) as usize;
            for (channel, total) in sum.into_iter().enumerate() {
                reduced[at + channel] = ((total + samples / 2) / samples) as u8;
            }
        }
    }
    let stored = (reduced_width, reduced_height);
    let (shown_width, shown_height) = orientation.displayed_size(stored);
    let stored_f = (f64::from(stored.0), f64::from(stored.1));
    let mut rgba = vec![255_u8; shown_width as usize * shown_height as usize * 4];
    for y in 0..shown_height {
        for x in 0..shown_width {
            let (sx, sy) =
                orientation.to_stored((f64::from(x) + 0.5, f64::from(y) + 0.5), stored_f);
            let sx = (sx.floor() as u32).min(stored.0 - 1);
            let sy = (sy.floor() as u32).min(stored.1 - 1);
            let from = ((sy * stored.0 + sx) * 3) as usize;
            let to = ((y * shown_width + x) * 4) as usize;
            rgba[to..to + 3].copy_from_slice(&reduced[from..from + 3]);
        }
    }
    (shown_width, shown_height, rgba)
}

struct Queue {
    pending: VecDeque<StandinRequest>,
    shutdown: bool,
}

/// One background worker that decodes stand-ins in request order.
pub struct StandinLoader {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    results: Receiver<StandinResult>,
    worker: Option<JoinHandle<()>>,
}

impl StandinLoader {
    /// Starts the worker. `notify` is called after each result (for
    /// example to wake an event loop).
    pub fn new(
        long_edge: u32,
        notify: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> std::io::Result<Self> {
        Self::with_store(long_edge, notify, None)
    }

    /// [`Self::new`], reading offline previews from `store` first.
    pub fn with_store(
        long_edge: u32,
        notify: Option<Arc<dyn Fn() + Send + Sync>>,
        store: Option<Arc<dyn StandinStore>>,
    ) -> std::io::Result<Self> {
        let queue = Arc::new((
            Mutex::new(Queue {
                pending: VecDeque::new(),
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let (sender, results) = mpsc::channel();
        let worker_queue = Arc::clone(&queue);
        let worker = thread::Builder::new()
            .name(STANDIN_THREAD_NAME.into())
            .spawn(move || {
                work(
                    &worker_queue,
                    &sender,
                    long_edge,
                    notify.as_deref(),
                    store.as_deref(),
                );
            })?;
        Ok(Self {
            queue,
            results,
            worker: Some(worker),
        })
    }

    /// Replaces the queue with `requests`, most important first. A job
    /// already being decoded finishes.
    pub fn request(&self, requests: impl IntoIterator<Item = StandinRequest>) {
        let (lock, ready) = &*self.queue;
        if let Ok(mut queue) = lock.lock() {
            queue.pending = requests.into_iter().collect();
        }
        ready.notify_one();
    }

    pub fn try_result(&self) -> Option<StandinResult> {
        self.results.try_recv().ok()
    }

    /// Waits up to `timeout` for a result (tests and benchmarks).
    pub fn wait_result(&self, timeout: Duration) -> Option<StandinResult> {
        self.results.recv_timeout(timeout).ok()
    }

    /// Jobs still queued (not counting one being decoded).
    pub fn queued(&self) -> usize {
        self.queue.0.lock().map_or(0, |queue| queue.pending.len())
    }
}

impl Drop for StandinLoader {
    fn drop(&mut self) {
        let (lock, ready) = &*self.queue;
        if let Ok(mut queue) = lock.lock() {
            queue.shutdown = true;
            queue.pending.clear();
        }
        ready.notify_all();
        if let Some(worker) = self.worker.take() {
            // One embedded preview takes at most about 0.1 s.
            let _ = worker.join();
        }
    }
}

fn work(
    queue: &(Mutex<Queue>, Condvar),
    results: &Sender<StandinResult>,
    long_edge: u32,
    notify: Option<&(dyn Fn() + Send + Sync)>,
    store: Option<&dyn StandinStore>,
) {
    let (lock, ready) = queue;
    loop {
        let request = {
            let Ok(mut queue) = lock.lock() else {
                return;
            };
            loop {
                if queue.shutdown {
                    return;
                }
                if let Some(request) = queue.pending.pop_front() {
                    break request;
                }
                queue = match ready.wait(queue) {
                    Ok(queue) => queue,
                    Err(_) => return,
                };
            }
        };
        let result = load_request(store, &request, long_edge);
        if results.send(result).is_err() {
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

    /// A gradient that encodes each pixel's stored position.
    fn preview(width: u32, height: u32) -> ((u32, u32), Vec<u8>) {
        let mut rgb = Vec::with_capacity((width * height * 3) as usize);
        for y in 0..height {
            for x in 0..width {
                rgb.extend_from_slice(&[x as u8, y as u8, 7]);
            }
        }
        ((width, height), rgb)
    }

    fn at(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * width + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2]]
    }

    /// A file the decoder refuses stands in with its picture (#282).
    #[test]
    fn an_unsupported_file_stands_in_with_its_picture() {
        let dir = std::env::temp_dir().join(format!("standin-unsupported-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let scan = dir.join("ROLL1_1.nef");
        let scan_bytes =
            raw_loader::samples::film_scan_nef("Nikon", "Nikon SUPER COOLSCAN 5000 ED", 60, 40);
        std::fs::write(&scan, scan_bytes).expect("scan");
        let blank = dir.join("blank.nef");
        std::fs::write(&blank, b"II*\0 nothing more").expect("blank");
        let read = load_standin(&scan, Geometry::default(), 2048);
        let none = load_standin(&blank, Geometry::default(), 2048);
        let _ = std::fs::remove_dir_all(&dir);
        match read {
            StandinResult::Ready(standin) => {
                assert_eq!((standin.width, standin.height), (60, 40));
                assert_eq!(standin.origin, StandinOrigin::Embedded);
            }
            StandinResult::Unavailable { reason, .. } => panic!("{reason}"),
        }
        assert!(matches!(none, StandinResult::Unavailable { .. }));
    }

    #[test]
    fn small_previews_are_kept_and_rotated_for_display() {
        let preview = preview(4, 2);
        let (w, h, rgba) = orient_and_bound(preview.0, &preview.1, Orientation::NORMAL, 2048);
        assert_eq!((w, h), (4, 2));
        assert_eq!(at(&rgba, w, 3, 1), [3, 1, 7]);
        assert_eq!(rgba[3], 255, "opaque");

        // EXIF 6: the stored left column becomes the displayed top row,
        // read bottom to top.
        let (w, h, rgba) = orient_and_bound(preview.0, &preview.1, Orientation::from_exif(6), 2048);
        assert_eq!((w, h), (2, 4));
        assert_eq!(at(&rgba, w, 0, 0), [0, 1, 7]);
        assert_eq!(at(&rgba, w, 1, 0), [0, 0, 7]);
        assert_eq!(at(&rgba, w, 1, 3), [3, 0, 7]);

        // EXIF 8 is the opposite rotation.
        let (w, h, rgba) = orient_and_bound(preview.0, &preview.1, Orientation::from_exif(8), 2048);
        assert_eq!((w, h), (2, 4));
        assert_eq!(at(&rgba, w, 0, 0), [3, 0, 7]);
        assert_eq!(at(&rgba, w, 0, 3), [0, 0, 7]);
    }

    #[test]
    fn large_previews_are_box_reduced_within_the_long_edge() {
        let preview = preview(10, 6);
        let (w, h, rgba) = orient_and_bound(preview.0, &preview.1, Orientation::NORMAL, 4);
        // Factor 3: 10x6 -> 3x2, each pixel the mean of a 3x3 block.
        assert_eq!((w, h), (3, 2));
        assert_eq!(at(&rgba, w, 0, 0), [1, 1, 7]);
        assert_eq!(at(&rgba, w, 2, 1), [7, 4, 7]);
        let (w, h, _) = orient_and_bound(preview.0, &preview.1, Orientation::NORMAL, 10);
        assert_eq!((w, h), (10, 6));
    }

    #[test]
    fn the_loader_decodes_embedded_previews_in_request_order() {
        require_raw_fixtures!([
            "fujifilm-gfx-50r-iso100-compressed.raf",
            "pentax-k10d-iso100.pef"
        ]);
        let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
        let loader = StandinLoader::new(STANDIN_LONG_EDGE, None).expect("loader");
        let gfx = fixtures.join("fujifilm-gfx-50r-iso100-compressed.raf");
        let pentax = fixtures.join("pentax-k10d-iso100.pef");
        let missing = fixtures.join("missing.raf");
        let whole = |path: &PathBuf| StandinRequest::new(path.clone(), Geometry::default());
        loader.request([whole(&pentax), whole(&gfx), whole(&missing)]);
        let mut seen = Vec::new();
        while seen.len() < 3 {
            let result = loader
                .wait_result(Duration::from_secs(60))
                .expect("a result");
            seen.push(result);
        }
        assert_eq!(seen[0].path(), pentax);
        assert_eq!(seen[1].path(), gfx);
        let StandinResult::Ready(standin) = &seen[1] else {
            panic!("{:?}", seen[1]);
        };
        assert!(standin.width.max(standin.height) <= STANDIN_LONG_EDGE);
        assert_eq!(standin.width * 3, standin.height * 4, "4:3 GFX preview");
        assert_eq!(standin.geometry, Geometry::default());
        assert_eq!(
            standin.bytes(),
            u64::from(standin.width * standin.height * 4)
        );
        assert!(matches!(seen[2], StandinResult::Unavailable { .. }));
    }

    /// A stand-in is framed like the photo: a quarter turn of the X-Pro2's
    /// 3:2 preview, then the middle half of the turned frame's width.
    #[test]
    fn stand_ins_are_framed_by_the_requested_geometry() {
        require_raw_fixtures!(["fujifilm-x-pro2-iso500-compressed.raf"]);
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/raw/fujifilm-x-pro2-iso500-compressed.raf");
        let whole = load_standin(&path, Geometry::default(), 1200);
        let geometry = Geometry {
            crop: Some(image_domain::CropRect::new(0.25, 0.0, 0.5, 1.0)),
            quarter_turns: 1,
            ..Geometry::default()
        };
        let framed = load_standin(&path, geometry, 1200);
        let (StandinResult::Ready(whole), StandinResult::Ready(framed)) = (whole, framed) else {
            panic!("no stand-in");
        };
        assert_eq!((whole.width, whole.height), (960, 640));
        assert_eq!((framed.width, framed.height), (320, 960));
        assert_eq!(framed.geometry, geometry);
    }

    /// A store holding one photo's preview, recording what it is handed.
    struct FakeStore {
        path: PathBuf,
        stored: StoredStandin,
        captured: Mutex<Vec<(PathBuf, u32, u32)>>,
    }

    impl StandinStore for FakeStore {
        fn stored(&self, path: &Path) -> Option<StoredStandin> {
            (path == self.path).then(|| self.stored.clone())
        }

        fn captured(&self, path: &Path, oriented: &PreviewImage) {
            self.captured.lock().unwrap().push((
                path.to_path_buf(),
                oriented.width,
                oriented.height,
            ));
        }
    }

    fn grey(width: u32, height: u32) -> PreviewImage {
        PreviewImage {
            width,
            height,
            rgba8: vec![128; (width * height * 4) as usize],
        }
    }

    #[test]
    fn a_stored_preview_is_read_before_the_file_and_framed_unless_developed() {
        require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
        let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
        // The share is away: the file cannot be read.
        let away = fixtures.join("away/DSCF0001.RAF");
        let store = FakeStore {
            path: away.clone(),
            stored: StoredStandin {
                image: grey(2048, 1366),
                framed: false,
                orientation: Orientation::NORMAL,
                in_camera_aspect: None,
                origin: StandinOrigin::OfflinePreview,
            },
            captured: Mutex::new(Vec::new()),
        };
        let half = Geometry {
            crop: Some(image_domain::CropRect::new(0.0, 0.0, 0.5, 1.0)),
            ..Geometry::default()
        };
        let StandinResult::Ready(standin) = load_standin_from(Some(&store), &away, half, 1024)
        else {
            panic!("no stand-in from the store");
        };
        assert_eq!(standin.origin, StandinOrigin::OfflinePreview);
        assert_eq!((standin.width, standin.height), (512, 683));

        // A developed preview is already framed.
        let developed = FakeStore {
            stored: StoredStandin {
                framed: true,
                origin: StandinOrigin::DevelopedPreview,
                ..store.stored.clone()
            },
            path: away.clone(),
            captured: Mutex::new(Vec::new()),
        };
        let StandinResult::Ready(standin) =
            load_standin_from(Some(&developed), &away, half, STANDIN_LONG_EDGE)
        else {
            panic!("no stand-in from the store");
        };
        assert_eq!(standin.origin, StandinOrigin::DevelopedPreview);
        assert_eq!((standin.width, standin.height), (2048, 1366));
        assert!(store.captured.lock().unwrap().is_empty());

        // Other photos are read from their files and handed to the store,
        // oriented but not framed.
        let pentax = fixtures.join("pentax-k10d-iso100.pef");
        let StandinResult::Ready(standin) = load_standin_from(Some(&store), &pentax, half, 2048)
        else {
            panic!("no stand-in from the file");
        };
        assert_eq!(standin.origin, StandinOrigin::Embedded);
        let captured = store.captured.lock().unwrap();
        assert_eq!(captured.len(), 1);
        assert_eq!(captured[0].0, pentax);
        assert!(captured[0].1 > standin.width, "captured unframed");
    }
}
