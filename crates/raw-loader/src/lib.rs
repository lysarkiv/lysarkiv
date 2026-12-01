//! The only durable crate that owns `rawler` types.
//!
//! `raw-loader` decodes supported NEF, PEF and RAF files and develops them at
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
//!     (Bayer k = 2/4 with a bilinear-registered kernel, X-Trans k = 3/6) with
//!     a per-channel [`ClipMask`], for fit and overview zoom levels.
//!
//! [`CameraRaw::cfa_mosaic`] and [`CameraRaw::as_shot_calibration`] remain as
//! read-only views for experiments. The crate README records the region and
//! binning contracts, their test gates and measurements.

mod binning;
mod chromatic;
mod decoder;
mod details;
mod developer;
mod dynamic_range;
mod highlights;
mod inspect;
mod lens;
mod metadata;
mod mosaic;
mod nef;
mod options;
mod raf;
mod region;
mod white_balance;
mod xtrans;

pub use binning::{BinGrid, BinnedLevel, CLIP_FRACTION, ClipMask};
pub use chromatic::{
    ChromaticCorrection, ChromaticProfile, KERNEL_RADIUS, KERNEL_SIGMA, X_TRANS_GAIN,
};
pub use decoder::{CameraRaw, RawDecodeError, RawDecoder};
pub use details::{
    XmpProperty, XmpValue, read_jpeg_metadata, read_metadata, read_xmp_packet, read_xmp_properties,
    read_xmp_sidecar,
};
pub use developer::{DevelopError, RawDeveloper};
pub use dynamic_range::{
    AsShotDynamicRange, BASELINE_ROLLOFF_KNEE, BASELINE_ROLLOFF_WHITE, BaselineExposure,
    DynamicRangeCompensation, DynamicRangeMode,
};
pub use highlights::{HIGHLIGHT_ROLLOFF_START, HighlightMode};
pub use inspect::{CaptureMetadata, EmbeddedPreview, ExposureTime, InspectOptions, RawInspection};
pub use lens::{
    DistortionCorrection, DistortionPolynomial, EmbeddedLensData, RadialProfile,
    VignettingCorrection,
};
pub use metadata::{AspectRatio, CameraMetadata, ExifOrientation};
pub use mosaic::{AsShotCalibration, CfaMosaic, SensorRect};
pub use options::DevelopOptions;
pub use raf::set_development_dynamic_range;
pub use region::{
    BAYER_DEMOSAIC_MARGIN, CfaLayout, MosaicSource, PixelRect, XTRANS_DEMOSAIC_MARGIN,
};
pub use white_balance::{
    AUTO_TEMPERATURE_K, AUTO_TINT_LIMIT, AUTO_WHITE_BALANCE_NORM, CameraPatch, CameraWhiteBalance,
    MIN_RELATIVE_RESPONSE,
};
pub use xtrans::{XTRANS_RESIDUAL_DEMOSAIC_MARGIN, XTransDemosaic};
