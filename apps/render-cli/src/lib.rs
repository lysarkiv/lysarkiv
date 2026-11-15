//! Headless rendering of one RAW file through the durable develop path.
//!
//! The pipeline is the desktop app's, minus the window:
//!
//! 1. `raw-loader` decodes the file and retains its mosaic in a
//!    [`MosaicSource`] that develops as the settings' process version defines.
//! 2. Horizontal strips of the requested rectangle are developed with
//!    [`MosaicSource::develop_region`], which is bit-identical to the same
//!    rectangle of `RawDeveloper::develop_as_shot` (the app's develop), so no
//!    whole-frame RGB buffer is needed for a fit or crop render.
//! 3. A fit render area-averages the strips in scene-linear light. A 1:1
//!    render (no `long_edge`, or one at least the image's long edge) passes the
//!    developed values through unchanged.
//! 4. The EXIF orientation is applied, then
//!    [`viewport_renderer::render_reference`], the CPU reference of the app's
//!    viewport pass, applies the develop settings (exposure) and the
//!    linear-to-sRGB display conversion at the output's own size.

use std::fmt;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use develop_settings::{CONTROLS, DevelopSettings, SettingsError};
use image_domain::{Dimensions, DomainError, WorkingLinearRgb};
use raw_loader::{
    DevelopError, ExifOrientation, MosaicSource, PixelRect, RawDecodeError, RawDecoder,
};
use viewport_renderer::render_reference;

/// Developed-frame rows per strip. A GFX 50R strip is about 26 MB of RGB
/// `f32` plus the demosaic margin.
const STRIP_ROWS: u32 = 256;

/// What to render.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderRequest {
    pub settings: DevelopSettings,
    /// Fit the image (or the crop) inside this many pixels on its long edge.
    /// Never upscales.
    pub long_edge: Option<u32>,
    /// A rectangle of the displayed (oriented, unless `apply_orientation` is
    /// false) full-resolution frame.
    pub crop: Option<PixelRect>,
    pub apply_orientation: bool,
}

