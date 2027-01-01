//! Library-time inspection: capture metadata and the camera's embedded JPEG
//! preview, without decoding or developing the sensor mosaic.
//!
//! This is what a catalog needs to index a folder quickly. It is additive to
//! [`RawDecoder::decode`] and shares its format gate.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use rawler::decoders::{Decoder, RawDecodeParams, RawMetadata};
use rawler::rawimage::RawPhotometricInterpretation;
use rawler::rawsource::RawSource;

use image_domain::Dimensions;
use photo_metadata::PhotoDetails;

use crate::decoder::{
    RawDecodeError, RawDecoder, classify_rawler_error, supported_extension, unsupported_mode,
};
use crate::dynamic_range::AsShotDynamicRange;
use crate::maker::Maker;
use crate::metadata::{AspectRatio, ExifOrientation};

/// What [`RawDecoder::inspect`] extracts in addition to capture metadata.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InspectOptions {
    /// Decode the largest embedded JPEG preview into RGB8 pixels.
    pub embedded_preview: bool,
}

/// Capture metadata read from a RAW file's EXIF and maker data.
///
/// Every field is a plain project-owned value. Text fields are trimmed; empty
/// values are `None`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CaptureMetadata {
    pub make: String,
    pub model: String,
    pub lens: Option<String>,
    /// EXIF `DateTimeOriginal`, as written by the camera
    /// (`YYYY:MM:DD HH:MM:SS`, local time).
    pub capture_time: Option<String>,
    /// EXIF `OffsetTimeOriginal` (for example `+01:00`), when recorded.
    pub capture_utc_offset: Option<String>,
    pub iso: Option<u32>,
    pub f_number: Option<f32>,
    pub exposure_time: Option<ExposureTime>,
    pub focal_length_mm: Option<f32>,
    /// How stored pixels (the mosaic and the embedded preview) are meant to be
    /// displayed. Missing or unreadable tags are `Normal`.
    pub orientation: ExifOrientation,
    /// The stored sensor frame size, the same value
    /// [`crate::CameraMetadata::dimensions`] reports after a full decode.
    /// `None` when the container could not report it without decoding.
    pub dimensions: Option<Dimensions>,
    /// The in-camera image aspect (RAF `RawImageAspectRatio`), in stored
    /// orientation, as [`crate::CameraMetadata::in_camera_aspect`] reports
    /// it. The embedded preview is the whole frame, not cropped to it.
    pub in_camera_aspect: Option<AspectRatio>,
    /// The camera's dynamic range setting (Fujifilm RAF maker notes, #174),
    /// as [`crate::CameraMetadata::dynamic_range`] reports it.
    pub dynamic_range: Option<AsShotDynamicRange>,
    /// Everything else the Info panel shows (#191): full EXIF, the Fujifilm
    /// recipe, embedded IPTC and XMP, read by [`crate::read_metadata`]. A
    /// sidecar is not read here; see [`crate::read_xmp_sidecar`].
    pub details: Box<PhotoDetails>,
    /// Whether the frame is demosaiced (LinearRaw, #279), as far as the
    /// container's geometry says; it caps the tier at Opens.
    pub linear_raw: bool,
}

/// An exposure time as the rational the camera recorded, e.g. 1/250 s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExposureTime {
    pub numerator: u32,
    pub denominator: u32,
}

impl ExposureTime {
    pub fn seconds(self) -> f64 {
        f64::from(self.numerator) / f64::from(self.denominator)
    }

    /// `seconds` as a camera writes it: 1/n below a third of a second,
    /// else tenths. `None` unless positive and finite.
    pub(crate) fn from_seconds(seconds: f64) -> Option<Self> {
        if !(seconds.is_finite() && seconds > 0.0) || seconds > f64::from(u32::MAX / 10) {
            return None;
        }
        let (numerator, denominator) = if seconds < 0.3 {
            (1, (1.0 / seconds).round().min(f64::from(u32::MAX)) as u32)
        } else {
            let tenths = (seconds * 10.0).round() as u32;
            if tenths.is_multiple_of(10) {
                (tenths / 10, 1)
            } else {
                (tenths, 10)
            }
        };
        (denominator > 0).then_some(Self {
            numerator,
            denominator,
        })
    }
}

/// The embedded camera preview, decoded to packed RGB8 in **stored**
/// orientation: apply [`CaptureMetadata::orientation`] to display it.
#[derive(Clone, Debug, PartialEq)]
pub struct EmbeddedPreview {
    dimensions: Dimensions,
    rgb: Vec<u8>,
}

