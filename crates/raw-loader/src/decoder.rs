//! RAW decoding of the formats in [`crate::formats::RAW_FORMATS`], wrapping
//! `rawler` behind an opaque, project-owned boundary.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rawler::RawImage;
use rawler::decoders::RawDecodeParams;
use rawler::rawimage::{RawImageData, RawPhotometricInterpretation, WhiteLevel};
use rawler::rawsource::RawSource;

use image_domain::{Dimensions, DomainError};

use crate::developer::DevelopError;
use crate::formats::{RawFormat, extension_list, raw_format};
use crate::gain_map::GainTableMap;
use crate::inspect::{CaptureMetadata, contain_panic};
use crate::jxl::{JpegXlDecoding, JpegXlFrame};
use crate::maker::Maker;
use crate::metadata::{CameraMetadata, ExifOrientation, MakerNoteIso};
use crate::region::PixelRect;

#[cfg(test)]
#[path = "exposure_tests.rs"]
mod exposure_tests;

/// An opaquely decoded RAW frame plus its project-owned metadata.
///
/// The underlying `rawler::RawImage` is crate-private: no other durable
/// crate can observe or depend on `rawler` types through this handle.
#[derive(Clone)]
pub struct CameraRaw {
    pub(crate) raw: RawImage,
    metadata: CameraMetadata,
    /// Whether `raw`'s mosaic has had lateral chromatic aberration corrected
    /// (#167), so that no develop corrects it twice.
    pub(crate) chromatic_corrected: bool,
    /// A JPEG XL compressed LinearRaw DNG's codestreams (#290), kept so
    /// `raw` can be decoded scene-linear or tone-mapped from them.
    jpeg_xl: Option<Arc<JpegXlFrame>>,
    /// What [`RawDecoder::inspect`] reads of the file, read from the same
    /// open file during the decode; `None` when it could not be read.
    capture: Option<Arc<CaptureMetadata>>,
    /// The file's size and modification time when it was decoded.
    stamp: FileStamp,
    /// How `raw`'s samples are decoded from `jpeg_xl`: tone-mapped as
    /// `rawler` decodes them, until [`Self::decode_jpeg_xl_as`] changes it;
    /// `None` while a re-decode is unfinished (it was cancelled or failed),
    /// when the samples are a mix of both.
    jpeg_xl_decoding: Option<JpegXlDecoding>,
    /// A three-colour DNG's own camera colour (balance and calibration
    /// folded in), which process 19 develops with; `None` for other files.
    pub(crate) dng_colour: Option<crate::dng::DngColour>,
}

impl CameraRaw {
    pub fn metadata(&self) -> &CameraMetadata {
        &self.metadata
    }

    /// Whether the file this frame was decoded from is still as it was
    /// then: the same size and modification time. Checks the file system.
    pub fn file_unchanged(&self) -> bool {
        std::fs::metadata(&self.metadata.source)
            .is_ok_and(|metadata| FileStamp::from_metadata(&metadata) == self.stamp)
    }

    /// The capture metadata [`RawDecoder::inspect`] would read (without a
    /// preview), read while the file was open for this decode, so an export
    /// need not open the file again. `None` when it could not be read.
    pub fn capture(&self) -> Option<&CaptureMetadata> {
        self.capture.as_deref()
    }

    /// Whether this frame's mosaic has had lateral chromatic aberration
    /// corrected: it was taken from a [`crate::MosaicSource`] that applies
    /// [`crate::ChromaticCorrection::Embedded`] with a usable profile. Every
    /// develop of such a frame is corrected, whatever its options.
    pub fn is_chromatic_corrected(&self) -> bool {
        self.chromatic_corrected
    }

    /// The in-camera aspect crop in developed-frame pixels (stored
    /// orientation), or `None` when the file records no aspect ratio. Equal
    /// to the whole developed frame when the camera's aspect matches it.
    pub fn in_camera_aspect_crop(&self) -> Result<Option<PixelRect>, DevelopError> {
        let Some(aspect) = self.metadata.in_camera_aspect else {
            return Ok(None);
        };
        let developed = self.developed_sensor_rect()?;
        let frame = Dimensions::new(
            u32::try_from(developed.width).map_err(|_| DomainError::DimensionsTooLarge)?,
            u32::try_from(developed.height).map_err(|_| DomainError::DimensionsTooLarge)?,
        )?;
        Ok(Some(aspect.centred_crop(frame)))
    }

