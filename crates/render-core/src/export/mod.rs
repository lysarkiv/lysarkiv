//! JPEG export (#62): the render, encoded as baseline JPEG in sRGB with an
//! embedded sRGB ICC profile and minimal EXIF, written atomically.

mod batch;
mod exif;
mod icc;
mod naming;
mod write;

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use image::codecs::jpeg::JpegEncoder;
use image::{ExtendedColorType, ImageEncoder};
use image_domain::EditParameters;
use raw_loader::{InspectOptions, RawDecoder};

use crate::render::{RenderControl, RenderError, RenderRequest, Rendered, Timings, render_with};

pub use batch::{BatchSummary, ExportBatch, ExportJob, ExportOutcome, ExportProgress, run_batch};
pub use exif::exif_block;
pub use icc::srgb_icc_profile;
pub use naming::{FilenameTemplate, ORIGINAL_TOKEN, OverwritePolicy, TemplateError};
pub use write::{Placed, TEMP_PREFIX};

/// The default JPEG quality.
pub const DEFAULT_QUALITY: u8 = 90;

/// The output size.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ExportSize {
    /// Every developed pixel.
    #[default]
    Original,
    /// Fit inside this many pixels on the long edge (never upscaled).
    LongEdge(u32),
}

impl ExportSize {
    pub const fn long_edge(self) -> Option<u32> {
        match self {
            Self::Original => None,
            Self::LongEdge(pixels) => Some(pixels),
        }
    }
}

/// How each photo is exported.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ExportOptions {
    pub size: ExportSize,
    /// JPEG quality, 1 to 100.
    pub quality: u8,
    /// Write camera, lens, capture time and exposure EXIF (never GPS).
    pub metadata: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            size: ExportSize::Original,
            quality: DEFAULT_QUALITY,
            metadata: true,
        }
    }
}

impl ExportOptions {
    /// The render an export of a photo with `edits` makes: exactly what
    /// `pwl render --size N` renders for the same settings.
    pub fn render_request(&self, edits: EditParameters) -> RenderRequest {
        RenderRequest {
            edits,
            long_edge: self.size.long_edge(),
            crop: None,
            apply_orientation: true,
        }
    }

    fn validate(&self) -> Result<(), ExportError> {
        if !(1..=100).contains(&self.quality) {
            return Err(ExportError::InvalidQuality(self.quality));
        }
        if self.size == ExportSize::LongEdge(0) {
            return Err(ExportError::Render(RenderError::InvalidSize));
        }
        Ok(())
    }
}

/// Encodes a render as an sRGB JPEG with the embedded sRGB profile and, when
/// given, an EXIF block (TIFF bytes from [`exif_block`]).
pub fn encode_jpeg(
    rendered: &Rendered,
    quality: u8,
    exif: Option<Vec<u8>>,
) -> Result<Vec<u8>, ExportError> {
    if !(1..=100).contains(&quality) {
        return Err(ExportError::InvalidQuality(quality));
    }
    let (width, height) = (rendered.dimensions.width(), rendered.dimensions.height());
    let mut bytes = Vec::with_capacity(rendered.rgb.len() / 4);
    let mut encoder = JpegEncoder::new_with_quality(&mut bytes, quality);
    encoder
        .set_icc_profile(srgb_icc_profile().to_vec())
        .map_err(|error| ExportError::Encode(error.to_string()))?;
    if let Some(exif) = exif {
        encoder
            .set_exif_metadata(exif)
            .map_err(|error| ExportError::Encode(error.to_string()))?;
    }
    encoder
        .write_image(&rendered.rgb, width, height, ExtendedColorType::Rgb8)
        .map_err(|error| ExportError::Encode(error.to_string()))?;
    Ok(bytes)
}

/// One finished export.
#[derive(Clone, Debug)]
pub struct Exported {
    pub placed: Placed,
    pub width: u32,
    pub height: u32,
    pub bytes: usize,
    pub render: Timings,
    pub encode: Duration,
}

/// Renders `source` with `edits`, encodes it and places it at `destination`
/// (a full file path) under `policy`.
pub fn export_jpeg(
    source: &Path,
    edits: EditParameters,
    options: &ExportOptions,
    destination: &Path,
    policy: OverwritePolicy,
    control: &RenderControl<'_>,
) -> Result<Exported, ExportError> {
    export_reserving(
        source,
        edits,
        options,
        destination,
        policy,
        &Default::default(),
        control,
    )
}

pub(crate) fn export_reserving(
    source: &Path,
    edits: EditParameters,
    options: &ExportOptions,
    destination: &Path,
    policy: OverwritePolicy,
    taken: &std::collections::HashSet<PathBuf>,
    control: &RenderControl<'_>,
) -> Result<Exported, ExportError> {
    options.validate()?;
    let rendered = render_with(source, &options.render_request(edits), control)?;
    let started = Instant::now();
    let exif = options.metadata.then(|| {
        let capture = RawDecoder
            .inspect(source, InspectOptions::default())
            .map(|inspection| inspection.capture)
            .unwrap_or_else(|_| raw_loader::CaptureMetadata {
                make: rendered.make.clone(),
                model: rendered.model.clone(),
                ..Default::default()
            });
        exif_block(
            &capture,
            rendered.dimensions.width(),
            rendered.dimensions.height(),
        )
    });
    let bytes = encode_jpeg(&rendered, options.quality, exif)?;
    let encode = started.elapsed();
    let cancelled = || {
        control
            .cancel
            .is_some_and(|cancel| cancel.load(std::sync::atomic::Ordering::Relaxed))
    };
    let placed = write::place(&bytes, destination, policy, taken, cancelled)?;
    Ok(Exported {
        placed,
        width: rendered.dimensions.width(),
        height: rendered.dimensions.height(),
        bytes: bytes.len(),
        render: rendered.timings,
        encode,
    })
}

/// An export failure.
#[derive(Debug)]
pub enum ExportError {
    Render(RenderError),
    InvalidQuality(u8),
    Encode(String),
    Io { path: PathBuf, source: io::Error },
    Cancelled,
}

impl fmt::Display for ExportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Render(source) => write!(formatter, "{source}"),
            Self::InvalidQuality(quality) => {
                write!(formatter, "JPEG quality must be 1 to 100, got {quality}")
            }
            Self::Encode(message) => write!(formatter, "JPEG encoding failed: {message}"),
            Self::Io { path, source } => {
                write!(formatter, "writing {} failed: {source}", path.display())
            }
            Self::Cancelled => write!(formatter, "cancelled"),
        }
    }
}

impl std::error::Error for ExportError {}

impl From<RenderError> for ExportError {
    fn from(source: RenderError) -> Self {
        match source {
            RenderError::Cancelled => Self::Cancelled,
            source => Self::Render(source),
        }
    }
}
