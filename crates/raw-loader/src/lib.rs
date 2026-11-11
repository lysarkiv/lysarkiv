//! The only durable crate that owns `rawler` types.
//!
//! `raw-loader` decodes supported PEF and RAF files and develops them at as-shot white
//! balance into [`image_domain::WorkingLinearRgb`]. Every public type here
//! is project-owned; `rawler`'s own types never cross this crate's boundary.

mod decoder;
mod developer;
mod metadata;
mod mosaic;

pub use decoder::{CameraRaw, RawDecodeError, RawDecoder};
pub use developer::{DevelopError, RawDeveloper};
pub use metadata::CameraMetadata;
pub use mosaic::{AsShotCalibration, CfaMosaic, SensorRect};
