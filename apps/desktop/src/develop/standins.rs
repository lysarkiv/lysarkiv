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
//! cropped since) drops the old stand-in and decodes it anew.

#[cfg(test)]
include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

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
    images: HashMap<(PathBuf, Option<String>), (Geometry, slint::Image, StandinOrigin)>,
    /// Photos without a usable embedded preview, not asked for again.
    unavailable: HashSet<(PathBuf, Option<String>)>,
}

impl Standins {
    pub fn new() -> Self {
        let store: Arc<dyn StandinStore> = crate::library::offline::standin_slot();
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
        self.images.retain(|(path, version), (geometry, _, _)| {
            in_window(&window, path, version.as_deref(), *geometry)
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
            .map(|(_, image, _)| image.clone())
    }

    /// The photo's saved preview rendered with its edits (#526), if that is
    /// its stand-in: what Develop renders, at the screen's size.
    pub fn developed(&self, path: &Path, version: Option<&str>) -> Option<slint::Image> {
        self.images
            .get(&(path.to_path_buf(), version.map(str::to_owned)))
            .filter(|(_, _, origin)| *origin == StandinOrigin::DevelopedPreview)
            .map(|(_, image, _)| image.clone())
    }

    /// Whether any version of `path` has its saved developed preview here.
    pub fn has_developed(&self, path: &Path) -> bool {
        self.images.iter().any(|((stored, _), (_, _, origin))| {
            stored == path && *origin == StandinOrigin::DevelopedPreview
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
                StandinResult::Unavailable {
                    path,
                    version,
                    geometry,
                    ..
                } => {
                    if in_window(&self.window, &path, version.as_deref(), geometry) {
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
            ) {
                continue;
            }
            if wanted == Some((standin.path.as_path(), standin.version.as_deref())) {
                arrived = Some(standin.decoded_in);
            }
            let geometry = standin.geometry;
            let version = standin.version.clone();
            let origin = standin.origin;
            let (path, image) = to_image(standin);
            self.images
                .insert((path, version), (geometry, image, origin));
        }
        arrived
    }

    /// Decoded stand-ins kept now.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn len(&self) -> usize {
        self.images.len()
    }
}

fn in_window(
    window: &[StandinRequest],
    path: &Path,
    version: Option<&str>,
    geometry: Geometry,
) -> bool {
    window.iter().any(|request| {
        request.path == path
            && request.version.as_deref() == version
            && request.geometry == geometry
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
    use std::time::Instant;

    use super::*;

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
