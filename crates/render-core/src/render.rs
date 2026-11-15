//! The strip-streamed render: develop, resample, orient and finish each
//! output row once.

use std::fmt;
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use develop_pyramid::StageParams;
use develop_settings::{DevelopSettings, SettingsError};
use image_domain::{Dimensions, DomainError, EditParameters};
use raw_loader::{
    DevelopError, ExifOrientation, MosaicSource, PixelRect, RawDecodeError, RawDecoder,
};
use viewport_renderer::{final_pass_rgb8, linear_stage};

use crate::geometry::{
    area_map, displayed_coordinate, fit_dimensions, output_rows, stored_rect, weight_sums,
};

/// Developed-frame rows per strip. A GFX 50R strip is about 26 MB of RGB
/// `f32` plus the demosaic margin.
pub const STRIP_ROWS: u32 = 256;

/// What to render.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderRequest {
    /// The photo's validated edits under its own process version
    /// ([`DevelopSettings::to_edit_parameters`]).
    pub edits: EditParameters,
    /// Fit the image (or the crop) inside this many pixels on its long edge.
    /// Never upscales; `None` renders every developed pixel.
    pub long_edge: Option<u32>,
    /// A rectangle of the displayed (oriented, unless `apply_orientation` is
    /// false) full-resolution frame.
    pub crop: Option<PixelRect>,
    pub apply_orientation: bool,
}

impl RenderRequest {
    /// A full-size, oriented render of `settings`.
    pub fn for_settings(settings: &DevelopSettings) -> Result<Self, RenderError> {
        Ok(Self {
            edits: settings.to_edit_parameters()?,
            ..Self::default()
        })
    }
}

impl Default for RenderRequest {
    /// Neutral settings under the latest process, full size, oriented.
    fn default() -> Self {
        Self {
            edits: DevelopSettings::default()
                .to_edit_parameters()
                .expect("the default settings are valid"),
            long_edge: None,
            crop: None,
            apply_orientation: true,
        }
    }
}

/// How a render runs, independent of what it produces.
#[derive(Clone, Copy, Debug, Default)]
pub struct RenderControl<'a> {
    /// Strip workers; `None` uses every available core.
    pub workers: Option<NonZeroUsize>,
    /// Checked before each strip; once set the render stops with
    /// [`RenderError::Cancelled`].
    pub cancel: Option<&'a AtomicBool>,
}

impl RenderControl<'_> {
    fn cancelled(&self) -> bool {
        self.cancel
            .is_some_and(|cancel| cancel.load(Ordering::Relaxed))
    }
}

/// An 8-bit sRGB render.
#[derive(Clone, Debug)]
pub struct Rendered {
    pub dimensions: Dimensions,
    /// Tightly packed RGB rows.
    pub rgb: Vec<u8>,
    pub make: String,
    pub model: String,
    /// The orientation that was applied (`Normal` when disabled).
    pub orientation: ExifOrientation,
    /// The whole developed frame as displayed, i.e. the crop's coordinate
    /// space.
    pub frame: Dimensions,
    pub timings: Timings,
}

/// Time per stage.
#[derive(Clone, Copy, Debug, Default)]
pub struct Timings {
    /// RAW decode into a retained mosaic (wall clock).
    pub decode: Duration,
    /// Strip develop, resampling and the final pass (wall clock).
    pub develop: Duration,
    /// Of `develop`: the linear stage, final pass and orientation, summed
    /// over workers (CPU time).
    pub display: Duration,
}

/// Renders the RAW at `path` with every core.
pub fn render(path: &Path, request: &RenderRequest) -> Result<Rendered, RenderError> {
    render_with(path, request, &RenderControl::default())
}

/// Renders the RAW at `path`.
pub fn render_with(
    path: &Path,
    request: &RenderRequest,
    control: &RenderControl<'_>,
) -> Result<Rendered, RenderError> {
    if request.long_edge == Some(0) {
        return Err(RenderError::InvalidSize);
    }
    if control.cancelled() {
        return Err(RenderError::Cancelled);
    }
    let edits = request.edits;

    let started = Instant::now();
    let source = develop_source(path, edits)?;
    let decode = started.elapsed();

    let plan = OutputPlan::new(&source, request)?;
    let stages = StageParams::from_edits(edits);
    let started = Instant::now();
    let (rgb, display) = develop_to_rgb8(&source, &plan, &stages, control)?;
    let develop = started.elapsed();
    let metadata = source.metadata();

    Ok(Rendered {
        dimensions: plan.output,
        rgb,
        make: metadata.make.clone(),
        model: metadata.model.clone(),
        orientation: plan.orientation,
        frame: plan.frame,
        timings: Timings {
            decode,
            develop,
            display,
        },
    })
}

/// The source stage: decode and fix what the photo's process does at the
/// sensor. `preview-service`'s develop service opens photos the same way.
fn develop_source(path: &Path, edits: EditParameters) -> Result<MosaicSource, RenderError> {
    Ok(MosaicSource::for_process(
        RawDecoder.decode(path)?,
        edits.process,
    )?)
}

