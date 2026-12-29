//! How close the imported develop settings come to Lightroom's look (#319):
//! the mean colour difference (CIEDE2000 ΔE₀₀ in CIELAB, D65) between this app's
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
    /// The mean CIEDE2000 ΔE over the reference's pixels.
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
/// imported settings, settings edited or undone since the import (so the
/// render would not be the import's), no reference, the original is not
/// here…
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
    if !library.lightroom_develop_is_current(photo, report.import)? {
        return Ok(Err(EDITED_SINCE.to_owned()));
    }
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
    if !library.set_lightroom_develop_delta_e(photo, report.import, measured.mean)? {
        return Ok(Err(EDITED_SINCE.to_owned()));
    }
    Ok(Ok(measured))
}

const EDITED_SINCE: &str = "its develop settings changed since the import";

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
                        progress: None,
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

/// The CIEDE2000 colour difference ΔE₀₀ between two CIELAB colours, with
/// the parametric factors kL = kC = kH = 1 (Sharma, Wu and Dalal, 2005).
pub fn ciede2000(lab1: [f64; 3], lab2: [f64; 3]) -> f64 {
    let ([l1, a1, b1], [l2, a2, b2]) = (lab1, lab2);
    let c_mean = (a1.hypot(b1) + a2.hypot(b2)) / 2.0;
    let c7 = c_mean.powi(7);
    let g = 0.5 * (1.0 - (c7 / (c7 + 25f64.powi(7))).sqrt());
    let (a1, a2) = ((1.0 + g) * a1, (1.0 + g) * a2);
    let (c1, c2) = (a1.hypot(b1), a2.hypot(b2));
    let hue = |b: f64, a: f64| {
        if a == 0.0 && b == 0.0 {
            0.0
        } else {
            b.atan2(a).to_degrees().rem_euclid(360.0)
        }
    };
    let (h1, h2) = (hue(b1, a1), hue(b2, a2));
    let chromatic = c1 * c2 != 0.0;
    let dh = if !chromatic {
        0.0
    } else if (h2 - h1).abs() <= 180.0 {
        h2 - h1
    } else if h2 - h1 > 180.0 {
        h2 - h1 - 360.0
    } else {
        h2 - h1 + 360.0
    };
    let dl = l2 - l1;
    let dc = c2 - c1;
    let dh = 2.0 * (c1 * c2).sqrt() * (dh / 2.0).to_radians().sin();
    let l_mean = (l1 + l2) / 2.0;
    let c_mean = (c1 + c2) / 2.0;
    let h_mean = if !chromatic {
        h1 + h2
    } else if (h1 - h2).abs() <= 180.0 {
        (h1 + h2) / 2.0
    } else if h1 + h2 < 360.0 {
        (h1 + h2 + 360.0) / 2.0
    } else {
        (h1 + h2 - 360.0) / 2.0
    };
    let t = 1.0 - 0.17 * (h_mean - 30.0).to_radians().cos()
        + 0.24 * (2.0 * h_mean).to_radians().cos()
        + 0.32 * (3.0 * h_mean + 6.0).to_radians().cos()
        - 0.20 * (4.0 * h_mean - 63.0).to_radians().cos();
    let d_theta = 30.0 * (-((h_mean - 275.0) / 25.0).powi(2)).exp();
    let c7 = c_mean.powi(7);
    let r_c = 2.0 * (c7 / (c7 + 25f64.powi(7))).sqrt();
    let l50 = (l_mean - 50.0).powi(2);
    let s_l = 1.0 + 0.015 * l50 / (20.0 + l50).sqrt();
    let s_c = 1.0 + 0.045 * c_mean;
    let s_h = 1.0 + 0.015 * c_mean * t;
    let r_t = -(2.0 * d_theta).to_radians().sin() * r_c;
    let (l, c, h) = (dl / s_l, dc / s_c, dh / s_h);
    (l * l + c * c + h * h + r_t * c * h).sqrt()
}

/// The mean CIEDE2000 ΔE between two images of the same size.
pub fn mean_delta_e(a: &RgbImage, b: &RgbImage) -> f64 {
    let pixels = a.pixels().len().min(b.pixels().len());
    if pixels == 0 {
        return 0.0;
    }
    let sum: f64 = a.pixels().zip(b.pixels()).map(pixel_delta_e).sum();
    sum / pixels as f64
}

/// The mean and maximum CIEDE2000 ΔE of corresponding sRGB pixels.
/// Returns `None` for empty images or images with different dimensions.
pub fn delta_e_stats(a: &RgbImage, b: &RgbImage) -> Option<(f64, f64)> {
    if a.dimensions() != b.dimensions() || a.is_empty() {
        return None;
    }
    let (sum, max) = a
        .pixels()
        .zip(b.pixels())
        .map(pixel_delta_e)
        .fold((0.0, 0.0_f64), |(sum, max), delta| {
            (sum + delta, max.max(delta))
        });
    Some((sum / a.pixels().len() as f64, max))
}