    /// Sets [`CameraMetadata::iso`] as `choice` defines (#288): the maker's
    /// ISO where EXIF records none, or none.
    pub(crate) fn denoise_by(&mut self, choice: MakerNoteIso) {
        self.metadata.iso = choice.iso(&self.metadata);
    }

    /// How this frame's samples are decoded when it is a JPEG XL
    /// compressed LinearRaw DNG (#290), `None` for every other file and
    /// while a re-decode is unfinished. [`RawDecoder::decode`] returns
    /// [`JpegXlDecoding::ToneMapped`] samples, as `rawler` decodes them.
    pub fn jpeg_xl_decoding(&self) -> Option<JpegXlDecoding> {
        self.jpeg_xl.as_ref().and(self.jpeg_xl_decoding)
    }

    /// Whether this frame develops as `decoding` defines without decoding
    /// again: it is not a JPEG XL frame, or its samples and metadata are
    /// already decoded so.
    pub fn is_decoded_as(&self, decoding: JpegXlDecoding) -> bool {
        self.jpeg_xl.is_none() || self.jpeg_xl_decoding == Some(decoding)
    }

    /// Whether the samples depend on the [`JpegXlDecoding`]: a JPEG XL
    /// frame of XYB-encoded (lossy) codestreams. Only its gain table map
    /// and embedded profile depend on it otherwise.
    pub fn jpeg_xl_decoding_changes_samples(&self) -> bool {
        self.jpeg_xl.as_ref().is_some_and(|frame| frame.redecodes())
    }

    /// Decodes a JPEG XL compressed LinearRaw DNG's samples again as
    /// `decoding` defines, in place, and sets the metadata that depends on
    /// it: the gain table map and embedded profile apply only to
    /// scene-linear samples ([`JpegXlDecoding::Linear`]). Nothing changes
    /// for any other file or when the frame is already so decoded.
    ///
    /// Tiles decode on every core; `cancel` is checked between them. On
    /// [`DevelopError::Cancelled`] or any other error the samples are left
    /// partly decoded and the next call decodes every tile again.
    pub fn decode_jpeg_xl_as(
        &mut self,
        decoding: JpegXlDecoding,
        cancel: Option<&AtomicBool>,
    ) -> Result<(), DevelopError> {
        let Some(frame) = self.jpeg_xl.clone() else {
            return Ok(());
        };
        if self.jpeg_xl_decoding == Some(decoding) {
            return Ok(());
        }
        if frame.redecodes() {
            self.jpeg_xl_decoding = None;
            frame.decode_into(&mut self.raw, decoding, cancel, &[])?;
        }
        let linear = decoding == JpegXlDecoding::Linear;
        self.metadata.gain_table_map = frame.gain_table_map.clone().filter(|_| linear);
        self.metadata.embedded_profile = frame.embedded_profile.filter(|_| linear);
        self.jpeg_xl_decoding = Some(decoding);
        Ok(())
    }
}

/// Decodes supported RAW files into an opaque [`CameraRaw`].
#[derive(Clone, Copy, Debug, Default)]
pub struct RawDecoder;

impl RawDecoder {
    /// Decodes the RAW file at `path`.
    ///
    /// Only the extensions in [`crate::formats::RAW_FORMATS`] are accepted,
    /// matched case-insensitively; every other extension is rejected before
    /// any file content is read. A file that does not decode to a mosaic the
    /// developer reads is refused as [`RawDecodeError::UnsupportedCamera`]
    /// with the reason (#275).
    pub fn decode(&self, path: impl AsRef<Path>) -> Result<CameraRaw, RawDecodeError> {
        self.decode_with(path, None)
    }

    /// [`Self::decode`], returning [`RawDecodeError::Cancelled`] once
    /// `cancel` is set (#234). `rawler`'s decompression is one call that
    /// cannot be interrupted, so `cancel` is checked before the file is
    /// read, between network read chunks, and between the decoder's stages.
    pub fn decode_with(
        &self,
        path: impl AsRef<Path>,
        cancel: Option<&AtomicBool>,
    ) -> Result<CameraRaw, RawDecodeError> {
        self.decode_as(path, JpegXlDecoding::ToneMapped, cancel)
    }