impl EmbeddedPreview {
    /// `rgb` must be `width * height * 3` bytes.
    pub(crate) fn new(dimensions: Dimensions, rgb: Vec<u8>) -> Self {
        debug_assert_eq!(
            rgb.len() as u64,
            u64::from(dimensions.width()) * u64::from(dimensions.height()) * 3
        );
        Self { dimensions, rgb }
    }

    pub fn dimensions(&self) -> Dimensions {
        self.dimensions
    }

    /// Packed RGB8 rows, `width * height * 3` bytes.
    pub fn rgb8(&self) -> &[u8] {
        &self.rgb
    }

    pub fn into_rgb8(self) -> Vec<u8> {
        self.rgb
    }
}

/// The result of [`RawDecoder::inspect`].
#[derive(Clone, Debug, PartialEq)]
pub struct RawInspection {
    pub capture: CaptureMetadata,
    /// `None` when not requested, or when the file has no decodable
    /// embedded preview (the metadata is still valid).
    pub preview: Option<EmbeddedPreview>,
}

impl RawDecoder {
    /// Reads capture metadata and, optionally, the embedded preview of a
    /// supported RAW file without decoding the sensor data.
    ///
    /// The file is opened read-only. Panics inside the third-party parser are
    /// contained and reported as [`RawDecodeError::Malformed`], so one bad
    /// file cannot take down a library scan.
    pub fn inspect(
        &self,
        path: impl AsRef<Path>,
        options: InspectOptions,
    ) -> Result<RawInspection, RawDecodeError> {
        let path = path.as_ref();
        supported_extension(path)?;
        let crate::large::Opened { source, large, .. } =
            contain_panic(path, || crate::large::open(path, None))??;
        inspect_opened(&source, large.as_ref(), path, options)
    }

    /// The embedded preview of a file [`RawDecoder::inspect`] refuses
    /// (#282), and how it is meant to be displayed, so the Library can
    /// show an Unsupported photo. Read without the refusals, with panics
    /// contained; `None` when the file has no preview this crate reads.
    pub fn unsupported_preview(
        &self,
        path: impl AsRef<Path>,
    ) -> Option<(EmbeddedPreview, ExifOrientation)> {
        let path = path.as_ref();
        supported_extension(path).ok()?;
        let source = crate::source::open(path, None).ok()?;
        let maker = Maker::of_file(source.buf());
        // A maker's own JPEG first: rawler panics on some of these files
        // (an X3F's image data is unimplemented).
        if let Some(preview) = contain_panic(path, || maker_preview(maker, source.buf()))
            .ok()
            .flatten()
        {
            let orientation = maker
                .orientation(source.buf())
                .unwrap_or(ExifOrientation::Normal);
            return Some((preview, orientation));
        }
        // rawler's Orientation is kept even when it has no preview: the
        // picture may then be the RGB strip image read below.
        let (preview, orientation) = contain_panic(path, || {
            let decoder = rawler::get_decoder(&source).ok()?;
            let params = RawDecodeParams::default();
            let orientation = decoder
                .raw_metadata(&source, &params)
                .ok()
                .and_then(|metadata| metadata.exif.orientation)
                .map(ExifOrientation::from_exif);
            Some((
                embedded_preview(decoder.as_ref(), &source, &params),
                orientation,
            ))
        })
        .ok()
        .flatten()
        .unwrap_or((None, None));
        let (preview, orientation) = match preview {
            Some(preview) => (preview, orientation),
            None => {
                let (preview, own) = contain_panic(path, || crate::rgb_tiff::largest(source.buf()))
                    .ok()
                    .flatten()?;
                (preview, own.or(orientation))
            }
        };
        let orientation = orientation
            .or_else(|| maker.orientation(source.buf()))
            .unwrap_or(ExifOrientation::Normal);
        Some((preview, orientation))
    }
}

/// [`RawDecoder::inspect`] of a file already opened as `source` (with
/// `large` when it was opened as a proxy), so that a decode can read the
/// same capture metadata without opening the file again.
pub(crate) fn inspect_opened(
    source: &RawSource,
    large: Option<&crate::large::Large>,
    path: &Path,
    options: InspectOptions,
) -> Result<RawInspection, RawDecodeError> {
    let length = source.buf().len();
    if length < 8 {
        return Err(RawDecodeError::Malformed {
            path: path.to_path_buf(),
            message: format!("file is only {length} bytes"),
        });
    }
    let reduced = large.map(crate::large::Large::reduced_size);
    // `rawler` would decode a JPEG XL frame's every tile for its
    // geometry; it reads the frame's proxy instead (#296).
    let proxy = if large.is_none() {
        contain_panic(path, || crate::decoder::jpeg_xl_proxy(source, path))
            .ok()
            .flatten()
    } else {
        None
    };
    let rawler = proxy.as_ref().unwrap_or(source);
    contain_panic(path, || {
        inspect_source(source, rawler, path, options, reduced)
    })?
}