/// Where the output's pixels come from. This is the one place render
/// geometry is resolved; settings geometry (#61's crop and straighten)
/// belongs here.
struct OutputPlan {
    orientation: ExifOrientation,
    /// The displayed full frame.
    frame: Dimensions,
    /// The developed-frame (stored) rectangle to develop.
    region: PixelRect,
    /// The output size in stored orientation.
    stored_output: Dimensions,
    /// The output size as displayed.
    output: Dimensions,
}

impl OutputPlan {
    fn new(source: &MosaicSource, request: &RenderRequest) -> Result<Self, RenderError> {
        let orientation = if request.apply_orientation {
            source.metadata().orientation
        } else {
            ExifOrientation::Normal
        };
        let stored = source.developed_dimensions();
        let frame = orientation.displayed_dimensions(stored);
        let region = match request.crop {
            None => PixelRect::new(0, 0, stored.width(), stored.height()),
            Some(crop) => {
                if crop.width == 0
                    || crop.height == 0
                    || !crop.fits_in(frame.width(), frame.height())
                {
                    return Err(RenderError::InvalidCrop { crop, frame });
                }
                stored_rect(orientation, crop, stored)
            }
        };
        let stored_output = fit_dimensions(region.width, region.height, request.long_edge)?;
        Ok(Self {
            orientation,
            frame,
            region,
            stored_output,
            output: orientation.displayed_dimensions(stored_output),
        })
    }
}

/// Output rows in flight: rows still waiting for a strip, and the scene-linear
/// sums received so far.
struct RowStore {
    pending: Vec<u32>,
    sums: Vec<Option<Vec<[f32; 3]>>>,
}

/// Develops `plan.region` in parallel strips, area-averages it to
/// `plan.stored_output` in scene-linear light, and finishes each output row
/// (linear stage, final pass, orientation) as soon as its last strip is in.
fn develop_to_rgb8(
    source: &MosaicSource,
    plan: &OutputPlan,
    stages: &StageParams,
    control: &RenderControl<'_>,
) -> Result<(Vec<u8>, Duration), RenderError> {
    let region = plan.region;
    let output = plan.stored_output;
    let out_width = output.width() as usize;
    let x_map = area_map(region.width, output.width());
    let y_map = area_map(region.height, output.height());
    let x_sums = weight_sums(&x_map, output.width());
    let y_sums = weight_sums(&y_map, output.height());
    let strips = region.height.div_ceil(STRIP_ROWS) as usize;
    let strip_rows = |strip: usize| {
        let top = strip as u32 * STRIP_ROWS;
        (top, STRIP_ROWS.min(region.height - top))
    };

    let mut pending = vec![0_u32; output.height() as usize];
    for strip in 0..strips {
        let (top, rows) = strip_rows(strip);
        let (first, last) = output_rows(&y_map, top, rows);
        for count in &mut pending[first..=last] {
            *count += 1;
        }
    }
    let store = Mutex::new(RowStore {
        sums: vec![None; pending.len()],
        pending,
    });
    let target = Mutex::new(vec![0_u8; plan.output.pixel_count()? * 3]);
    let display_nanos = AtomicU64::new(0);
    let linear = (!stages.linear.is_identity()).then_some(stages.linear.matrix);
    let final_pass = stages.final_pass;
    // The spatial stage is the identity in every process so far; a spatial
    // operator must be applied here, per strip, with its halo.
    debug_assert!(stages.spatial.is_identity());

    let finish_row = |row: usize, sums: Vec<[f32; 3]>| -> Result<(), RenderError> {
        let started = Instant::now();
        let y_sum = y_sums[row];
        let bytes: Vec<[u8; 3]> = sums
            .iter()
            .zip(&x_sums)
            .map(|(sum, x_sum)| {
                let weight = x_sum * y_sum;
                let mut pixel = sum.map(|value| value / weight);
                if let Some(matrix) = linear {
                    pixel = linear_stage(matrix, pixel);
                }
                final_pass_rgb8(pixel, final_pass.exposure_scale, final_pass.tone_curve)
            })
            .collect();
        let displayed_width = plan.output.width() as usize;
        {
            let mut target = target.lock().map_err(|_| RenderError::WorkerPanicked)?;
            for (x, pixel) in bytes.iter().enumerate() {
                let (u, v) = displayed_coordinate(
                    plan.orientation,
                    x as u32,
                    row as u32,
                    output.width(),
                    output.height(),
                );
                let start = (v as usize * displayed_width + u as usize) * 3;
                target[start..start + 3].copy_from_slice(pixel);
            }
        }
        display_nanos.fetch_add(
            u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
        Ok(())
    };

    let develop_strip = |strip: usize| -> Result<(), RenderError> {
        let (top, rows) = strip_rows(strip);
        let developed =
            source.develop_region(PixelRect::new(region.x, region.y + top, region.width, rows))?;
        let (first, last) = output_rows(&y_map, top, rows);
        let mut partial = vec![vec![[0.0_f32; 3]; out_width]; last - first + 1];
        let mut row_sum = vec![[0.0_f32; 3]; out_width];
        for (row, pixels) in developed
            .pixels()
            .chunks_exact(region.width as usize)
            .enumerate()
        {
            row_sum.fill([0.0; 3]);
            for (pixel, taps) in pixels.iter().zip(&x_map) {
                for &(column, weight) in taps {
                    let sum = &mut row_sum[column as usize];
                    for channel in 0..3 {
                        sum[channel] += pixel[channel] * weight;
                    }
                }
            }
            for &(out_row, weight) in &y_map[top as usize + row] {
                if weight == 0.0 {
                    continue;
                }
                let target = &mut partial[out_row as usize - first];
                for (target, sum) in target.iter_mut().zip(&row_sum) {
                    for channel in 0..3 {
                        target[channel] += sum[channel] * weight;
                    }
                }
            }
        }
        drop(developed);

        let mut ready = Vec::new();
        {
            let mut store = store.lock().map_err(|_| RenderError::WorkerPanicked)?;
            for (offset, sums) in partial.into_iter().enumerate() {
                let row = first + offset;
                store.pending[row] -= 1;
                let merged = match store.sums[row].take() {
                    None => sums,
                    Some(mut earlier) => {
                        for (target, value) in earlier.iter_mut().zip(&sums) {
                            for channel in 0..3 {
                                target[channel] += value[channel];
                            }
                        }
                        earlier
                    }
                };
                if store.pending[row] == 0 {
                    ready.push((row, merged));
                } else {
                    store.sums[row] = Some(merged);
                }
            }
        }
        for (row, sums) in ready {
            finish_row(row, sums)?;
        }
        Ok(())
    };

    let next = AtomicUsize::new(0);
    let cancelled = AtomicBool::new(false);
    let workers = control
        .workers
        .map_or_else(
            || thread::available_parallelism().map_or(1, usize::from),
            usize::from,
        )
        .clamp(1, strips.max(1));
    thread::scope(|scope| -> Result<(), RenderError> {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| -> Result<(), RenderError> {
                    loop {
                        if control.cancelled() {
                            cancelled.store(true, Ordering::Relaxed);
                            next.store(strips, Ordering::Relaxed);
                            return Err(RenderError::Cancelled);
                        }
                        let strip = next.fetch_add(1, Ordering::Relaxed);
                        if strip >= strips {
                            return Ok(());
                        }
                        if let Err(error) = develop_strip(strip) {
                            next.store(strips, Ordering::Relaxed);
                            return Err(error);
                        }
                    }
                })
            })
            .collect();
        let mut first_error = None;
        for handle in handles {
            let result = handle.join().map_err(|_| RenderError::WorkerPanicked)?;
            if let Err(error) = result {
                first_error.get_or_insert(error);
            }
        }
        match first_error {
            Some(_) if cancelled.load(Ordering::Relaxed) => Err(RenderError::Cancelled),
            Some(error) => Err(error),
            None => Ok(()),
        }
    })?;

    let rgb = target
        .into_inner()
        .map_err(|_| RenderError::WorkerPanicked)?;
    let display = Duration::from_nanos(display_nanos.load(Ordering::Relaxed));
    Ok((rgb, display))
}

