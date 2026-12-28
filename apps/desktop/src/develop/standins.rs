//! Stand-ins for fast stepping (#52): each photo's embedded preview,
//! oriented and bounded, shown the moment Develop steps to it and replaced
//! by its first developed frame.
//!
//! [`Standins`] keeps decoded stand-ins for a window of photos (the open
//! one and its nearest neighbours in stepping order) as Slint images, and
//! asks one [`StandinLoader`] thread for the ones it lacks. Results are
//! collected on the UI thread by the Develop timer.
//!
//! Each is framed with the geometry its photo had when it was asked for
//! (#87); a window that asks for a photo under a different geometry (it was
//! cropped since) drops the old stand-in and decodes it anew. The same
//! goes for a stand-in kept under other edits (#526): Sync, paste or undo
//! may change a neighbour's edits, and its saved preview then no longer
//! shows them.

#[cfg(test)]
include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use develop_settings::DevelopSettings;
use image_domain::Geometry;
use preview_service::standin::{
    STANDIN_LONG_EDGE, Standin, StandinLoader, StandinOrigin, StandinRequest, StandinResult,
    StandinStore,
};

/// Photos whose stand-ins are kept or prepared: the open photo and this
/// many neighbours in stepping order (ahead first).
pub const STANDIN_NEIGHBOURS: usize = 5;

pub(crate) struct Standins {
    loader: Option<StandinLoader>,
    window: Vec<StandinRequest>,
    images: HashMap<(PathBuf, Option<String>), Kept>,
    /// Photos without a usable embedded preview, not asked for again.
    unavailable: HashSet<(PathBuf, Option<String>)>,
}

/// A decoded stand-in, with the geometry and look it was asked for under.
struct Kept {
    geometry: Geometry,
    look: Option<u64>,
    image: slint::Image,
    origin: StandinOrigin,
}

/// A digest of `settings` for [`StandinRequest::look`]: equal while the
/// photo's edits are, so a stand-in asked for under other edits is dropped.
pub fn look_of(settings: &DevelopSettings) -> u64 {
    let key = settings.render_key();
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&key.as_bytes()[..8]);
    u64::from_le_bytes(bytes)
}

impl Standins {
    pub fn new() -> Self {
        Self::with_store(crate::library::offline::standin_slot())
    }

    fn with_store(store: Arc<dyn StandinStore>) -> Self {
        // As large as the saved previews, so one made for this screen is
        // not halved (#526).
        let long_edge = crate::library::offline::preview_long_edge().max(STANDIN_LONG_EDGE);
        let loader = StandinLoader::with_store(long_edge, None, Some(store))
            .inspect_err(|error| {
                eprintln!("lysarkiv warning: no stand-in thread: {error}");
            })
            .ok();
        Self {
            loader,
            window: Vec::new(),
            images: HashMap::new(),
            unavailable: HashSet::new(),
        }
    }

    /// Keeps the stand-ins of `window` (most important first) framed as
    /// it asks, drops the rest and queues the missing ones.
    pub fn set_window(&mut self, window: Vec<StandinRequest>) {
        self.images.retain(|(path, version), kept| {
            in_window(&window, path, version.as_deref(), kept.geometry, kept.look)
        });
        self.unavailable.retain(|(path, version)| {
            window
                .iter()
                .any(|request| &request.path == path && &request.version == version)
        });
        if let Some(loader) = &self.loader {
            loader.request(
                window
                    .iter()
                    .filter(|request| {
                        let key = (request.path.clone(), request.version.clone());
                        !self.images.contains_key(&key) && !self.unavailable.contains(&key)
                    })
                    .cloned(),
            );
        }
        self.window = window;
    }

    pub fn get(&self, path: &Path, version: Option<&str>) -> Option<slint::Image> {
        self.images
            .get(&(path.to_path_buf(), version.map(str::to_owned)))
            .map(|kept| kept.image.clone())
    }

    /// The photo's saved preview rendered with its edits (#526), if that is
    /// its stand-in: what Develop renders, at the screen's size.
    pub fn developed(&self, path: &Path, version: Option<&str>) -> Option<slint::Image> {
        self.images
            .get(&(path.to_path_buf(), version.map(str::to_owned)))
            .filter(|kept| kept.origin == StandinOrigin::DevelopedPreview)
            .map(|kept| kept.image.clone())
    }

