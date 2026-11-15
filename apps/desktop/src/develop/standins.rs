//! Stand-ins for fast stepping (#52): each photo's embedded preview,
//! oriented and bounded, shown the moment Develop steps to it and replaced
//! by its first developed frame.
//!
//! [`Standins`] keeps decoded stand-ins for a window of photos (the open
//! one and its nearest neighbours in stepping order) as Slint images, and
//! asks one [`StandinLoader`] thread for the ones it lacks. Results are
//! collected on the UI thread by the Develop timer.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use preview_service::standin::{STANDIN_LONG_EDGE, Standin, StandinLoader, StandinResult};

/// Photos whose stand-ins are kept or prepared: the open photo and this
/// many neighbours in stepping order (ahead first).
pub const STANDIN_NEIGHBOURS: usize = 5;

pub struct Standins {
    loader: Option<StandinLoader>,
    window: Vec<PathBuf>,
    images: HashMap<PathBuf, slint::Image>,
    /// Photos without a usable embedded preview, not asked for again.
    unavailable: HashSet<PathBuf>,
}

impl Standins {
    pub fn new() -> Self {
        let loader = StandinLoader::new(STANDIN_LONG_EDGE, None)
            .inspect_err(|error| {
                eprintln!("photo-workflow warning: no stand-in thread: {error}");
            })
            .ok();
        Self {
            loader,
            window: Vec::new(),
            images: HashMap::new(),
            unavailable: HashSet::new(),
        }
    }

    /// Keeps the stand-ins of `window` (most important first), drops the
    /// rest and queues the missing ones.
    pub fn set_window(&mut self, window: Vec<PathBuf>) {
        self.images.retain(|path, _| window.contains(path));
        self.unavailable.retain(|path| window.contains(path));
        if let Some(loader) = &self.loader {
            loader.request(
                window
                    .iter()
                    .filter(|path| {
                        !self.images.contains_key(*path) && !self.unavailable.contains(*path)
                    })
                    .cloned(),
            );
        }
        self.window = window;
    }

    pub fn get(&self, path: &Path) -> Option<slint::Image> {
        self.images.get(path).cloned()
    }

    /// Collects finished stand-ins. Returns the time the stand-in of
    /// `wanted` took to decode, if it just arrived.
    pub fn drain(&mut self, wanted: Option<&Path>) -> Option<Duration> {
        let loader = self.loader.as_ref()?;
        let mut arrived = None;
        while let Some(result) = loader.try_result() {
            if !self.window.iter().any(|path| path == result.path()) {
                continue;
            }
            let standin = match result {
                StandinResult::Ready(standin) => standin,
                StandinResult::Unavailable { path, .. } => {
                    self.unavailable.insert(path);
                    continue;
                }
            };
            if wanted == Some(standin.path.as_path()) {
                arrived = Some(standin.decoded_in);
            }
            let (path, image) = to_image(standin);
            self.images.insert(path, image);
        }
        arrived
    }

    /// Decoded stand-ins kept now.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn len(&self) -> usize {
        self.images.len()
    }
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
        let (k10d, x_pro2) = (
            fixture("pentax-k10d-iso100.pef"),
            fixture("fujifilm-x-pro2-iso500-compressed.raf"),
        );
        let mut standins = Standins::new();
        standins.set_window(vec![k10d.clone(), x_pro2.clone()]);
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut arrived = None;
        while standins.len() < 2 {
            assert!(Instant::now() < deadline, "stand-ins timed out");
            arrived = arrived.or(standins.drain(Some(&k10d)));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(arrived.is_some(), "the wanted stand-in was reported");
        let image = standins.get(&x_pro2).expect("decoded");
        let size = image.size();
        assert!(size.width.max(size.height) <= STANDIN_LONG_EDGE);
        assert!(size.width > size.height, "landscape, as oriented");

        standins.set_window(vec![x_pro2.clone()]);
        assert_eq!(standins.len(), 1);
        assert!(standins.get(&k10d).is_none());
    }
}