/// A render failure.
#[derive(Debug)]
pub enum RenderError {
    Decode(RawDecodeError),
    Develop(DevelopError),
    Domain(DomainError),
    Settings(SettingsError),
    InvalidCrop { crop: PixelRect, frame: Dimensions },
    InvalidSize,
    Cancelled,
    WorkerPanicked,
}

impl fmt::Display for RenderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decode(source) => write!(formatter, "{source}"),
            Self::Develop(source) => write!(formatter, "{source}"),
            Self::Domain(source) => write!(formatter, "invalid image: {source}"),
            Self::Settings(source) => write!(formatter, "invalid develop settings: {source}"),
            Self::InvalidCrop { crop, frame } => write!(
                formatter,
                "crop {}x{} at ({}, {}) is outside the {}x{} displayed frame",
                crop.width,
                crop.height,
                crop.x,
                crop.y,
                frame.width(),
                frame.height()
            ),
            Self::InvalidSize => write!(formatter, "the output size must be at least 1"),
            Self::Cancelled => write!(formatter, "cancelled"),
            Self::WorkerPanicked => write!(formatter, "a develop worker panicked"),
        }
    }
}

impl std::error::Error for RenderError {}

impl From<RawDecodeError> for RenderError {
    fn from(source: RawDecodeError) -> Self {
        Self::Decode(source)
    }
}

impl From<DevelopError> for RenderError {
    fn from(source: DevelopError) -> Self {
        Self::Develop(source)
    }
}

impl From<DomainError> for RenderError {
    fn from(source: DomainError) -> Self {
        Self::Domain(source)
    }
}

impl From<SettingsError> for RenderError {
    fn from(source: SettingsError) -> Self {
        Self::Settings(source)
    }
}
