//! JPEG export (#62): the render, encoded as baseline JPEG in sRGB (or
//! Display P3) with the matching embedded ICC profile and the chosen set of
//! Exif, XMP and IPTC-IIM metadata (#191), written atomically.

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
use std::sync::Arc;
use std::time::{Duration, Instant};

use image::codecs::jpeg::JpegEncoder;
use image::{ExtendedColorType, ImageEncoder};
use image_domain::{EditParameters, OutputSpace};
use photo_metadata::Descriptive;
use raw_loader::{CaptureMetadata, InspectOptions, MosaicSource, RawDecoder};

use crate::render::{
    RenderControl, RenderError, RenderRequest, Rendered, SourceScale, Timings, develop_source,
    render_source, source_options,
};

pub use batch::{
    BatchSummary, DecodedSource, ExportBatch, ExportCulling, ExportJob, ExportOutcome,
    ExportProgress, run_batch, run_batch_with_steps,
};
pub use descriptive::embed_descriptive;
pub use exif::{ExifExtras, exif_block};
pub use icc::{display_p3_icc_profile, icc_profile, srgb_icc_profile};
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
    /// The colour space of the file: sRGB (the default), or Display P3,
    /// which keeps colours outside sRGB that P3 holds. The file embeds the
    /// matching ICC profile.
    pub colour_space: OutputSpace,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            size: ExportSize::Original,
            quality: DEFAULT_QUALITY,
            metadata: MetadataMode::All,
            keywords: KeywordExport::WithHierarchy,
            sharpening: OutputSharpening::OFF,
            colour_space: OutputSpace::Srgb,
        }
    }
}

impl ExportOptions {
    /// The render an export of a photo with `edits` makes.
    pub fn render_request(&self, edits: EditParameters) -> RenderRequest {
        RenderRequest {
            edits,
            long_edge: self.size.long_edge(),
            crop: None,
            apply_orientation: true,
            output: self.colour_space,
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

/// Encodes a render as a JPEG with the embedded ICC profile of its colour
/// space ([`Rendered::output`]: sRGB or Display P3) and, when given, an
/// EXIF block (TIFF bytes from [`exif_block`]).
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
        .set_icc_profile(icc_profile(rendered.output).to_vec())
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
    /// Whether it rendered from a source already decoded (the photo open
    /// in Develop) rather than decoding the file again.
    pub reused_decode: bool,
    /// Output sharpening (zero when off).
    pub sharpen: Duration,
    /// Reading the capture metadata to embed (zero when none is embedded).
    pub metadata: Duration,
    pub encode: Duration,
    /// Writing the file and moving it into place.
    pub write: Duration,
    /// The photo's camera as camera profiles (#254) are matched to it
    /// (`camera_profiles::camera_model`).
    pub camera: String,
}

impl Exported {
    /// Each stage's wall time, for a log line: "decode 1200 ms, develop
    /// 850 ms, ...". Develop includes the final pass and orientation.
    pub fn stage_times(&self) -> String {
        let ms = |duration: Duration| duration.as_millis();
        let decode = if self.reused_decode {
            "decode reused".to_owned()
        } else {
            format!("decode {} ms", ms(self.render.decode))
        };
        format!(
            "{decode}, develop {} ms, sharpen {} ms, metadata {} ms, encode {} ms, write {} ms",
            ms(self.render.develop),
            ms(self.sharpen),
            ms(self.metadata),
            ms(self.encode),
            ms(self.write),
        )
    }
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
    let prepared = prepare_source(source, None, edits, options, control)?;
    finish_export(
        source,
        prepared,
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
    capture: Option<&CaptureMetadata>,
    rendered: &Rendered,
    descriptive: Option<&Descriptive>,
    culling: Option<&ExportCulling>,
    keywords: Option<&ExportKeywords>,
    options: &ExportOptions,
) -> (Option<Vec<u8>>, Descriptive) {
    // The decode read it from the open file; opening it again can mean
    // fetching the whole original again from a network share.
    let mut capture = capture.cloned().unwrap_or_else(|| {
        RawDecoder
            .inspect(source, InspectOptions::default())
            .map(|inspection| inspection.capture)
            .unwrap_or_else(|_| CaptureMetadata {
                make: rendered.make.clone(),
                model: rendered.model.clone(),
                ..Default::default()
            })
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
            colour_space: rendered.output,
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

struct PreparedSource {
    mosaic: Arc<MosaicSource>,
    decode: Duration,
    reused_decode: bool,
}

fn prepare_source(
    source: &Path,
    decoded: Option<&DecodedSource>,
    edits: EditParameters,
    options: &ExportOptions,
    control: &RenderControl<'_>,
) -> Result<PreparedSource, ExportError> {
    options.validate()?;
    if control.cancelled() {
        return Err(ExportError::Cancelled);
    }
    let started = Instant::now();
    let decoded = decoded.filter(|decoded| reusable(&decoded.0, source, &edits));
    let mosaic = if let Some(decoded) = decoded {
        Arc::clone(&decoded.0)
    } else {
        control.report(crate::RenderStep::Reading);
        Arc::new(develop_source(source, edits, control)?)
    };
    Ok(PreparedSource {
        mosaic,
        decode: started.elapsed(),
        reused_decode: decoded.is_some(),
    })
}

#[allow(clippy::too_many_arguments)]
fn finish_export(
    source: &Path,
    prepared: PreparedSource,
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
    if control.cancelled() {
        return Err(ExportError::Cancelled);
    }
    let request = options.render_request(edits);
    let mosaic = prepared.mosaic;
    let mut rendered = render_source(&mosaic, &request, SourceScale::Developed, control)?;
    rendered.timings.decode = prepared.decode;
    let started = Instant::now();
    if let Some(params) = options.sharpening.active() {
        rendered.rgb = sharpen_rgb8(&rendered.rgb, rendered.dimensions.width(), params, control)?;
    }
    let sharpen = started.elapsed();
    let started = Instant::now();
    control.report(crate::RenderStep::Encoding);
    let embedded = (options.metadata != MetadataMode::None).then(|| {
        export_metadata(
            source,
            mosaic.camera().capture(),
            &rendered,
            descriptive,
            culling,
            keywords,
            options,
        )
    });
    let metadata = started.elapsed();
    let started = Instant::now();
    let bytes = match embedded {
        None => encode_jpeg(&rendered, options.quality, None)?,
        Some((exif, descriptive)) => {
            embed_descriptive(encode_jpeg(&rendered, options.quality, exif)?, &descriptive)
        }
    };
    let encode = started.elapsed();
    let cancelled = || {
        control
            .cancel
            .is_some_and(|cancel| cancel.load(std::sync::atomic::Ordering::Relaxed))
    };
    control.report(crate::RenderStep::Writing);
    let started = Instant::now();
    let placed = write::place(&bytes, destination, policy, taken, cancelled)?;
    let write = started.elapsed();
    Ok(Exported {
        placed,
        width: rendered.dimensions.width(),
        height: rendered.dimensions.height(),
        bytes: bytes.len(),
        render: rendered.timings,
        reused_decode: prepared.reused_decode,
        sharpen,
        metadata,
        encode,
        write,
        camera: camera_profiles::camera_model(&rendered.make, &rendered.model),
    })
}

/// Whether `decoded` (for example the photo open in Develop) can stand in
/// for decoding `source` again: it was decoded from that path, develops as
/// `edits` need, and the file has not changed since.
fn reusable(decoded: &MosaicSource, source: &Path, edits: &EditParameters) -> bool {
    decoded.metadata().source == source
        && decoded.develops_as(source_options(edits))
        && decoded.camera().file_unchanged()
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
