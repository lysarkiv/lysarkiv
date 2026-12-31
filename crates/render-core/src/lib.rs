//! Final rendering from RAW and develop settings, including the desktop
//! app's JPEG export (#62).
//!
//! [`render`] turns a RAW file and its stored [`DevelopSettings`] into 8-bit
//! sRGB pixels at a chosen size; [`export`] encodes those pixels as a JPEG
//! with an embedded sRGB profile and writes it atomically, singly or as a
//! cancellable background batch. Every consumer that needs finished pixels
//! outside the interactive viewport goes through it, so the same settings
//! and size always give the same pixels.
//!
//! # Where a develop setting is applied
//!
//! Settings are never interpreted ad hoc. [`DevelopSettings::to_edit_parameters`]
//! validates them into [`image_domain::EditParameters`] under the photo's own
//! process version, and the render applies those parameters through the same
//! stage split and the same CPU operators the Develop view uses:
//!
//! | Stage | Split | Operator (shared) | Where the render applies it |
//! |---|---|---|---|
//! | Source (process: highlights, demosaic, lens vignetting; lateral chromatic aberration on the mosaic, process 12 with Profile corrections on, #167) | `edits.process`, `edits.geometry.profile_corrections` | [`raw_loader::MosaicSource::with_options`] with [`source_options`], also used by `preview-service`'s develop service (`SourceVariant`) | Once per photo, then [`raw_loader::MosaicSource::develop_region`] per strip |
//! | Source calibration (white balance, #59) | `edits.white_balance` | [`raw_loader::MosaicSource::white_balance_multipliers`]: `None` for As Shot, else multipliers that replace the camera's before the matrix and highlights | Per strip, through [`raw_loader::MosaicSource::develop_region_with`], on both the axis-aligned and the straightened path |
//! | Geometry (EXIF orientation, the in-camera aspect crop, the settings' crop, straighten, quarter turns and flip, #61; perspective and distortion, #121) | the render's output plan | [`develop_pyramid::Framing`], the Develop view's framing | When planning the developed region and the output size; level framings place finished rows by orientation, straightened or warped ones resample through `Framing::output_to_stored` (one inverse map: crop and straighten → perspective homography → radial → orientation) |
//! | Linear (3×3 matrix; identity today) | [`develop_pyramid::StageParams::from_edits`] | [`viewport_renderer::linear_stage`], the CPU twin of `TiledCompositor::apply_linear` | Per output pixel, after scene-linear resampling (it commutes with averaging) |
//! | Spatial (sharpening, chroma noise reduction; process 6) | `StageParams::spatial` | [`image_domain::SpatialKernel`] resampled to the output scale, the CPU twin of `TiledCompositor::apply_spatial` | Per output row, after the linear stage, once every resampled row within the kernel's reach is in; a 1:1 render develops that reach around the region. A straightened render runs it at 1:1 on each developed strip, before the geometric resample |
//! | Final (the camera profile of #254, exposure, black & white, the tone and colour controls of #56, the profile's look, tone curve, sRGB, the LUT of #81, the Tone Curve of #248) | `StageParams::final_pass`, with the profile bound to the photo by [`profile_stage`] (`StageParams::with_profile`) | [`viewport_renderer::final_pass_rgb8`], also the body of [`viewport_renderer::render_reference`] (without a profile) | Per output pixel, last |
//!
//! So a new setting is added by extending `EditParameters`, choosing its
//! stage in `StageParams::from_edits` (exhaustive over process versions) and
//! implementing its operator once in the shared crate; the render, the
//! Develop view and the viewport CPU reference then all apply it. A test in
//! `tests/render_core.rs` pins render-core's final pass to `render_reference`.
//!
//! # Memory
//!
//! The develop runs in [`STRIP_ROWS`]-row strips through
//! `MosaicSource::develop_region` and finishes each output row as soon as
//! every strip that covers it is in, so no whole-frame `f32` RGB buffer ever
//! exists, even for a full-size export. Peak memory is the retained mosaic,
//! the 8-bit output and a few strips per worker.

mod film_finish;
#[cfg(feature = "film")]
pub mod film_match;
#[cfg(feature = "film")]
pub mod film_stage;
mod geometry;
mod render;
mod spots;

pub mod export;
pub mod writes;

pub use develop_settings::DevelopSettings;
pub use geometry::{displayed_coordinate, fit_dimensions};
pub use image_domain::{EditParameters, OutputSpace};
pub use render::{
    RenderControl, RenderError, RenderRequest, RenderStep, Rendered, STRIP_ROWS, SourceScale,
    Timings, develop_source, profile_stage, render, render_scaled_with, render_source, render_with,
    source_options,
};
pub use spots::auto_source;