    /// [`Self::decode_with`], a JPEG XL compressed LinearRaw DNG's samples
    /// decoded as `jpeg_xl` defines (#290), for a photo whose process is
    /// known: for [`JpegXlDecoding::Linear`] an XYB frame's codestreams are
    /// then decoded once, scene-linear, rather than tone-mapped by `rawler`
    /// and again (#296); `rawler` still reads everything else. Every other file
    /// decodes as [`Self::decode_with`] decodes it, and the frame is the
    /// same as [`Self::decode_with`]'s after
    /// [`CameraRaw::decode_jpeg_xl_as`] `jpeg_xl`.
    pub fn decode_as(
        &self,
        path: impl AsRef<Path>,
        jpeg_xl: JpegXlDecoding,
        cancel: Option<&AtomicBool>,
    ) -> Result<CameraRaw, RawDecodeError> {
        let path = path.as_ref();
        let checkpoint = || {
            if cancelled(cancel) {
                Err(RawDecodeError::Cancelled)
            } else {
                Ok(())
            }
        };
        supported_extension(path)?;
        checkpoint()?;

        let crate::large::Opened {
            source: file,
            large,
            stamp,
        } = contain_panic(path, || crate::large::open(path, cancel))??;
        let length = file.buf().len();
        if length < 8 {
            return Err(RawDecodeError::Malformed {
                path: path.to_path_buf(),
                message: format!("file is only {length} bytes"),
            });
        }
        let maker = Maker::of_file(file.buf());
        unsupported_mode(maker, file.buf())?;
        // A JPEG XL frame's codestreams are kept so its samples can be
        // decoded scene-linear or tone-mapped (#290); its gain map and
        // embedded tone curve apply only to a scene-linear decode. `rawler`
        // decodes them tone-mapped, faster than they decode here; for a
        // scene-linear decode of an XYB frame it reads a proxy whose raw
        // image is uncompressed zeros instead, and they are decoded once
        // below (#296).
        let jpeg_xl_compressed = large.is_none() && crate::dng::jpeg_xl_compressed(file.buf());
        let frame = if jpeg_xl_compressed {
            contain_panic(path, || {
                JpegXlFrame::read(
                    file.buf(),
                    GainTableMap::read(file.buf()).map(Arc::new),
                    crate::dng::embedded_profile(file.buf()),
                )
            })?
            .map(Arc::new)
        } else {
            None
        };
        let proxy = match &frame {
            Some(frame) if jpeg_xl == JpegXlDecoding::Linear => {
                contain_panic(path, || frame.proxy(file.buf()))?
                    .map(|bytes| RawSource::new_from_shared_vec(Arc::new(bytes)).with_path(path))
            }
            _ => None,
        };
        let source = proxy.as_ref().unwrap_or(&file);
        let decoder = contain_panic(path, || rawler::get_decoder(source))?
            .map_err(|source| classify_rawler_error(source, path))?;
        checkpoint()?;
        let mut raw = contain_panic(path, || {
            decoder.raw_image(source, &RawDecodeParams::default(), false)
        })?
        .map_err(|source| classify_rawler_error(source, path))?;
        if let Some(message) = crate::support::develop_input_refusal(&raw, file.buf()) {
            return Err(RawDecodeError::UnsupportedCamera { message });
        }
        if let Some(large) = &large {
            contain_panic(path, || large.read_into(&mut raw, cancel))??;
        }
        let linear = matches!(raw.photometric, RawPhotometricInterpretation::LinearRaw);
        // A float frame's white is 1.0 (the DNG SDK's), whatever `rawler`
        // derives from its bits (#285).
        if linear && matches!(raw.data, RawImageData::Float(_)) {
            raw.whitelevel = WhiteLevel(vec![1; raw.cpp]);
        }
        let dng_rendering = linear && !jpeg_xl_compressed;
        let frame = frame.filter(|_| linear && raw.cpp == 3);
        // The fingerprint reads tone-mapped samples, as `rawler` decodes
        // them: from the decode itself, or computed beside a scene-linear one.
        let mut tone_mapped = None;
        let decoded_as = match (&frame, &proxy) {
            (Some(frame), Some(_)) => {
                let samples = match &raw.data {
                    RawImageData::Integer(samples) => samples.len(),
                    RawImageData::Float(samples) => samples.len(),
                };
                let at: Vec<usize> = fingerprint_indices(samples).collect();
                tone_mapped = Some(
                    contain_panic(path, || frame.decode_into(&mut raw, jpeg_xl, cancel, &at))?
                        .map_err(|error| decode_failed(error, path))?,
                );
                Some(jpeg_xl)
            }
            (Some(_), None) => Some(JpegXlDecoding::ToneMapped),
            (None, Some(_)) => {
                return Err(RawDecodeError::Malformed {
                    path: path.to_path_buf(),
                    message: "the JPEG XL raw image is not the one decoded".to_owned(),
                });
            }
            (None, None) => None,
        };
        let linear_jpeg_xl = decoded_as == Some(JpegXlDecoding::Linear);
        if linear && raw.cpp == 3 {
            crate::dng::fold_analog_balance(
                file.buf(),
                raw.color_matrix.values_mut(),
                &mut raw.wb_coeffs,
            );
        }
        checkpoint()?;
        // Orientation and ISO are metadata only; a file whose EXIF cannot be
        // read still develops, shown as stored and denoised as base ISO. A
        // CRW records no EXIF: its CIFF ISO is kept apart, and only a source
        // opened for process 16 denoises by it (#288, `MakerNoteIso`).
        let exif = decoder
            .raw_metadata(source, &RawDecodeParams::default())
            .ok()
            .map(|metadata| metadata.exif);
        let orientation = exif
            .as_ref()
            .and_then(|exif| exif.orientation)
            .map(ExifOrientation::from_exif)
            .or_else(|| maker.orientation(file.buf()))
            .unwrap_or(ExifOrientation::Normal);
        let iso = exif.and_then(|exif| {
            exif.iso_speed_ratings
                .map(u32::from)
                .or(exif.iso_speed)
                .or(exif.recommended_exposure_index)
                .filter(|iso| *iso > 0)
        });

        let maker_note_iso = if iso.is_none() {
            maker
                .exposure(source.buf())
                .and_then(|exposure| exposure.iso)
        } else {
            None
        };

        let dng_colour = if raw.cpp == 3 || !linear {
            crate::dng::dng_colour(file.buf())
        } else {
            None
        };
        let width = u32::try_from(raw.width).map_err(|_| DomainError::DimensionsTooLarge)?;
        let height = u32::try_from(raw.height).map_err(|_| DomainError::DimensionsTooLarge)?;
        let metadata = CameraMetadata {
            make: raw.clean_make.clone(),
            model: raw.clean_model.clone(),
            dimensions: Dimensions::new(width, height)?,
            bits_per_sample: raw.bps,
            components_per_pixel: raw.cpp,
            photometric: format!("{:?}", raw.photometric),
            black_level: format!("{:?}", raw.blacklevel),
            white_level: format!("{:?}", raw.whitelevel),
            as_shot_white_balance: raw.wb_coeffs,
            orientation,
            iso,
            maker_note_iso,
            in_camera_aspect: maker.in_camera_aspect(file.buf()),
            embedded_lens: Box::new(maker.embedded_lens_data(
                file.buf(),
                crate::support::file_tier(&raw.clean_make, &raw.clean_model, path, linear),
            )),
            dynamic_range: maker.as_shot_dynamic_range(file.buf()),
            raw_exposure_bias: maker.raw_exposure_bias(file.buf()),
            baseline_exposure: if linear {
                crate::dng::baseline_exposure(file.buf())
            } else {
                None
            },
            gain_table_map: if dng_rendering {
                GainTableMap::read(file.buf()).map(Arc::new)
            } else if linear_jpeg_xl {
                frame
                    .as_ref()
                    .and_then(|frame| frame.gain_table_map.clone())
            } else {
                None
            },
            embedded_profile: if dng_rendering && raw.cpp == 3 {
                crate::dng::embedded_profile(file.buf())
            } else if linear_jpeg_xl {
                frame.as_ref().and_then(|frame| frame.embedded_profile)
            } else {
                None
            },
            decode_reduction: large.as_ref().map(|large| large.factor() as u32),
            fingerprint: fingerprint(&raw, tone_mapped.as_deref()),
            source: path.to_path_buf(),
        };

        // Read while the file is still open: an export embeds it, and
        // opening an original again can mean fetching it again from a
        // network share.
        let capture = crate::inspect::inspect_opened(
            &file,
            large.as_ref(),
            path,
            crate::InspectOptions::default(),
        )
        .ok()
        .map(|inspection| Arc::new(inspection.capture));

        let mut camera = CameraRaw {
            raw,
            metadata,
            capture,
            stamp,
            chromatic_corrected: false,
            jpeg_xl_decoding: decoded_as,
            jpeg_xl: frame,
            dng_colour,
        };
        // A frame `rawler` decoded (not XYB, or not patched into a proxy) is
        // decoded so, or takes the metadata of that decoding, here.
        camera
            .decode_jpeg_xl_as(jpeg_xl, cancel)
            .map_err(|error| decode_failed(error, path))?;
        Ok(camera)
    }
}