    /// Where the photo's kept stand-in came from, if one is kept.
    pub fn origin(&self, path: &Path, version: Option<&str>) -> Option<StandinOrigin> {
        self.images
            .get(&(path.to_path_buf(), version.map(str::to_owned)))
            .map(|kept| kept.origin)
    }

    /// Whether any version of `path` has its saved developed preview here.
    pub fn has_developed(&self, path: &Path) -> bool {
        self.images.iter().any(|((stored, _), kept)| {
            stored == path && kept.origin == StandinOrigin::DevelopedPreview
        })
    }

    /// Drops the photo's stand-in: its edits changed, so neither its saved
    /// preview nor its camera preview shows them (#526). Asked for again
    /// with the window, when its saved preview may be made anew.
    pub fn forget(&mut self, path: &Path, version: Option<&str>) {
        self.images
            .remove(&(path.to_path_buf(), version.map(str::to_owned)));
    }

    /// Collects finished stand-ins. Returns the time the stand-in of
    /// `wanted` took to decode, if it just arrived.
    pub fn drain(&mut self, wanted: Option<(&Path, Option<&str>)>) -> Option<Duration> {
        let loader = self.loader.as_ref()?;
        let mut arrived = None;
        while let Some(result) = loader.try_result() {
            let standin = match result {
                StandinResult::Ready(standin) => standin,
                // A missing saved preview may be made soon (#526): it is
                // asked for again with the next window.
                StandinResult::Unavailable {
                    stored_only: true, ..
                } => continue,
                StandinResult::Unavailable {
                    path,
                    version,
                    geometry,
                    ..
                } => {
                    if in_window(&self.window, &path, version.as_deref(), geometry, None) {
                        self.unavailable.insert((path, version));
                    }
                    continue;
                }
            };
            if !in_window(
                &self.window,
                &standin.path,
                standin.version.as_deref(),
                standin.geometry,
                standin.look,
            ) {
                continue;
            }
            if wanted == Some((standin.path.as_path(), standin.version.as_deref())) {
                arrived = Some(standin.decoded_in);
            }
            let geometry = standin.geometry;
            let look = standin.look;
            let version = standin.version.clone();
            let origin = standin.origin;
            let (path, image) = to_image(standin);
            self.images.insert(
                (path, version),
                Kept {
                    geometry,
                    look,
                    image,
                    origin,
                },
            );
        }
        arrived
    }

    /// Decoded stand-ins kept now.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn len(&self) -> usize {
        self.images.len()
    }
}

/// Whether `window` asks for this stand-in: the same photo and framing,
/// and the same look where both sides know it.
fn in_window(
    window: &[StandinRequest],
    path: &Path,
    version: Option<&str>,
    geometry: Geometry,
    look: Option<u64>,
) -> bool {
    window.iter().any(|request| {
        request.path == path
            && request.version.as_deref() == version
            && request.geometry == geometry
            && (request.look.is_none() || look.is_none() || request.look == look)
    })
}