impl Default for RenderRequest {
    fn default() -> Self {
        Self {
            settings: DevelopSettings::default(),
            long_edge: None,
            crop: None,
            apply_orientation: true,
        }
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

/// Wall-clock time per stage.
#[derive(Clone, Copy, Debug, Default)]
pub struct Timings {
    /// RAW decode into a retained mosaic.
    pub decode: Duration,
    /// Strip develop and scene-linear resampling.
    pub develop: Duration,
    /// Orientation, exposure and the sRGB display conversion.
    pub display: Duration,
}

/// Renders the RAW at `path`.
pub fn render(path: &Path, request: &RenderRequest) -> Result<Rendered, RenderError> {
    let edits = request.settings.to_edit_parameters()?;
    if request.long_edge == Some(0) {
        return Err(RenderError::InvalidSize);
    }

    let started = Instant::now();
    let source = MosaicSource::for_process(RawDecoder.decode(path)?, edits.process)?;
    let decode = started.elapsed();

    let metadata = source.metadata();
    let orientation = if request.apply_orientation {
        metadata.orientation
    } else {
        ExifOrientation::Normal
    };
    let stored = source.developed_dimensions();
    let frame = orientation.displayed_dimensions(stored);
    let region = match request.crop {
        None => PixelRect::new(0, 0, stored.width(), stored.height()),
        Some(crop) => {
            if !crop.fits_in(frame.width(), frame.height()) {
                return Err(RenderError::InvalidCrop { crop, frame });
            }
            stored_rect(orientation, crop, stored)
        }
    };
    let output = fit_dimensions(region.width, region.height, request.long_edge)?;

    let started = Instant::now();
    let developed = develop_resampled(&source, region, output)?;
    let develop = started.elapsed();
    let (make, model) = (metadata.make.clone(), metadata.model.clone());
    drop(source);

    let started = Instant::now();
    let oriented = orient(developed, orientation)?;
    let dimensions = oriented.dimensions();
    let rgba = render_reference(&oriented, dimensions, edits);
    let rgb = rgba
        .chunks_exact(4)
        .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
        .collect();
    let display = started.elapsed();

    Ok(Rendered {
        dimensions,
        rgb,
        make,
        model,
        orientation,
        frame,
        timings: Timings {
            decode,
            develop,
            display,
        },
    })
}

/// Writes an 8-bit sRGB PNG.
pub fn write_png(path: &Path, rendered: &Rendered) -> Result<(), RenderError> {
    let file = std::fs::File::create(path).map_err(|source| RenderError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let mut encoder = png::Encoder::new(
        std::io::BufWriter::new(file),
        rendered.dimensions.width(),
        rendered.dimensions.height(),
    );
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&rendered.rgb)?;
    writer.finish()?;
    Ok(())
}

/// Applies one `KEY=VALUE` develop-control override. `KEY` is a registry id
/// such as `light.exposure`, or its last segment (`exposure`). Values outside
/// the control's range are rejected rather than clamped.
pub fn apply_assignment(
    settings: &mut DevelopSettings,
    assignment: &str,
) -> Result<(), RenderError> {
    let Some((key, value)) = assignment.split_once('=') else {
        return Err(RenderError::InvalidAssignment(assignment.to_string()));
    };
    let key = key.trim();
    let control = CONTROLS
        .iter()
        .find(|control| {
            let id = control.id.as_str();
            id == key || id.rsplit('.').next() == Some(key)
        })
        .ok_or_else(|| RenderError::UnknownControl(key.to_string()))?;
    let value: f32 = value
        .trim()
        .parse()
        .map_err(|_| RenderError::InvalidAssignment(assignment.to_string()))?;
    if !value.is_finite() || value < control.minimum || value > control.maximum {
        return Err(RenderError::OutOfRange {
            control: control.id.as_str(),
            value,
            minimum: control.minimum,
            maximum: control.maximum,
        });
    }
    control.set(&mut settings.adjustments, value)?;
    Ok(())
}

/// Parses `X,Y,W,H`.
pub fn parse_crop(text: &str) -> Result<PixelRect, RenderError> {
    let values: Vec<u32> = text
        .split(',')
        .map(|part| part.trim().parse())
        .collect::<Result<_, _>>()
        .map_err(|_| RenderError::InvalidCropSyntax(text.to_string()))?;
    match values[..] {
        [x, y, width, height] if width > 0 && height > 0 => Ok(PixelRect::new(x, y, width, height)),
        _ => Err(RenderError::InvalidCropSyntax(text.to_string())),
    }
}

/// The size of a `width` x `height` image fitted inside `long_edge`, never
/// larger than the input.
pub fn fit_dimensions(
    width: u32,
    height: u32,
    long_edge: Option<u32>,
) -> Result<Dimensions, RenderError> {
    let long = width.max(height);
    let Some(target) = long_edge.filter(|&target| target < long) else {
        return Ok(Dimensions::new(width, height)?);
    };
    if target == 0 {
        return Err(RenderError::InvalidSize);
    }
    let scaled = |side: u32| {
        let side = (u64::from(side) * u64::from(target) + u64::from(long) / 2) / u64::from(long);
        (side as u32).max(1)
    };
    Ok(Dimensions::new(scaled(width), scaled(height))?)
}

/// The stored-frame rectangle shown by `displayed`, a rectangle of the
/// displayed frame.
fn stored_rect(
    orientation: ExifOrientation,
    displayed: PixelRect,
    stored: Dimensions,
) -> PixelRect {
    let (width, height) = (stored.width(), stored.height());
    let (ax, ay) = orientation.stored_coordinate(displayed.x, displayed.y, width, height);
    let (bx, by) = orientation.stored_coordinate(
        displayed.x + displayed.width - 1,
        displayed.y + displayed.height - 1,
        width,
        height,
    );
    PixelRect::new(
        ax.min(bx),
        ay.min(by),
        ax.abs_diff(bx) + 1,
        ay.abs_diff(by) + 1,
    )
}

/// For each input sample, the (at most two) output samples it overlaps and
/// the overlap in output-sample units. With `output == input` every sample
/// maps to itself with weight exactly 1.
fn area_map(input: u32, output: u32) -> Vec<[(u32, f32); 2]> {
    let scale = f64::from(output) / f64::from(input);
    (0..input)
        .map(|index| {
            let start = f64::from(index) * scale;
            let end = f64::from(index + 1) * scale;
            let first = (start.floor() as u32).min(output - 1);
            let boundary = f64::from(first + 1);
            if end <= boundary || first + 1 >= output {
                [(first, (end - start) as f32), (first, 0.0)]
            } else {
                [
                    (first, (boundary - start) as f32),
                    (first + 1, (end - boundary) as f32),
                ]
            }
        })
        .collect()
}

fn weight_sums(map: &[[(u32, f32); 2]], output: u32) -> Vec<f32> {
    let mut sums = vec![0.0_f32; output as usize];
    for taps in map {
        for &(index, weight) in taps {
            sums[index as usize] += weight;
        }
    }
    sums
}

/// Develops `region` (developed-frame coordinates) in parallel strips and
/// area-averages it to `output` in scene-linear light.
fn develop_resampled(
    source: &MosaicSource,
    region: PixelRect,
    output: Dimensions,
) -> Result<WorkingLinearRgb, RenderError> {
    let (out_width, out_height) = (output.width() as usize, output.height() as usize);
    let x_map = area_map(region.width, output.width());
    let y_map = area_map(region.height, output.height());
    let accumulator = Mutex::new(vec![[0.0_f32; 3]; output.pixel_count()?]);
    let strips = region.height.div_ceil(STRIP_ROWS) as usize;
    let next = AtomicUsize::new(0);
    let workers = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(strips);

    let develop_strip = |strip: usize| -> Result<(), RenderError> {
        let top = strip as u32 * STRIP_ROWS;
        let rows = STRIP_ROWS.min(region.height - top);
        let developed =
            source.develop_region(PixelRect::new(region.x, region.y + top, region.width, rows))?;
        let first_row = y_map[top as usize][0].0 as usize;
        let last_row = y_map[(top + rows - 1) as usize]
            .iter()
            .filter(|tap| tap.1 > 0.0)
            .map(|tap| tap.0 as usize)
            .max()
            .unwrap_or(first_row);
        let mut partial = vec![[0.0_f32; 3]; (last_row - first_row + 1) * out_width];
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
                let start = (out_row as usize - first_row) * out_width;
                for (target, sum) in partial[start..start + out_width].iter_mut().zip(&row_sum) {
                    for channel in 0..3 {
                        target[channel] += sum[channel] * weight;
                    }
                }
            }
        }
        let mut accumulator = accumulator
            .lock()
            .map_err(|_| RenderError::WorkerPanicked)?;
        for (target, value) in accumulator[first_row * out_width..]
            .iter_mut()
            .zip(&partial)
        {
            for channel in 0..3 {
                target[channel] += value[channel];
            }
        }
        Ok(())
    };