/// A JPEG XL compressed LinearRaw DNG's proxy for `rawler`
/// ([`JpegXlFrame::proxy`]), so that what it reads of `file` besides the
/// samples is read without decoding them (#296); `None` for any other file.
pub(crate) fn jpeg_xl_proxy(file: &RawSource, path: &Path) -> Option<RawSource> {
    if !crate::dng::jpeg_xl_compressed(file.buf()) {
        return None;
    }
    let frame = JpegXlFrame::read(file.buf(), None, None)?;
    let proxy = frame.proxy(file.buf())?;
    Some(RawSource::new_from_shared_vec(Arc::new(proxy)).with_path(path))
}

/// A file's size and modification time, to tell whether it changed after
/// it was decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
}

impl FileStamp {
    pub(crate) fn from_metadata(metadata: &std::fs::Metadata) -> Self {
        Self {
            len: metadata.len(),
            modified: metadata.modified().ok(),
        }
    }
}

/// A [`DevelopError`] from decoding JPEG XL codestreams, as a decode error.
fn decode_failed(error: DevelopError, path: &Path) -> RawDecodeError {
    match error {
        DevelopError::Cancelled => RawDecodeError::Cancelled,
        error => RawDecodeError::Malformed {
            path: path.to_path_buf(),
            message: error.to_string(),
        },
    }
}

