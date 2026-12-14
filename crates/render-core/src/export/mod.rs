//! JPEG export (#62): the render, encoded as baseline JPEG in sRGB with an
//! embedded sRGB ICC profile and the chosen set of Exif, XMP and IPTC-IIM
//! metadata (#191), written atomically.

mod batch;
mod descriptive;
mod exif;
mod icc;
mod metadata_mode;
mod naming;
mod sharpen;
mod write;

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use image::codecs::jpeg::JpegEncoder;
use image::{ExtendedColorType, ImageEncoder};
use image_domain::EditParameters;
use photo_metadata::Descriptive;
use raw_loader::{InspectOptions, RawDecoder};

use crate::render::{RenderControl, RenderError, RenderRequest, Rendered, Timings, render_with};

pub use batch::{
    BatchSummary, ExportBatch, ExportCulling, ExportJob, ExportOutcome, ExportProgress, run_batch,
};
pub use descriptive::embed_descriptive;
pub use exif::{ExifExtras, exif_block};
pub use icc::srgb_icc_profile;
pub use metadata_mode::MetadataMode;
pub use naming::{
    CaptureTime, FilenameTemplate, MAX_PATH_BYTES, MAX_SEGMENT_BYTES, NamingFacts, ORIGINAL_TOKEN,
    OverwritePolicy, RelativePath, TOKENS, TemplateError, sanitise,
};
pub use photo_metadata::{ExportKeywords, KeywordExport};
pub use sharpen::{
    OVERSHOOT_LEVELS, OutputSharpening, SharpenFor, SharpenLevel, SharpenParams, sharpen_rgb8,
};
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
    pub metadata: MetadataMode,
    /// How keywords are written (#228): with their parents, synonyms and
    /// `lr:hierarchicalSubject` paths, or only the assigned ones.
    pub keywords: KeywordExport,
    /// Output sharpening (#300), after the final resize and before
    /// encoding. Off leaves the render's pixels exactly as they are.
    pub sharpening: OutputSharpening,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            size: ExportSize::Original,
            quality: DEFAULT_QUALITY,
            metadata: MetadataMode::All,
            keywords: KeywordExport::WithHierarchy,
            sharpening: OutputSharpening::OFF,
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
    /// Output sharpening (zero when off).
    pub sharpen: Duration,
    pub encode: Duration,
    /// The photo's camera as camera profiles (#254) are matched to it
    /// (`camera_profiles::camera_model`).
    pub camera: String,
}

/// Renders `source` with `edits`, encodes it and places it at `destination`
/// (a full file path) under `policy`. The descriptive metadata is the
/// file's own (an `.xmp` sidecar over the embedded fields).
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
        None,
        None,
        None,
        options,
        destination,
        policy,
        &Default::default(),
        control,
    )
}

/// The EXIF block and descriptive fields an export embeds. `descriptive`
/// overrides the file's own (the catalog's edited values), and `keywords`
/// its keywords, as [`ExportOptions::keywords`] chooses.
fn export_metadata(
    source: &Path,
    rendered: &Rendered,
    descriptive: Option<&Descriptive>,
    culling: Option<&ExportCulling>,
    keywords: Option<&ExportKeywords>,
    options: &ExportOptions,
) -> (Option<Vec<u8>>, Descriptive) {
    let mut capture = RawDecoder
        .inspect(source, InspectOptions::default())
        .map(|inspection| inspection.capture)
        .unwrap_or_else(|_| raw_loader::CaptureMetadata {
            make: rendered.make.clone(),
            model: rendered.model.clone(),
            ..Default::default()
        });
    capture.details.sidecar = raw_loader::read_xmp_sidecar(source);
    let file_descriptive = capture.details.descriptive();
    let mut descriptive = if let Some(descriptive) = descriptive {
        let mut descriptive = descriptive.clone();
        // The catalog cannot edit this field, and older catalogs did not read it.
        if descriptive.creator_contact.is_none() {
            descriptive.creator_contact = file_descriptive.creator_contact;
        }
        descriptive
    } else {
        file_descriptive
    };
    if options.metadata == MetadataMode::CopyrightAndContactOnly {
        return (
            None,
            Descriptive {
                creators: descriptive.creators,
                copyright: descriptive.copyright,
                creator_contact: descriptive.creator_contact,
                ..Descriptive::default()
            },
        );
    }
    if options.metadata == MetadataMode::AllExceptLocation {
        descriptive.location = Default::default();
        descriptive.creator_contact = descriptive
            .creator_contact
            .map(|contact| contact.without_address())
            .filter(|contact| !contact.is_empty())
            .map(Box::new);
    }
    if let Some(culling) = culling {
        descriptive.rating = Some(culling.rating);
        descriptive.label.clone_from(&culling.label);
    }
    let descriptive = with_keywords(descriptive, keywords, options.keywords);
    let gps = (options.metadata == MetadataMode::All)
        .then(|| capture.details.gps())
        .flatten();
    let exif = exif_block(
        &capture,
        ExifExtras {
            descriptive: Some(&descriptive),
            gps: gps.as_ref(),
        },
        rendered.dimensions.width(),
        rendered.dimensions.height(),
    );
    (Some(exif), descriptive)
}

/// `descriptive` with the keywords `choice` writes: `keywords`' lists when
/// given; otherwise its own flat keywords, and its paths only with
/// hierarchy.
pub fn with_keywords(
    mut descriptive: Descriptive,
    keywords: Option<&ExportKeywords>,
    choice: KeywordExport,
) -> Descriptive {
    match keywords {
        Some(keywords) => {
            descriptive.keywords = keywords.subjects(choice).to_vec();
            descriptive.hierarchical_keywords = keywords.paths(choice).to_vec();
        }
        None if choice == KeywordExport::LeavesOnly => descriptive.hierarchical_keywords.clear(),
        None => {}
    }
    descriptive
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn export_reserving(
    source: &Path,
    edits: EditParameters,
    descriptive: Option<&Descriptive>,
    culling: Option<&ExportCulling>,
    keywords: Option<&ExportKeywords>,
    options: &ExportOptions,
    destination: &Path,
    policy: OverwritePolicy,
    taken: &write::Taken,
    control: &RenderControl<'_>,
) -> Result<Exported, ExportError> {
    options.validate()?;
    let mut rendered = render_with(source, &options.render_request(edits), control)?;
    let started = Instant::now();
    if let Some(params) = options.sharpening.active() {
        rendered.rgb = sharpen_rgb8(&rendered.rgb, rendered.dimensions.width(), params, control)?;
    }
    let sharpen = started.elapsed();
    let started = Instant::now();
    let bytes = if options.metadata == MetadataMode::None {
        encode_jpeg(&rendered, options.quality, None)?
    } else {
        let (exif, descriptive) =
            export_metadata(source, &rendered, descriptive, culling, keywords, options);
        embed_descriptive(encode_jpeg(&rendered, options.quality, exif)?, &descriptive)
    };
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
        sharpen,
        encode,
        camera: camera_profiles::camera_model(&rendered.make, &rendered.model),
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