    thread::scope(|scope| -> Result<(), RenderError> {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| -> Result<(), RenderError> {
                    loop {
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
        for handle in handles {
            handle.join().map_err(|_| RenderError::WorkerPanicked)??;
        }
        Ok(())
    })?;

    let x_sums = weight_sums(&x_map, output.width());
    let y_sums = weight_sums(&y_map, output.height());
    let mut pixels = accumulator
        .into_inner()
        .map_err(|_| RenderError::WorkerPanicked)?;
    for (row, row_pixels) in pixels.chunks_exact_mut(out_width).enumerate() {
        debug_assert!(row < out_height);
        for (pixel, x_sum) in row_pixels.iter_mut().zip(&x_sums) {
            let weight = x_sum * y_sums[row];
            for value in pixel.iter_mut() {
                *value /= weight;
            }
        }
    }
    Ok(WorkingLinearRgb::new(output, pixels)?)
}

/// The displayed image of a stored `image`.
fn orient(
    image: WorkingLinearRgb,
    orientation: ExifOrientation,
) -> Result<WorkingLinearRgb, RenderError> {
    let stored = image.dimensions();
    if orientation == ExifOrientation::Normal {
        return Ok(image);
    }
    let displayed = orientation.displayed_dimensions(stored);
    let source = image.pixels();
    let mut pixels = Vec::with_capacity(displayed.pixel_count()?);
    for v in 0..displayed.height() {
        for u in 0..displayed.width() {
            let (x, y) = orientation.stored_coordinate(u, v, stored.width(), stored.height());
            pixels.push(source[y as usize * stored.width() as usize + x as usize]);
        }
    }
    Ok(WorkingLinearRgb::new(displayed, pixels)?)
}

/// A render failure.
#[derive(Debug)]
pub enum RenderError {
    Decode(RawDecodeError),
    Develop(DevelopError),
    Domain(DomainError),
    Settings(SettingsError),
    UnknownControl(String),
    InvalidAssignment(String),
    OutOfRange {
        control: &'static str,
        value: f32,
        minimum: f32,
        maximum: f32,
    },
    InvalidCropSyntax(String),
    InvalidCrop {
        crop: PixelRect,
        frame: Dimensions,
    },
    InvalidSize,
    Io {
        path: String,
        source: std::io::Error,
    },
    Png(png::EncodingError),
    WorkerPanicked,
}

impl fmt::Display for RenderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decode(source) => write!(formatter, "{source}"),
            Self::Develop(source) => write!(formatter, "{source}"),
            Self::Domain(source) => write!(formatter, "invalid image: {source}"),
            Self::Settings(source) => write!(formatter, "invalid develop settings: {source}"),
            Self::UnknownControl(key) => {
                let known: Vec<_> = CONTROLS.iter().map(|control| control.id.as_str()).collect();
                write!(
                    formatter,
                    "unknown develop control '{key}'; known controls: {}",
                    known.join(", ")
                )
            }
            Self::InvalidAssignment(text) => {
                write!(formatter, "expected KEY=NUMBER, got '{text}'")
            }
            Self::OutOfRange {
                control,
                value,
                minimum,
                maximum,
            } => write!(
                formatter,
                "{control}={value} is outside {minimum}..={maximum}"
            ),
            Self::InvalidCropSyntax(text) => {
                write!(
                    formatter,
                    "expected --crop X,Y,W,H with W,H > 0, got '{text}'"
                )
            }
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
            Self::InvalidSize => write!(formatter, "--size must be at least 1"),
            Self::Io { path, source } => write!(formatter, "writing {path} failed: {source}"),
            Self::Png(source) => write!(formatter, "PNG encoding failed: {source}"),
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

impl From<png::EncodingError> for RenderError {
    fn from(source: png::EncodingError) -> Self {
        Self::Png(source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewport_renderer::linear_to_srgb;

    #[test]
    fn identity_area_map_is_exact() {
        for (index, taps) in area_map(7, 7).iter().enumerate() {
            assert_eq!(taps[0], (index as u32, 1.0));
            assert_eq!(taps[1].1, 0.0);
        }
    }

    #[test]
    fn area_map_conserves_every_input_sample() {
        for (input, output) in [(10, 3), (8256, 512), (4038, 349), (5, 4)] {
            let map = area_map(input, output);
            let total: f64 = map
                .iter()
                .flat_map(|taps| taps.iter().map(|tap| f64::from(tap.1)))
                .sum();
            assert!(
                (total - f64::from(output)).abs() < 1e-3,
                "{input}->{output}"
            );
            let sums = weight_sums(&map, output);
            assert!(sums.iter().all(|sum| (sum - 1.0).abs() < 1e-4));
        }
    }

    #[test]
    fn fit_keeps_aspect_and_never_upscales() -> Result<(), RenderError> {
        assert_eq!(
            fit_dimensions(8256, 6192, Some(512))?,
            Dimensions::new(512, 384)?
        );
        assert_eq!(
            fit_dimensions(4038, 5920, Some(1000))?,
            Dimensions::new(682, 1000)?
        );
        assert_eq!(
            fit_dimensions(300, 200, Some(4000))?,
            Dimensions::new(300, 200)?
        );
        assert_eq!(fit_dimensions(300, 200, None)?, Dimensions::new(300, 200)?);
        Ok(())
    }

    #[test]
    fn display_at_native_size_is_a_per_pixel_transform() -> Result<(), DomainError> {
        for (width, height) in [(1, 1), (7, 3), (3, 7), (1000, 1), (333, 211)] {
            let dimensions = Dimensions::new(width, height)?;
            let pixels: Vec<[f32; 3]> = (0..width * height)
                .map(|index| {
                    let value = index as f32 / (width * height) as f32;
                    [value, 1.0 - value, value * 0.5]
                })
                .collect();
            let image = WorkingLinearRgb::new(dimensions, pixels.clone())?;
            let edits = DevelopSettings::default()
                .to_edit_parameters()
                .expect("default settings");
            let rendered = render_reference(&image, dimensions, edits);
            for (pixel, bytes) in pixels.iter().zip(rendered.chunks_exact(4)) {
                for channel in 0..3 {
                    let expected = (linear_to_srgb(pixel[channel]) * 255.0).round() as u8;
                    assert_eq!(bytes[channel], expected, "{width}x{height}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn orientation_rotates_pixels_and_crops_map_back() -> Result<(), DomainError> {
        // Stored 3x2: values are the stored index.
        let stored = Dimensions::new(3, 2)?;
        let image = WorkingLinearRgb::new(
            stored,
            (0..6).map(|index| [index as f32, 0.0, 0.0]).collect(),
        )?;
        let rotated = orient(image, ExifOrientation::Rotate90Cw).expect("orient");
        assert_eq!(rotated.dimensions(), Dimensions::new(2, 3)?);
        // Stored rows [0 1 2] / [3 4 5] rotated clockwise: [3 0] / [4 1] / [5 2].
        let values: Vec<f32> = rotated.pixels().iter().map(|pixel| pixel[0]).collect();
        assert_eq!(values, [3.0, 0.0, 4.0, 1.0, 5.0, 2.0]);

        // The displayed bottom row (stored right column) maps back exactly.
        let crop = stored_rect(
            ExifOrientation::Rotate90Cw,
            PixelRect::new(0, 2, 2, 1),
            stored,
        );
        assert_eq!(crop, PixelRect::new(2, 0, 1, 2));
        Ok(())
    }

    #[test]
    fn assignments_accept_short_and_full_ids_and_reject_bad_values() {
        let mut settings = DevelopSettings::default();
        apply_assignment(&mut settings, "exposure=0.5").expect("short id");
        assert_eq!(settings.adjustments.light.exposure_ev, 0.5);
        apply_assignment(&mut settings, "light.exposure=-1.25").expect("full id");
        assert_eq!(settings.adjustments.light.exposure_ev, -1.25);
        assert!(matches!(
            apply_assignment(&mut settings, "exposure=6"),
            Err(RenderError::OutOfRange { .. })
        ));
        assert!(matches!(
            apply_assignment(&mut settings, "contrast=1"),
            Err(RenderError::UnknownControl(_))
        ));
        assert!(matches!(
            apply_assignment(&mut settings, "exposure"),
            Err(RenderError::InvalidAssignment(_))
        ));
        assert!(matches!(
            apply_assignment(&mut settings, "exposure=NaN"),
            Err(RenderError::OutOfRange { .. })
        ));
        assert_eq!(settings.adjustments.light.exposure_ev, -1.25);
    }

    #[test]
    fn crop_syntax() {
        assert_eq!(
            parse_crop("1, 2,3,4").expect("valid"),
            PixelRect::new(1, 2, 3, 4)
        );
        for bad in ["1,2,3", "1,2,0,4", "a,b,c,d", "1,2,3,4,5", "-1,2,3,4"] {
            assert!(parse_crop(bad).is_err(), "{bad}");
        }
    }
}