/// Mosaic samples [`fingerprint`] reads, spread evenly over the mosaic.
const FINGERPRINT_SAMPLES: usize = 4096;

/// The indices of the samples [`fingerprint`] reads among `samples`.
fn fingerprint_indices(samples: usize) -> impl Iterator<Item = usize> {
    (0..samples).step_by((samples / FINGERPRINT_SAMPLES).max(1))
}

/// The photo's content identity (#265, [`CameraMetadata::fingerprint`]):
/// FNV-1a over the camera's names, the mosaic's size and
/// [`FINGERPRINT_SAMPLES`] samples of the decoded mosaic, read before any
/// correction changes it. A JPEG XL frame's are its samples tone-mapped, as
/// `rawler` decodes them, whatever its decoding (`tone_mapped`, at
/// [`fingerprint_indices`]), so it is the same in every process (#296).
fn fingerprint(raw: &RawImage, tone_mapped: Option<&[u16]>) -> u64 {
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(PRIME);
        }
    };
    feed(raw.clean_make.as_bytes());
    feed(&[0]);
    feed(raw.clean_model.as_bytes());
    feed(&[0]);
    feed(&(raw.width as u64).to_le_bytes());
    feed(&(raw.height as u64).to_le_bytes());
    match (tone_mapped, &raw.data) {
        (Some(samples), _) => {
            for sample in samples {
                feed(&sample.to_le_bytes());
            }
        }
        (None, RawImageData::Integer(samples)) => {
            for index in fingerprint_indices(samples.len()) {
                feed(&samples[index].to_le_bytes());
            }
        }
        (None, RawImageData::Float(samples)) => {
            for index in fingerprint_indices(samples.len()) {
                feed(&samples[index].to_bits().to_le_bytes());
            }
        }
    }
    hash
}

/// Whether `cancel` is set.
pub(crate) fn cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|cancel| cancel.load(Ordering::Relaxed))
}