fn to_image(standin: Standin) -> (PathBuf, slint::Image) {
    let buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
        &standin.rgba8,
        standin.width,
        standin.height,
    );
    (standin.path, slint::Image::from_rgba8(buffer))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Instant;

    use develop_pyramid::{Orientation, PreviewImage};
    use preview_service::standin::StoredStandin;

    use super::*;

    /// A store with saved developed previews of some photos, more of
    /// which can be made later.
    #[derive(Default)]
    struct Saved(Mutex<HashSet<PathBuf>>);

    impl Saved {
        fn make(&self, path: &Path) {
            self.0.lock().unwrap().insert(path.to_path_buf());
        }
    }

    impl StandinStore for Saved {
        fn stored(&self, path: &Path) -> Option<StoredStandin> {
            self.0
                .lock()
                .unwrap()
                .contains(path)
                .then(|| StoredStandin {
                    image: PreviewImage {
                        width: 4,
                        height: 2,
                        rgba8: vec![128; 4 * 2 * 4],
                    },
                    framed: true,
                    orientation: Orientation::from_exif(1),
                    in_camera_aspect: None,
                    origin: StandinOrigin::DevelopedPreview,
                })
        }

        fn stored_version(&self, path: &Path, _version: &str) -> Option<StoredStandin> {
            self.stored(path)
        }

        fn captured(&self, _path: &Path, _oriented: &PreviewImage) {}
    }

    fn settle(standins: &mut Standins, what: &str, done: impl Fn(&Standins) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(standins) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            standins.drain(None);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn asked(path: &Path) -> StandinRequest {
        StandinRequest::new(path.to_path_buf(), Geometry::default()).with_version(Some("v"))
    }

    /// Sync, paste or undo changed a neighbour's edits (#526): its saved
    /// preview, kept under the old ones, is not shown when it opens.
    #[test]
    fn a_stand_in_kept_under_other_edits_is_dropped() {
        let photo = PathBuf::from("/nowhere/a.raf");
        let store = Arc::new(Saved::default());
        store.make(&photo);
        let mut standins = Standins::with_store(store);
        let under = |look| asked(&photo).with_look(Some(look));
        standins.set_window(vec![under(1)]);
        settle(&mut standins, "the saved preview", |standins| {
            standins.developed(&photo, Some("v")).is_some()
        });
        standins.set_window(vec![under(1)]);
        assert_eq!(standins.len(), 1, "the same edits keep it");
        standins.set_window(vec![under(2)]);
        assert!(
            standins.developed(&photo, Some("v")).is_none(),
            "other edits drop it"
        );
        // Where a request does not know the edits, it stays.
        settle(&mut standins, "it again", |standins| standins.len() == 1);
        standins.set_window(vec![asked(&photo)]);
        assert_eq!(standins.len(), 1);
    }

    /// An edited photo opened before its saved preview was made (#526):
    /// that miss is not remembered, so once the preview is made it shows
    /// the next time the photo is asked for.
    #[test]
    fn a_missing_saved_preview_is_asked_for_again() {
        let (edited, other) = (
            PathBuf::from("/nowhere/a.raf"),
            PathBuf::from("/nowhere/b.raf"),
        );
        let store = Arc::new(Saved::default());
        store.make(&other);
        let mut standins = Standins::with_store(store.clone());
        // One loader thread answers in order: once the other photo's
        // stand-in is in, the edited one's miss has been drained.
        standins.set_window(vec![asked(&edited).stored_only(), asked(&other)]);
        settle(&mut standins, "the other photo", |standins| {
            standins.get(&other, Some("v")).is_some()
        });
        assert!(standins.get(&edited, Some("v")).is_none());
        store.make(&edited);
        standins.set_window(vec![asked(&other), asked(&edited)]);
        settle(&mut standins, "the saved preview made since", |standins| {
            standins.developed(&edited, Some("v")).is_some()
        });
    }

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/raw")
            .join(name)
    }

    #[test]
    fn keeps_only_the_window_and_reports_the_wanted_arrival() {
        require_raw_fixtures!([
            "pentax-k10d-iso100.pef",
            "fujifilm-x-pro2-iso500-compressed.raf"
        ]);
        let (k10d, x_pro2) = (
            fixture("pentax-k10d-iso100.pef"),
            fixture("fujifilm-x-pro2-iso500-compressed.raf"),
        );
        let whole = |path: &PathBuf| StandinRequest::new(path.clone(), Geometry::default());
        let mut standins = Standins::new();
        standins.set_window(vec![whole(&k10d), whole(&x_pro2)]);
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut arrived = None;
        while standins.len() < 2 {
            assert!(Instant::now() < deadline, "stand-ins timed out");
            arrived = arrived.or(standins.drain(Some((&k10d, None))));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(arrived.is_some(), "the wanted stand-in was reported");
        let image = standins.get(&x_pro2, None).expect("decoded");
        let size = image.size();
        assert!(size.width.max(size.height) <= STANDIN_LONG_EDGE);
        assert!(size.width > size.height, "landscape, as oriented");

        standins.set_window(vec![whole(&x_pro2)]);
        assert_eq!(standins.len(), 1);
        assert!(standins.get(&k10d, None).is_none());

        // Cropped since: the old framing is dropped and decoded anew.
        let square = Geometry {
            crop: Some(image_domain::CropRect::new(0.0, 0.0, 0.5, 0.75)),
            ..Geometry::default()
        };
        standins.set_window(vec![StandinRequest::new(x_pro2.clone(), square)]);
        assert_eq!(standins.len(), 0);
        let deadline = Instant::now() + Duration::from_secs(30);
        while standins.len() < 1 {
            assert!(Instant::now() < deadline, "stand-in timed out");
            standins.drain(None);
            std::thread::sleep(Duration::from_millis(5));
        }
        let size = standins.get(&x_pro2, None).expect("framed").size();
        assert_eq!(size.width, size.height, "half of 3:2 wide, 3/4 tall");
    }
}