/// `reduced` is the size a frame too large to read whole is read at
/// (#285); the source is then [`crate::large`]'s proxy, whose frame
/// `rawler` sees as 1×1. `rawler` reads `rawler_source`: `source`, or a
/// JPEG XL frame's proxy whose tiles are uncompressed zeros (#296).
fn inspect_source(
    source: &RawSource,
    rawler_source: &RawSource,
    path: &Path,
    options: InspectOptions,
    reduced: Option<(usize, usize)>,
) -> Result<RawInspection, RawDecodeError> {
    let maker = Maker::of_file(source.buf());
    unsupported_mode(maker, source.buf())?;
    let decoder =
        rawler::get_decoder(rawler_source).map_err(|source| classify_rawler_error(source, path))?;
    let params = RawDecodeParams::default();
    let metadata = decoder
        .raw_metadata(rawler_source, &params)
        .map_err(|source| classify_rawler_error(source, path))?;
    // A dummy decode parses the container geometry without reading samples.
    // A mode the decoder refuses (an unknown NEF compression) or the
    // developer cannot read (#275) is refused here too; other failures only
    // cost the dimensions.
    let dummy = match contain_panic(path, || decoder.raw_image(rawler_source, &params, true)) {
        Ok(Err(error)) => match classify_rawler_error(error, path) {
            error @ RawDecodeError::UnsupportedCamera { .. } => return Err(error),
            _ => None,
        },
        Ok(Ok(raw)) => {
            if let Some(message) = crate::support::develop_input_refusal(&raw, source.buf()) {
                return Err(RawDecodeError::UnsupportedCamera { message });
            }
            Some(raw)
        }
        Err(error @ RawDecodeError::UnsupportedCamera { .. }) => return Err(error),
        Err(_) => None,
    };
    let linear_raw = dummy
        .as_ref()
        .is_some_and(|raw| matches!(raw.photometric, RawPhotometricInterpretation::LinearRaw));
    // The size the frame develops to (#519), without the margins some
    // files store around it (a GFX 50R's 8256x6192 is stored 9216x6210).
    let dimensions = dummy.and_then(|raw| {
        let developed = if linear_raw {
            crate::linear::developed_rect_of(&raw)
        } else {
            crate::mosaic::developed_rect_of(&raw)
        };
        let (width, height) = reduced.unwrap_or((developed.width, developed.height));
        Dimensions::new(u32::try_from(width).ok()?, u32::try_from(height).ok()?).ok()
    });
    let exif_orientation = metadata.exif.orientation.is_some();
    let mut capture = capture_metadata(metadata, dimensions);
    capture.linear_raw = linear_raw;
    if capture.capture_time.is_none() {
        capture.capture_time = maker.capture_time(source.buf());
    }
    if !exif_orientation && let Some(orientation) = maker.orientation(source.buf()) {
        capture.orientation = orientation;
    }
    if let Some(exposure) = maker.exposure(source.buf()) {
        capture.iso = capture.iso.or(exposure.iso);
        capture.f_number = capture.f_number.or(exposure.f_number);
        capture.exposure_time = capture
            .exposure_time
            .or_else(|| exposure.exposure_time.and_then(ExposureTime::from_seconds));
        capture.focal_length_mm = capture.focal_length_mm.or(exposure.focal_length_mm);
    }
    capture.in_camera_aspect = maker.in_camera_aspect(source.buf());
    capture.dynamic_range = maker.as_shot_dynamic_range(source.buf());
    capture.details = Box::new(crate::details::read_metadata(source.buf()));
    let preview = if options.embedded_preview {
        contain_panic(path, || {
            embedded_preview(decoder.as_ref(), rawler_source, &params)
        })
        .ok()
        .flatten()
        .or_else(|| maker_preview(maker, source.buf()))
    } else {
        None
    };
    Ok(RawInspection { capture, preview })
}

/// The largest embedded image the container exposes, without demosaicing.
fn embedded_preview(
    decoder: &dyn Decoder,
    source: &RawSource,
    params: &RawDecodeParams,
) -> Option<EmbeddedPreview> {
    let image = [
        Decoder::full_image,
        Decoder::preview_image,
        Decoder::thumbnail_image,
    ]
    .into_iter()
    .find_map(|extract| extract(decoder, source, params).ok().flatten())?;
    let rgb = image.into_rgb8();
    let dimensions = Dimensions::new(rgb.width(), rgb.height()).ok()?;
    Some(EmbeddedPreview {
        dimensions,
        rgb: rgb.into_raw(),
    })
}

