//! How close the imported develop settings come to Lightroom's look (#319):
//! the mean colour difference (CIE76 ΔE in CIELAB, D65) between this app's
//! render of a photo and Lightroom's own preview of it, the photo's
//! reference ([`crate::ensure_reference`]), at the preview's size.
//!
//! A render from the RAW takes about as long as a developed thumbnail at
//! that size, so the app measures in the background after an import and
//! stores the figure with the photo's develop report.

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use catalog_sqlite::{CatalogError, EditCatalog, Library, PhotoId};
use develop_settings::DevelopSettings;
use image::RgbImage;
use image::imageops::FilterType;
use library_index::{
    BACKGROUND_WORKERS, DevelopedSource, Notify, RenderPriority, ThumbnailStore,
    render_developed_at,
};
use render_core::RenderControl;

use crate::reference::ensure_reference;

/// A measured difference.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeltaE {
    /// The mean CIE76 ΔE over the reference's pixels.
    pub mean: f64,
    /// The reference's size: what was compared.
    pub width: u32,
    pub height: u32,
    /// Whether the render's aspect differed from the preview's by more
    /// than 2 % (a crop not carried, say), so it was stretched to compare.
    pub aspect_differs: bool,
}

/// Renders `settings` for the original at `original` at `reference`'s size
/// and compares the two.
pub fn delta_e(
    original: &Path,
    settings: &DevelopSettings,
    reference: &RgbImage,
    control: &RenderControl<'_>,
) -> Result<DeltaE, String> {
    let (width, height) = reference.dimensions();
    if width == 0 || height == 0 {
        return Err("the reference is empty".to_owned());
    }
    let rendered = render_developed_at(
        DevelopedSource::File(original),
        settings,
        width.max(height),
        RenderPriority::Background,
        control,
    )
    .map_err(|error| format!("could not render the photo: {error}"))?;
    let aspect = |w: u32, h: u32| f64::from(w) / f64::from(h.max(1));
    let aspect_differs =
        (aspect(rendered.width(), rendered.height()) / aspect(width, height) - 1.0).abs() > 0.02;
    let rendered = if rendered.dimensions() == (width, height) {
        rendered
    } else {
        image::imageops::resize(&rendered, width, height, FilterType::Triangle)
    };
    Ok(DeltaE {
        mean: mean_delta_e(&rendered, reference),
        width,
        height,
        aspect_differs,
    })
}

/// Measures `photo`'s ΔE against its Lightroom reference and stores it with
/// its develop report. `Ok(Err(_))` says why it could not be measured: no
/// imported settings, no reference, the original is not here…
pub fn measure_develop_delta_e(
    library: &mut Library,
    edits: &EditCatalog,
    store: &ThumbnailStore,
    photo: &PhotoId,
    control: &RenderControl<'_>,
) -> Result<Result<DeltaE, String>, CatalogError> {
    let Some(report) = library.lightroom_develop_report(photo)? else {
        return Ok(Err("no develop settings imported".to_owned()));
    };
    let Some(original) = edits.photo_source(photo)? else {
        return Ok(Err("unknown photo".to_owned()));
    };
    if !original.is_file() {
        return Ok(Err("the original is not here".to_owned()));
    }
    let reference = match ensure_reference(library, store, photo)? {
        Ok(reference) => reference,
        Err(why) => return Ok(Err(why.to_string())),
    };
    let reference = match image::open(&reference.path) {
        Ok(image) => image.to_rgb8(),
        Err(error) => return Ok(Err(format!("could not read the reference: {error}"))),
    };
    let settings = edits.load(photo)?.committed().clone();
    let measured = match delta_e(&original, &settings, &reference, control) {
        Ok(measured) => measured,
        Err(why) => return Ok(Err(why)),
    };
    library.set_lightroom_develop_delta_e(photo, report.import, measured.mean)?;
    Ok(Ok(measured))
}

/// The background measurement's progress, for the status and `ui.inspect`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeltaEProgress {
    pub busy: bool,
    /// Photos still to measure.
    pub queued: usize,
    pub measured: u64,
    /// Photos that could not be measured (no reference, original offline…).
    pub unmeasured: u64,
    /// The sum of the measured photos' mean ΔE.
    pub sum: f64,
    pub elapsed_ms: u64,
    pub last_error: Option<String>,
}

impl DeltaEProgress {
    /// The mean ΔE over the photos measured so far.
    pub fn mean(&self) -> Option<f64> {
        (self.measured > 0).then(|| self.sum / self.measured as f64)
    }
}

/// Measures the ΔE of the photos an import brought develop settings to, one
/// at a time on a thread of its own with its own catalog connections, and
/// stores each with the photo's report. Dropping it cancels the render in
/// progress and waits for the thread.
pub struct DeltaETask {
    cancel: Arc<AtomicBool>,
    progress: Arc<Mutex<DeltaEProgress>>,
    measured: Receiver<PhotoId>,
    thread: Option<JoinHandle<()>>,
}