/// Rejects every extension not in [`crate::formats::RAW_FORMATS`]
/// (case-insensitive) before any file content is read.
pub(crate) fn supported_extension(path: &Path) -> Result<&'static RawFormat, RawDecodeError> {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    raw_format(extension).ok_or_else(|| RawDecodeError::UnsupportedFormat {
        extension: extension.to_string(),
    })
}

/// Rejects, as an unsupported mode, a file its maker's reader refuses
/// before it is decoded: a High Efficiency NEF (#274), a Nikon Scan film
/// scan or a Sigma X3F (#275).
pub(crate) fn unsupported_mode(maker: Maker, file: &[u8]) -> Result<(), RawDecodeError> {
    match maker.unsupported_mode(file) {
        Some(message) => Err(RawDecodeError::UnsupportedCamera { message }),
        None => Ok(()),
    }
}

pub(crate) fn classify_rawler_error(source: rawler::RawlerError, path: &Path) -> RawDecodeError {
    match source {
        rawler::RawlerError::Unsupported { .. } => RawDecodeError::UnsupportedCamera {
            message: source.to_string(),
        },
        // `rawler`'s NEF decoder names compressions it cannot read.
        rawler::RawlerError::DecoderFailed(ref message)
            if message.starts_with("NEF compression")
                || message.starts_with("unknown nef compression") =>
        {
            RawDecodeError::UnsupportedCamera {
                message: source.to_string(),
            }
        }
        rawler::RawlerError::DecoderFailed(_) => RawDecodeError::Malformed {
            path: path.to_path_buf(),
            message: source.to_string(),
        },
    }
}

/// A failure while decoding a RAW file.
#[derive(Debug)]
pub enum RawDecodeError {
    /// The file could not be opened or read.
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The path's extension is not one of the supported RAW formats.
    UnsupportedFormat { extension: String },
    /// The RAW camera or shooting mode is not supported by the decoder.
    UnsupportedCamera { message: String },
    /// The file could not be decoded, e.g. it is truncated or corrupt.
    Malformed { path: PathBuf, message: String },
    /// The decoded frame's metadata did not satisfy this crate's domain
    /// invariants (for example, dimensions too large to be addressable).
    InvalidDomain(DomainError),
    /// The decode was cancelled ([`RawDecoder::decode_with`]).
    Cancelled,
}

impl RawDecodeError {
    /// A few words on why, for a banner: "file truncated", "unsupported
    /// format"…
    pub fn reason(&self) -> &'static str {
        match self {
            Self::Io { source, .. } => match source.kind() {
                std::io::ErrorKind::NotFound => "file missing",
                std::io::ErrorKind::PermissionDenied => "permission denied",
                _ => "file unreadable",
            },
            Self::UnsupportedFormat { .. } => "unsupported format",
            Self::UnsupportedCamera { .. } => "unsupported camera",
            Self::Malformed { message, .. } if is_truncation(message) => "file truncated",
            Self::Malformed { .. } => "file corrupt",
            Self::InvalidDomain(_) => "invalid image data",
            Self::Cancelled => "cancelled",
        }
    }
}

/// Whether a decoder message says the data ended early: rawler reads
/// "behind EOF" or exhausts a bit pump; tiny files are caught first.
fn is_truncation(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    ["eof", "end of file", "buffer exhausted", "file is only"]
        .iter()
        .any(|sign| message.contains(sign))
}

impl fmt::Display for RawDecodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(formatter, "opening RAW {} failed: {source}", path.display())
            }
            Self::UnsupportedFormat { extension } => write!(
                formatter,
                "unsupported RAW format '.{extension}'; accepted formats are {}",
                extension_list()
            ),
            Self::UnsupportedCamera { message } => {
                write!(formatter, "unsupported RAW camera or mode: {message}")
            }
            Self::Malformed { path, message } => write!(
                formatter,
                "RAW decode failed for {}: {message}",
                path.display()
            ),
            Self::InvalidDomain(source) => write!(formatter, "invalid decoded RAW: {source}"),
            Self::Cancelled => write!(formatter, "RAW decode cancelled"),
        }
    }
}

impl std::error::Error for RawDecodeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::InvalidDomain(source) => Some(source),
            _ => None,
        }
    }
}

impl From<DomainError> for RawDecodeError {
    fn from(source: DomainError) -> Self {
        Self::InvalidDomain(source)
    }
}