/// The embedded JPEG this crate reads where `rawler` exposes no preview
/// (a Canon CRW's, #275).
fn maker_preview(maker: Maker, file: &[u8]) -> Option<EmbeddedPreview> {
    let jpeg = maker.embedded_jpeg(file)?;
    let rgb = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)
        .ok()?
        .into_rgb8();
    let dimensions = Dimensions::new(rgb.width(), rgb.height()).ok()?;
    Some(EmbeddedPreview {
        dimensions,
        rgb: rgb.into_raw(),
    })
}

fn capture_metadata(metadata: RawMetadata, dimensions: Option<Dimensions>) -> CaptureMetadata {
    let exif = metadata.exif;
    let lens = metadata
        .lens
        .map(|lens| join_nonempty(&lens.lens_make, &lens.lens_model))
        .or_else(|| {
            exif.lens_model
                .as_deref()
                .map(|model| join_nonempty(exif.lens_make.as_deref().unwrap_or_default(), model))
        })
        .and_then(nonempty);
    let ratio = |value: Option<rawler::formats::tiff::Rational>| {
        value
            .filter(|value| value.d != 0 && value.n != 0)
            .map(|value| (f64::from(value.n) / f64::from(value.d)) as f32)
    };
    CaptureMetadata {
        make: metadata.make.trim().to_owned(),
        model: metadata.model.trim().to_owned(),
        lens,
        capture_time: exif
            .date_time_original
            .or(exif.create_date)
            .and_then(nonempty),
        capture_utc_offset: exif.offset_time_original.and_then(nonempty),
        iso: exif
            .iso_speed_ratings
            .map(u32::from)
            .or(exif.iso_speed)
            .or(exif.recommended_exposure_index)
            .filter(|iso| *iso > 0),
        f_number: ratio(exif.fnumber),
        exposure_time: exif
            .exposure_time
            .filter(|value| value.d != 0 && value.n != 0)
            .map(|value| ExposureTime {
                numerator: value.n,
                denominator: value.d,
            }),
        focal_length_mm: ratio(exif.focal_length),
        orientation: exif
            .orientation
            .map_or(ExifOrientation::Normal, ExifOrientation::from_exif),
        dimensions,
        in_camera_aspect: None,
        dynamic_range: None,
        details: Box::default(),
        linear_raw: false,
    }
}

fn join_nonempty(make: &str, model: &str) -> String {
    let (make, model) = (make.trim(), model.trim());
    if make.is_empty() || model.starts_with(make) {
        model.to_owned()
    } else {
        format!("{make} {model}")
    }
}

fn nonempty(value: String) -> Option<String> {
    let trimmed = value.trim().trim_end_matches('\0').trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Runs rawler's `work`, turning a panic in its parser (a truncated file
/// can exhaust a bit pump) into [`RawDecodeError::Malformed`], or into
/// [`RawDecodeError::UnsupportedCamera`] when `rawler` refuses an image of
/// more than 500 megapixels (a large scanner DNG, #275).
pub(crate) fn contain_panic<T>(path: &Path, work: impl FnOnce() -> T) -> Result<T, RawDecodeError> {
    catch_unwind(AssertUnwindSafe(work)).map_err(|panic| {
        let cause = panic
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("unknown cause");
        if cause.contains(">500MP") {
            RawDecodeError::UnsupportedCamera {
                message: "images of more than 500 million samples, or 50,000 samples a side, are not supported".to_owned(),
            }
        } else {
            RawDecodeError::Malformed {
                path: path.to_path_buf(),
                message: format!("RAW parser panicked: {cause}"),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::ExposureTime;

    #[test]
    fn seconds_read_as_a_camera_writes_them() {
        let time = |seconds| {
            ExposureTime::from_seconds(seconds).map(|time| (time.numerator, time.denominator))
        };
        assert_eq!(time(2_f64.powf(-6.5)), Some((1, 91)));
        assert_eq!(time(1.0 / 4000.0), Some((1, 4000)));
        assert_eq!(time(0.5), Some((5, 10)));
        assert_eq!(time(2.0), Some((2, 1)));
        assert_eq!(time(1.6), Some((16, 10)));
        for nothing in [0.0, -1.0, f64::NAN, f64::INFINITY, 1e12] {
            assert_eq!(time(nothing), None);
        }
    }
}