impl DeltaETask {
    /// Starts measuring `photos` in the catalog at `catalog`. `notify` is
    /// called after each photo ([`Self::try_measured`]) and at the end.
    pub fn start(
        catalog: PathBuf,
        store: ThumbnailStore,
        photos: Vec<PhotoId>,
        notify: Option<Notify>,
    ) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Mutex::new(DeltaEProgress {
            busy: !photos.is_empty(),
            queued: photos.len(),
            ..DeltaEProgress::default()
        }));
        let (sender, measured) = mpsc::channel();
        let thread = {
            let (cancel, progress) = (Arc::clone(&cancel), Arc::clone(&progress));
            thread::Builder::new()
                .name("lightroom-delta-e".to_owned())
                .spawn(move || {
                    let update = |change: &dyn Fn(&mut DeltaEProgress)| {
                        change(&mut progress.lock().unwrap_or_else(|p| p.into_inner()));
                    };
                    let wake = || {
                        if let Some(notify) = &notify {
                            notify();
                        }
                    };
                    let started = Instant::now();
                    let opened = Library::open(&catalog)
                        .and_then(|library| Ok((library, EditCatalog::open(&catalog)?)));
                    let (mut library, edits) = match opened {
                        Ok(opened) => opened,
                        Err(error) => {
                            update(&|progress| {
                                progress.busy = false;
                                progress.unmeasured += progress.queued as u64;
                                progress.queued = 0;
                                progress.last_error = Some(error.to_string());
                            });
                            wake();
                            return;
                        }
                    };
                    let control = RenderControl {
                        workers: NonZeroUsize::new(BACKGROUND_WORKERS),
                        cancel: Some(&cancel),
                        worker_start: None,
                    };
                    for photo in photos {
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let result =
                            measure_develop_delta_e(&mut library, &edits, &store, &photo, &control);
                        update(&|progress| {
                            progress.queued = progress.queued.saturating_sub(1);
                            progress.elapsed_ms = started.elapsed().as_millis() as u64;
                            match &result {
                                Ok(Ok(measured)) => {
                                    progress.measured += 1;
                                    progress.sum += measured.mean;
                                }
                                Ok(Err(why)) => {
                                    progress.unmeasured += 1;
                                    progress.last_error = Some(why.clone());
                                }
                                Err(error) => {
                                    progress.unmeasured += 1;
                                    progress.last_error = Some(error.to_string());
                                }
                            }
                        });
                        if matches!(result, Ok(Ok(_))) {
                            let _ = sender.send(photo);
                        }
                        wake();
                    }
                    update(&|progress| progress.busy = false);
                    wake();
                })
                .ok()
        };
        if thread.is_none() {
            progress.lock().unwrap_or_else(|p| p.into_inner()).busy = false;
        }
        Self {
            cancel,
            progress,
            measured,
            thread,
        }
    }

    /// The photos measured since the last call.
    pub fn try_measured(&self) -> Vec<PhotoId> {
        self.measured.try_iter().collect()
    }

    pub fn progress(&self) -> DeltaEProgress {
        self.progress
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Cancels the render in progress and hands the thread over without
    /// waiting: a measurement is stored only once complete.
    pub fn stop_threads(&mut self) -> Vec<JoinHandle<()>> {
        self.cancel.store(true, Ordering::Relaxed);
        self.thread.take().into_iter().collect()
    }

    /// Cancels and waits for the thread.
    pub fn shutdown(&mut self) {
        for thread in self.stop_threads() {
            let _ = thread.join();
        }
    }
}

impl Drop for DeltaETask {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// CIELAB (D65) of an sRGB pixel.
fn lab(rgb: [u8; 3]) -> [f64; 3] {
    let linear = rgb.map(|value| {
        let value = f64::from(value) / 255.0;
        if value <= 0.040_45 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    });
    let xyz = [
        (0.412_456_4 * linear[0] + 0.357_576_1 * linear[1] + 0.180_437_5 * linear[2]) / 0.950_47,
        0.212_672_9 * linear[0] + 0.715_152_2 * linear[1] + 0.072_175 * linear[2],
        (0.019_333_9 * linear[0] + 0.119_192 * linear[1] + 0.950_304_1 * linear[2]) / 1.088_83,
    ];
    let f = xyz.map(|t| {
        if t > 216.0 / 24_389.0 {
            t.cbrt()
        } else {
            (24_389.0 / 27.0 * t + 16.0) / 116.0
        }
    });
    [
        116.0 * f[1] - 16.0,
        500.0 * (f[0] - f[1]),
        200.0 * (f[1] - f[2]),
    ]
}

/// The mean CIE76 ΔE between two images of the same size.
pub fn mean_delta_e(a: &RgbImage, b: &RgbImage) -> f64 {
    let pixels = a.pixels().len().min(b.pixels().len());
    if pixels == 0 {
        return 0.0;
    }
    let sum: f64 = a
        .pixels()
        .zip(b.pixels())
        .map(|(a, b)| {
            let (a, b) = (lab(a.0), lab(b.0));
            ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
        })
        .sum();
    sum / pixels as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_images_differ_by_nothing_and_black_from_white_by_100() {
        let grey = RgbImage::from_pixel(4, 3, image::Rgb([120, 130, 140]));
        assert_eq!(mean_delta_e(&grey, &grey), 0.0);
        let black = RgbImage::from_pixel(4, 3, image::Rgb([0, 0, 0]));
        let white = RgbImage::from_pixel(4, 3, image::Rgb([255, 255, 255]));
        assert!((mean_delta_e(&black, &white) - 100.0).abs() < 0.01);
    }
}