fn pixel_delta_e((a, b): (&image::Rgb<u8>, &image::Rgb<u8>)) -> f64 {
    if a == b {
        0.0
    } else {
        ciede2000(lab(a.0), lab(b.0))
    }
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

    #[test]
    fn delta_e_stats_counts_matching_pixels_and_keeps_the_peak() {
        let black = RgbImage::new(2, 1);
        let mut mixed = black.clone();
        mixed.put_pixel(1, 0, image::Rgb([255; 3]));
        let (mean, max) = delta_e_stats(&black, &mixed).expect("comparable images");
        assert!((mean - 50.0).abs() < 0.01);
        assert!((max - 100.0).abs() < 0.01);
        assert_eq!(delta_e_stats(&black, &black), Some((0.0, 0.0)));
        assert_eq!(delta_e_stats(&black, &RgbImage::new(1, 2)), None);
    }

    /// The test data of Sharma, Wu and Dalal, "The CIEDE2000 color-difference
    /// formula: implementation notes, supplementary test data, and
    /// mathematical observations" (2005), table 1, to four decimals.
    #[test]
    fn ciede2000_matches_sharmas_test_data() {
        #[rustfmt::skip]
        let pairs: [([f64; 3], [f64; 3], f64); 34] = [
            ([50.0, 2.6772, -79.7751], [50.0, 0.0, -82.7485], 2.0425),
            ([50.0, 3.1571, -77.2803], [50.0, 0.0, -82.7485], 2.8615),
            ([50.0, 2.8361, -74.0200], [50.0, 0.0, -82.7485], 3.4412),
            ([50.0, -1.3802, -84.2814], [50.0, 0.0, -82.7485], 1.0000),
            ([50.0, -1.1848, -84.8006], [50.0, 0.0, -82.7485], 1.0000),
            ([50.0, -0.9009, -85.5211], [50.0, 0.0, -82.7485], 1.0000),
            ([50.0, 0.0, 0.0], [50.0, -1.0, 2.0], 2.3669),
            ([50.0, -1.0, 2.0], [50.0, 0.0, 0.0], 2.3669),
            ([50.0, 2.4900, -0.0010], [50.0, -2.4900, 0.0009], 7.1792),
            ([50.0, 2.4900, -0.0010], [50.0, -2.4900, 0.0010], 7.1792),
            ([50.0, 2.4900, -0.0010], [50.0, -2.4900, 0.0011], 7.2195),
            ([50.0, 2.4900, -0.0010], [50.0, -2.4900, 0.0012], 7.2195),
            ([50.0, -0.0010, 2.4900], [50.0, 0.0009, -2.4900], 4.8045),
            ([50.0, -0.0010, 2.4900], [50.0, 0.0010, -2.4900], 4.8045),
            ([50.0, -0.0010, 2.4900], [50.0, 0.0011, -2.4900], 4.7461),
            ([50.0, 2.5, 0.0], [50.0, 0.0, -2.5], 4.3065),
            ([50.0, 2.5, 0.0], [73.0, 25.0, -18.0], 27.1492),
            ([50.0, 2.5, 0.0], [61.0, -5.0, 29.0], 22.8977),
            ([50.0, 2.5, 0.0], [56.0, -27.0, -3.0], 31.9030),
            ([50.0, 2.5, 0.0], [58.0, 24.0, 15.0], 19.4535),
            ([50.0, 2.5, 0.0], [50.0, 3.1736, 0.5854], 1.0000),
            ([50.0, 2.5, 0.0], [50.0, 3.2972, 0.0], 1.0000),
            ([50.0, 2.5, 0.0], [50.0, 1.8634, 0.5757], 1.0000),
            ([50.0, 2.5, 0.0], [50.0, 3.2592, 0.3350], 1.0000),
            ([60.2574, -34.0099, 36.2677], [60.4626, -34.1751, 39.4387], 1.2644),
            ([63.0109, -31.0961, -5.8663], [62.8187, -29.7946, -4.0864], 1.2630),
            ([61.2901, 3.7196, -5.3901], [61.4292, 2.2480, -4.9620], 1.8731),
            ([35.0831, -44.1164, 3.7933], [35.0232, -40.0716, 1.5901], 1.8645),
            ([22.7233, 20.0904, -46.6940], [23.0331, 14.9730, -42.5619], 2.0373),
            ([36.4612, 47.8580, 18.3852], [36.2715, 50.5065, 21.2231], 1.4146),
            ([90.8027, -2.0831, 1.4410], [91.1528, -1.6435, 0.0447], 1.4441),
            ([90.9257, -0.5406, -0.9208], [88.6381, -0.8985, -0.7239], 1.5381),
            ([6.7747, -0.2908, -2.4247], [5.8714, -0.0985, -2.2286], 0.6377),
            ([2.0776, 0.0795, -1.1350], [0.9033, -0.0636, -0.5514], 0.9082),
        ];
        for (lab1, lab2, expected) in pairs {
            for (x, y) in [(lab1, lab2), (lab2, lab1)] {
                let measured = ciede2000(x, y);
                assert!(
                    (measured - expected).abs() < 5e-5,
                    "{x:?} vs {y:?}: {measured:.4}, expected {expected}"
                );
            }
        }
    }
}
