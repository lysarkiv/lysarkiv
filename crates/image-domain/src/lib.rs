//! Project-owned image domain types.
//!
//! This crate defines the pipeline-wide vocabulary for frame identity,
//! validated dimensions, exposure, white balance, framing geometry, process version, the base tone curve, the tone controls, the spatial
//! stage's default detail, working-space pixels,
//! and the exact-current admission gate used to discard stale results. It has no
//! RAW decoding, GPU, or UI dependency: every other crate in the workspace
//! depends on this one, not the other way around.

mod admission;
mod dimensions;
mod error;
mod exposure;
mod frame_request;
mod frame_session;
mod geometry;
mod ids;
mod process;
mod spatial;
mod tone;
mod tone_adjustments;
mod white_balance;
mod working_image;

pub use admission::{AdmissionError, AdmissionGate};
pub use dimensions::Dimensions;
pub use error::DomainError;
pub use exposure::{EditParameters, ExposureEv};
pub use frame_request::FrameRequest;
pub use frame_session::{FrameSession, FrameSessionError};
pub use geometry::{CropRect, Geometry};
pub use ids::{CounterOverflow, EditRevision, FrameIdentity, ImageId, Sequence};
pub use process::ProcessVersion;
pub use spatial::{
    ChromaNoiseReduction, KERNEL_TAPS, MAX_KERNEL_RADIUS, SPATIAL_UNIFORM_LEN, Sharpening,
    SpatialKernel, SpatialLook, SpatialRow, gaussian_taps,
};
pub use tone::{LUMINANCE, TONE_INPUT_MAX, ToneCurve};
pub use tone_adjustments::{
    BLACKS_REACH, CONTRAST_RANGE, HIGHLIGHTS, MID_GREY, SHADOWS, ToneAdjustments, ToneRange, WHITES,
};
pub use white_balance::{
    Chromaticity, TEMPERATURE_MAX_K, TEMPERATURE_MIN_K, TINT_MAX, TINT_MIN, TINT_PER_DUV,
    TemperatureTint, WhiteBalance, WhiteBalancePreset, illuminant, planckian_uv,
};
pub use working_image::WorkingLinearRgb;
