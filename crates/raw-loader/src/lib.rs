//! The only durable crate that owns `rawler` types.
//!
//! `raw-loader` decodes the RAW formats in [`formats::RAW_FORMATS`] that
//! `rawler` reads as a colour filter array mosaic, or as a demosaiced
//! LinearRaw DNG (#279: Apple ProRAW, film scans), and develops them at
//! as-shot white balance into [`image_domain::WorkingLinearRgb`]. Every public
//! type here is project-owned; `rawler`'s own types never cross this crate's
//! boundary.
//!
//! Two ways to develop a decoded [`CameraRaw`]:
//!
//! - [`RawDeveloper::develop_as_shot`] develops the whole frame at once. It is
//!   the reference path, and it needs the whole frame in RGB `f32` (several
//!   times the mosaic) at its peak.
//! - [`MosaicSource`] retains only the `u16` mosaic and the calibration, and
//!   serves:
//!   - [`MosaicSource::develop_region`]: any rectangle of the developed frame,
//!     bit-identical to the same crop of the whole-frame develop, from the
//!     rectangle plus a declared demosaic margin ([`CfaLayout::demosaic_margin`]);
//!   - [`MosaicSource::bin`] and [`MosaicSource::bin_region`]: binned levels
//!     (Bayer k = 2/4 with a bilinear-registered kernel, X-Trans k = 3/6,
//!     LinearRaw k = 2/4 box means) with a per-channel [`ClipMask`], for fit
//!     and overview zoom levels.
//!
//! How far each camera is supported is its [`SupportTier`]: validated
//! bodies ([`VALIDATED_BODIES`]), others that open, and files refused with a
//! reason ([`camera_tier`], #275). What the crate reads beyond `rawler` is
//! dispatched by [`Maker`].
//!
//! [`CameraRaw::cfa_mosaic`] and [`CameraRaw::as_shot_calibration`] remain as
//! read-only views for experiments. The crate README records the region and
//! binning contracts, their test gates and measurements.

mod binning;
mod chromatic;
mod crw;
mod decoder;
mod details;
mod developer;
mod dng;
mod dynamic_range;
mod gain_map;
mod highlights;
mod inspect;
mod jxl;
mod large;
mod lens;
mod linear;
mod maker;
mod metadata;
mod mosaic;
mod nef;
mod options;
mod raf;
mod region;
mod rgb_tiff;
pub mod samples;
mod source;
mod support;
mod white_balance;
mod x3f;
mod xtrans;

pub use binning::{BinGrid, BinnedLevel, CLIP_FRACTION, ClipMask};
pub use chromatic::{
    ChromaticCorrection, ChromaticProfile, KERNEL_RADIUS, KERNEL_SIGMA, X_TRANS_GAIN,
};
pub use decoder::{CameraRaw, FileStamp, RawDecodeError, RawDecoder};
pub use details::{
    MergeError, SIDECAR_BACKUP_SUFFIX, SidecarBackup, SidecarExisting, SidecarExpectation,
    SidecarField, SidecarInstall, SidecarUpdate, SidecarWrite, SidecarWriteError, SidecarWritten,
    XmpProperty, XmpValue, merge_xmp_packet, read_file_orientation, read_jpeg_metadata,
    read_metadata, read_orientation, read_xmp_packet, read_xmp_properties, read_xmp_sidecar,
    sidecar_path_for_writing, write_xmp_sidecar, write_xmp_sidecar_with, xmp_sidecar_stamps,
};
pub use developer::{CameraColour, DevelopError, RawDeveloper};
pub use dynamic_range::{
    AsShotDynamicRange, BASELINE_ROLLOFF_KNEE, BASELINE_ROLLOFF_WHITE, BaselineExposure,
    DynamicRangeCompensation, DynamicRangeMode,
};
pub use gain_map::{GainTableMap, GainTableMapping};
pub use highlights::{HIGHLIGHT_ROLLOFF_START, HighlightMode};
pub use inspect::{CaptureMetadata, EmbeddedPreview, ExposureTime, InspectOptions, RawInspection};
pub use jxl::JpegXlDecoding;
pub use lens::{
    DistortionCorrection, DistortionPolynomial, EmbeddedLensData, RadialProfile,
    VignettingCorrection,
};
pub use maker::Maker;
pub use metadata::{AspectRatio, CameraMetadata, ExifOrientation, MakerNoteIso};
pub use mosaic::{AsShotCalibration, CfaMosaic, SensorRect};
pub use options::DevelopOptions;
/// The RAW formats the app accepts, and the support tiers (#275).
pub use photo_metadata::formats;
pub use photo_metadata::formats::{RAW_FORMATS, RawFormat, SupportTier};
pub use raf::{set_development_dynamic_range, set_raw_exposure_bias};
pub use region::{
    BAYER_DEMOSAIC_MARGIN, CfaLayout, MosaicSource, PixelRect, XTRANS_DEMOSAIC_MARGIN,
};
pub use support::{VALIDATED_BODIES, ValidatedBody, camera_tier};
pub use white_balance::{
    AUTO_TEMPERATURE_K, AUTO_TINT_LIMIT, AUTO_WHITE_BALANCE_NORM, CameraPatch, CameraWhiteBalance,
    MIN_RELATIVE_RESPONSE,
};
pub use xtrans::{XTRANS_RESIDUAL_DEMOSAIC_MARGIN, XTransDemosaic};
