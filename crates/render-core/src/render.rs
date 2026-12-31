//! The strip-streamed render: develop, resample, orient and finish each
//! output row once.

use std::fmt;
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use develop_pyramid::{
    Affine, FinalParams, Framing, LevelRect, Orientation, RectF, SpatialPlane, StageParams,
    map_bounds,
};
use develop_settings::{DevelopSettings, SettingsError};
use image_domain::{
    ClarityBase, ClarityLevel, ClaritySampling, DefringeRow, Dimensions, DomainError,
    EditParameters, Geometry, NoiseRow, OUTSIDE, OutputSpace, ProfileStage, SourceMap,
    SpatialKernel, SpatialLook, SpatialRow, Vignettes, WorkingLinearRgb,
};
use raw_loader::{
    BinGrid, DevelopError, DevelopOptions, ExifOrientation, MosaicSource, PixelRect,
    RawDecodeError, RawDecoder,
};
use viewport_renderer::{PixelAt, final_pass_at_rgb8_in, final_pass_rgb8_in, linear_stage};

use crate::film_finish::FilmFinish;
use crate::geometry::{
    area_map, displayed_coordinate, fit_dimensions, output_rows, stored_rect, weight_sums,
};

/// Developed-frame rows per strip. A GFX 50R strip is about 26 MB of RGB
/// `f32` plus the demosaic margin.
pub const STRIP_ROWS: u32 = 256;

/// What to render.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderRequest {
    /// The photo's validated edits under its own process version
    /// ([`DevelopSettings::to_edit_parameters`]).
    pub edits: EditParameters,
    /// Fit the image (or the crop) inside this many pixels on its long edge.
    /// Never upscales; `None` renders every developed pixel.
    pub long_edge: Option<u32>,
    /// A rectangle of the full-resolution framed image ([`Rendered::frame`]):
    /// the photo after its EXIF orientation and its settings' crop,
    /// straighten, quarter turns and flip (#61).
    pub crop: Option<PixelRect>,
    /// `false` renders the stored developed frame as decoded: no EXIF
    /// orientation and none of the settings' geometry or in-camera crop.
    pub apply_orientation: bool,
    /// The colour space the output is encoded in: sRGB, or Display P3 to
    /// keep colours outside sRGB that P3 holds.
    pub output: OutputSpace,
}

impl RenderRequest {
    /// A full-size, oriented render of `settings`.
    pub fn for_settings(settings: &DevelopSettings) -> Result<Self, RenderError> {
        Ok(Self {
            edits: settings.to_edit_parameters()?,
            ..Self::default()
        })
    }
}

impl Default for RenderRequest {
    /// Neutral settings under the latest process, full size, oriented.
    fn default() -> Self {
        Self {
            edits: DevelopSettings::default()
                .to_edit_parameters()
                .expect("the default settings are valid"),
            long_edge: None,
            crop: None,
            apply_orientation: true,
            output: OutputSpace::Srgb,
        }
    }
}

/// Which developed pixels a render reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SourceScale {
    /// Every developed pixel, demosaiced region by region: the exact
    /// render exports use.
    #[default]
    Developed,
    /// The coarsest binned level ([`MosaicSource::bin_region`]) that still
    /// has at least one block per output pixel on each axis, for small
    /// renders such as developed thumbnails (#108). Every stage after the
    /// source runs exactly as for [`Self::Developed`], on the binned plane
    /// (the spatial kernel at the level's scale, as on the Develop view's
    /// draft), so a new setting is covered without extra work. Falls back
    /// to `Developed` for a 1:1 render, a request crop, or when no bin
    /// factor fits.
    Binned,
}

/// Where a render or an export is, for a progress bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RenderStep {
    /// Reading and decoding the RAW file.
    Reading,
    /// Developing, with the share of strips done (0 to 1).
    Developing(f32),
    /// Sharpening for output, with the share of bands done.
    Sharpening(f32),
    /// Encoding the file, its metadata included.
    Encoding,
    /// Writing the file into place.
    Writing,
}

/// How a render runs, independent of what it produces.
#[derive(Clone, Copy, Default)]
pub struct RenderControl<'a> {
    /// Strip workers; `None` uses every available core.
    pub workers: Option<NonZeroUsize>,
    /// Checked before each strip; once set the render stops with
    /// [`RenderError::Cancelled`].
    pub cancel: Option<&'a AtomicBool>,
    /// Runs first on each strip worker thread, e.g. to lower its priority
    /// (threads do not inherit the caller's macOS QoS class).
    pub worker_start: Option<fn()>,
    /// Told each step as it starts, and how far developing and sharpening
    /// are after each strip, from the strip workers too.
    pub progress: Option<&'a (dyn Fn(RenderStep) + Sync)>,
}

impl fmt::Debug for RenderControl<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RenderControl")
            .field("workers", &self.workers)
            .field("cancel", &self.cancel)
            .field("worker_start", &self.worker_start)
            .field("progress", &self.progress.is_some())
            .finish()
    }
}

impl RenderControl<'_> {
    pub(crate) fn report(&self, step: RenderStep) {
        if let Some(progress) = self.progress {
            progress(step);
        }
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.cancel
            .is_some_and(|cancel| cancel.load(Ordering::Relaxed))
    }
}

/// An 8-bit render, encoded in sRGB or Display P3 ([`Self::output`]).
#[derive(Clone, Debug)]
pub struct Rendered {
    pub dimensions: Dimensions,
    /// Tightly packed RGB rows.
    pub rgb: Vec<u8>,
    /// The colour space `rgb` is encoded in, the request's.
    pub output: OutputSpace,
    pub make: String,
    pub model: String,
    /// The EXIF orientation that was applied (`Normal` when disabled).
    pub orientation: ExifOrientation,
    /// The full-resolution framed image (oriented, cropped and
    /// straightened), i.e. the request crop's coordinate space. For a
    /// [`SourceScale::Binned`] render, the framed binned plane.
    pub frame: Dimensions,
    /// Developed pixels per source pixel side the render read: 1, or the
    /// bin factor of a [`SourceScale::Binned`] render.
    pub source_factor: u32,
    pub timings: Timings,
}

/// Time per stage.
#[derive(Clone, Copy, Debug, Default)]
pub struct Timings {
    /// RAW decode into a retained mosaic (wall clock).
    pub decode: Duration,
    /// Strip develop, resampling and the final pass (wall clock).
    pub develop: Duration,
    /// Of `develop`: the linear and spatial stages, final pass and
    /// orientation, summed over workers (CPU time).
    pub display: Duration,
}

/// Renders the RAW at `path` with every core.
pub fn render(path: &Path, request: &RenderRequest) -> Result<Rendered, RenderError> {
    render_with(path, request, &RenderControl::default())
}

/// Renders the RAW at `path`.
pub fn render_with(
    path: &Path,
    request: &RenderRequest,
    control: &RenderControl<'_>,
) -> Result<Rendered, RenderError> {
    render_scaled_with(path, request, SourceScale::Developed, control)
}

/// Renders the RAW at `path` from the developed pixels `scale` picks.
pub fn render_scaled_with(
    path: &Path,
    request: &RenderRequest,
    scale: SourceScale,
    control: &RenderControl<'_>,
) -> Result<Rendered, RenderError> {
    if request.long_edge == Some(0) {
        return Err(RenderError::InvalidSize);
    }
    if control.cancelled() {
        return Err(RenderError::Cancelled);
    }
    let started = Instant::now();
    control.report(RenderStep::Reading);
    let source = develop_source(path, request.edits, control)?;
    let decode = started.elapsed();
    let mut rendered = render_source(&source, request, scale, control)?;
    rendered.timings.decode = decode;
    Ok(rendered)
}

/// Renders an already decoded `source`, which must develop as the
/// request's edits define ([`source_options`]), e.g. the photo open in
/// Develop. `timings.decode` is zero.
pub fn render_source(
    source: &MosaicSource,
    request: &RenderRequest,
    scale: SourceScale,
    control: &RenderControl<'_>,
) -> Result<Rendered, RenderError> {
    if request.long_edge == Some(0) {
        return Err(RenderError::InvalidSize);
    }
    if control.cancelled() {
        return Err(RenderError::Cancelled);
    }
    let edits = request.edits;
    if !source.develops_as(source_options(&edits)) {
        return Err(RenderError::SourceProcess);
    }
    let white_balance = source.white_balance_multipliers(edits.white_balance);
    let developed = StripSource {
        source,
        white_balance,
        plane: Plane::Developed,
        clarity: None,
        spots: Vec::new(),
    };
    let mut plan = OutputPlan::new(&developed, request)?;
    let mut strip_source = developed;
    if scale == SourceScale::Binned
        && request.crop.is_none()
        && let Some(grid) = plan.bin_grid(source)
    {
        strip_source.plane = Plane::Binned(grid);
        plan = OutputPlan::new(&strip_source, request)?;
    }
    // Spot removal (#131) at the source, on the plane the strips read, so
    // every later stage sees the healed pixels, as in the Develop view.
    strip_source.spots = crate::spots::level_patches(&strip_source, &edits.spots)?;
    let stages = StageParams::from_edits(edits).with_profile(profile_stage(source, &edits));
    // Local Texture and Clarity (#198): the masks that reach the frame, with
    // their terms in the look. Without them the stage is exactly as before.
    let stored = strip_source.stored_dimensions();
    let (stored_width, stored_height) = (f64::from(stored.width()), f64::from(stored.height()));
    let fields = stages.spatial.detail_fields(
        (stored_width, stored_height),
        Orientation::from_exif(plan.exif.exif_value()),
    );
    let spatial_stage = stages
        .spatial
        .plane(&fields, [0.0, 0.0, stored_width, stored_height]);
    let spatial = spatial_stage.look.map(|look| {
        look.kernel(
            source.metadata().iso,
            plan.spatial_scale() * strip_source.level_scale(),
        )
    });
    if let Some(kernel) = &spatial {
        plan.add_margin(kernel.full_reach(), strip_source.dimensions());
    }
    let started = Instant::now();
    if let (Some(look), Some(kernel)) = (&stages.spatial.look, &spatial)
        && kernel.has_clarity()
    {
        strip_source.clarity = Some(clarity_base(source, white_balance, look)?);
        // The base bins the whole frame: a stage of its own.
        if control.cancelled() {
            return Err(RenderError::Cancelled);
        }
    }
    let (rgb, display) = match plan.sampling {
        Sampling::AxisAligned { stored_output } => develop_to_rgb8(
            &strip_source,
            &plan,
            stored_output,
            &stages,
            SpatialPass {
                kernel: spatial.as_ref(),
                plane: &spatial_stage,
            },
            control,
        )?,
        Sampling::Rotated { to_stored, samples } => develop_rotated_to_rgb8(
            &strip_source,
            &plan,
            to_stored,
            samples,
            &stages,
            SpatialPass {
                kernel: spatial.as_ref(),
                plane: &spatial_stage,
            },
            control,
        )?,
    };
    let develop = started.elapsed();
    let metadata = source.metadata();

    Ok(Rendered {
        dimensions: plan.output,
        rgb,
        output: plan.output_space,
        make: metadata.make.clone(),
        model: metadata.model.clone(),
        orientation: plan.exif,
        frame: plan.frame,
        source_factor: strip_source.factor(),
        timings: Timings {
            decode: Duration::ZERO,
            develop,
            display,
        },
    })
}

/// The photo's Clarity base (#128) under the render's white balance, built
/// as the Develop view builds it with its draft plane: from the coarsest
/// binned level, in the spatial stage's log, with the look's cells (#172).
fn clarity_base(
    source: &MosaicSource,
    white_balance: Option<[f32; 3]>,
    look: &SpatialLook,
) -> Result<ClarityBase, RenderError> {
    let factor = source
        .layout()
        .bin_factors()
        .iter()
        .copied()
        .max()
        .unwrap_or(1);
    let binned = match white_balance {
        Some(multipliers) => source.bin_with(factor, multipliers)?,
        None => source.bin(factor)?,
    };
    let image = binned.image();
    Ok(ClarityLevel::from_binned(
        image.dimensions().width(),
        image.dimensions().height(),
        image.pixels(),
        factor,
        binned.grid().origin(),
        look.sharpening.floor,
    )
    .base(look.clarity_cells_across()))
}

/// The source stage: decode and fix what the photo's process does at the
/// sensor. `preview-service`'s develop service opens photos the same way.
/// Both stages check `control`'s cancel flag (#234): the decode between its
/// steps, the source build in its long loop.
pub fn develop_source(
    path: &Path,
    edits: EditParameters,
    control: &RenderControl<'_>,
) -> Result<MosaicSource, RenderError> {
    let camera = RawDecoder.decode_as(path, source_options(&edits).jpeg_xl, control.cancel)?;
    if control.cancelled() {
        return Err(RenderError::Cancelled);
    }
    Ok(MosaicSource::with_options_cancellable(
        camera,
        source_options(&edits),
        control.cancel,
    )?)
}

/// The development `edits` define: their process's, without the lateral
/// chromatic aberration correction while Profile corrections are off
/// (#167).
pub fn source_options(edits: &EditParameters) -> DevelopOptions {
    DevelopOptions::for_photo(edits.process, edits.geometry.profile_corrections)
}

/// The camera profile `edits` choose (#254), resolved for `source`'s camera
/// and bound to its camera matrix and the white balance the edits develop
/// with; `None` when the camera has no such profile (the photo then renders
/// without one). Without a choice, process 14 binds the profile a LinearRaw
/// DNG embeds (#284, [`raw_loader::CameraMetadata::embedded_profile`]),
/// unless *None* is chosen (#293, `EditParameters::embedded_profile`).
/// The Develop view binds it the same way.
pub fn profile_stage(source: &MosaicSource, edits: &EditParameters) -> Option<ProfileStage> {
    let metadata = source.metadata();
    let white_balance = source.camera_white_balance();
    let multipliers = white_balance.developed_multipliers(edits.white_balance);
    let camera_to_working = white_balance.camera_to_working_for(multipliers);
    match edits.profile {
        Some(choice) => camera_profiles::stage_for(
            Some(choice),
            &camera_profiles::camera_model(&metadata.make, &metadata.model),
            camera_to_working,
            multipliers,
        ),
        None if edits.embedded_profile => {
            metadata.embedded_profile_stage(edits.process, camera_to_working, multipliers)
        }
        None => None,
    }
}

/// Where the output's pixels come from. This is the one place render
/// geometry is resolved, through the same [`Framing`] the Develop view uses,
/// so a render frames the photo exactly as Develop shows it (#61).
struct OutputPlan {
    /// The EXIF orientation applied.
    exif: ExifOrientation,
    /// The colour space the output is encoded in.
    output_space: OutputSpace,
    /// The EXIF orientation followed by the user's quarter turns and flip.
    orientation: ExifOrientation,
    /// The framed full-resolution image.
    frame: Dimensions,
    /// The developed-frame (stored) rectangle the output shows (level) or
    /// samples (straightened).
    region: PixelRect,
    /// The developed-frame rectangle to develop: `region` plus the margin a
    /// spatial stage reads (clamped to the frame).
    develop: PixelRect,
    /// The output size as displayed.
    output: Dimensions,
    /// Displayed output pixel coordinates → `frame` coordinates, where the
    /// post-crop vignette (#189) is resolved.
    to_frame: Affine,
    sampling: Sampling,
    /// Source pixels per output pixel side at the coarsest part of the
    /// output (a warp magnifies some of the frame).
    downscale: f64,
}

#[derive(Clone, Copy, Debug)]
enum Sampling {
    /// Level: `region` is area-averaged to `stored_output` (the output in
    /// stored orientation), then each pixel is placed by `orientation`.
    AxisAligned { stored_output: Dimensions },
    /// Straightened, or corrected for perspective or distortion (#121):
    /// output pixel coordinates map to stored coordinates through
    /// `to_stored`; each output pixel averages `samples²` bilinear samples
    /// (about one per source pixel when downsizing).
    Rotated { to_stored: SourceMap, samples: u32 },
}

/// Output pixel coordinates → frame coordinates for an output of `output`
/// pixels showing `selection` of the frame.
fn selection_to_frame(selection: PixelRect, output: Dimensions) -> Affine {
    Affine([
        f64::from(selection.width) / f64::from(output.width()),
        0.0,
        0.0,
        f64::from(selection.height) / f64::from(output.height()),
        f64::from(selection.x),
        f64::from(selection.y),
    ])
}

/// The most samples per output pixel side for a straightened render.
const MAX_SAMPLES: u32 = 16;

impl OutputPlan {
    fn new(source: &StripSource<'_>, request: &RenderRequest) -> Result<Self, RenderError> {
        let stored = source.dimensions();
        let size = (stored.width(), stored.height());
        let (exif, framing) = if request.apply_orientation {
            let exif = source.source.metadata().orientation;
            let default_crop = source.default_crop().map(|rect| {
                LevelRect::new(rect.x, rect.y, rect.x + rect.width, rect.y + rect.height)
            });
            // The source was opened for the edits' process, so it reports
            // a lens profile only where that process corrects it (#92).
            let framing = Framing::with_lens(
                size,
                Orientation::from_exif(exif.exif_value()),
                request.edits.geometry,
                default_crop,
                source.source.lens_distortion(),
            );
            (exif, framing)
        } else {
            let framing = Framing::new(size, Orientation::NORMAL, Geometry::default(), None);
            (ExifOrientation::Normal, framing)
        };
        let orientation = ExifOrientation::from_exif(framing.orientation().exif_value());
        let (frame_width, frame_height) = framing.output_size();
        let frame = Dimensions::new(frame_width, frame_height)?;
        let selection = match request.crop {
            None => PixelRect::new(0, 0, frame_width, frame_height),
            Some(crop) => {
                if crop.width == 0 || crop.height == 0 || !crop.fits_in(frame_width, frame_height) {
                    return Err(RenderError::InvalidCrop { crop, frame });
                }
                crop
            }
        };

        if framing.radians() == 0.0 && framing.warp().is_none() {
            // Level, the crop is whole oriented pixels and maps to a whole
            // stored rectangle.
            let origin = framing.output_to_canvas().apply((0.0, 0.0));
            let oriented = PixelRect::new(
                origin.0.round() as u32 + selection.x,
                origin.1.round() as u32 + selection.y,
                selection.width,
                selection.height,
            );
            let region = stored_rect(orientation, oriented, stored);
            let stored_output = fit_dimensions(region.width, region.height, request.long_edge)?;
            let downscale = (f64::from(region.width) / f64::from(stored_output.width()))
                .min(f64::from(region.height) / f64::from(stored_output.height()));
            let output = orientation.displayed_dimensions(stored_output);
            return Ok(Self {
                exif,
                output_space: request.output,
                orientation,
                frame,
                region,
                develop: region,
                output,
                to_frame: selection_to_frame(selection, output),
                sampling: Sampling::AxisAligned { stored_output },
                downscale,
            });
        }

        let output = fit_dimensions(selection.width, selection.height, request.long_edge)?;
        let scale = (
            f64::from(selection.width) / f64::from(output.width()),
            f64::from(selection.height) / f64::from(output.height()),
        );
        let to_frame = selection_to_frame(selection, output);
        let to_stored = framing.output_to_stored().after(to_frame.coefficients());
        let bounds = map_bounds(
            &to_stored,
            RectF::new(
                0.0,
                0.0,
                f64::from(output.width()),
                f64::from(output.height()),
            ),
        );
        // One pixel of margin for the bilinear taps.
        let x0 = (bounds.x0.floor() - 1.0).max(0.0) as u32;
        let y0 = (bounds.y0.floor() - 1.0).max(0.0) as u32;
        let x1 = ((bounds.x1.ceil() + 1.0) as u32).clamp(x0 + 1, stored.width());
        let y1 = ((bounds.y1.ceil() + 1.0) as u32).clamp(y0 + 1, stored.height());
        // A warp magnifies some of the frame: sample its densest part at
        // about one sample per source pixel too.
        let warp_scale = if framing.warp().is_some() {
            let map = framing.output_to_stored();
            let (w, h) = (f64::from(frame_width), f64::from(frame_height));
            (0..=4)
                .flat_map(|j| {
                    (0..=4).map(move |i| (w * f64::from(i) / 4.0, h * f64::from(j) / 4.0))
                })
                .map(|point| map.scale_at(point))
                .fold(1.0_f64, f64::max)
        } else {
            1.0
        };
        let samples = ((scale.0.max(scale.1) * warp_scale).ceil() as u32).clamp(1, MAX_SAMPLES);
        Ok(Self {
            exif,
            output_space: request.output,
            orientation,
            frame,
            region: PixelRect::new(x0, y0, x1 - x0, y1 - y0),
            develop: PixelRect::new(x0, y0, x1 - x0, y1 - y0),
            output,
            to_frame,
            sampling: Sampling::Rotated { to_stored, samples },
            downscale: scale.0.min(scale.1) / warp_scale,
        })
    }

    /// The vignettes (#189) of `final_pass` on this plan: process 10's lens
    /// correction over the developed frame (its offset in the as-shot,
    /// EXIF-oriented frame) and the post-crop vignette over the whole framed
    /// photo, so a crop of the output shows the same pixels as the full
    /// render does there, and the photo's grain (#265).
    fn vignettes(&self, source: &StripSource<'_>, final_pass: &FinalParams) -> Vignettes {
        let stored = source.stored_dimensions();
        final_pass.vignettes(
            (f64::from(stored.width()), f64::from(stored.height())),
            Orientation::from_exif(self.exif.exif_value()),
            Some([
                0.0,
                0.0,
                f64::from(self.frame.width()),
                f64::from(self.frame.height()),
            ]),
            source.source.metadata().grain_seed(),
        )
    }

    /// The coarsest bin grid of `source` with at least one block per output
    /// pixel on each axis, for a plan made on the developed frame.
    fn bin_grid(&self, source: &MosaicSource) -> Option<BinGrid> {
        source
            .layout()
            .bin_factors()
            .iter()
            .rev()
            .find(|&&factor| f64::from(factor) <= self.downscale)
            .and_then(|&factor| source.bin_grid(factor).ok())
    }

    /// The scale the spatial stage runs at, in output pixels per developed
    /// pixel. A level render runs it on its area-averaged plane, as the
    /// Develop view runs it on each pyramid level. A straightened render runs
    /// it on the developed pixels before the geometric resample, so the
    /// detail does not depend on the angle; the Develop view likewise filters
    /// level planes in source orientation and straightens when composing.
    fn spatial_scale(&self) -> f64 {
        match self.sampling {
            Sampling::AxisAligned { stored_output } => {
                f64::from(stored_output.width()) / f64::from(self.region.width)
            }
            Sampling::Rotated { .. } => 1.0,
        }
    }

    /// Develops up to `reach` more pixels around the region where the
    /// spatial stage runs on developed pixels (a 1:1 level render, or any
    /// straightened render), clamped to the frame like the Develop view's
    /// tile halos, so a 1:1 crop shows exactly the same pixels as a
    /// full-size render. A downsized level render's resampling grid has no
    /// whole-pixel margin; its edges see only the region, as the Develop
    /// view's whole-level planes do.
    fn add_margin(&mut self, reach: u32, stored: Dimensions) {
        let region = self.region;
        if reach == 0 || self.spatial_scale() != 1.0 {
            return;
        }
        let (x0, y0) = (
            region.x.saturating_sub(reach),
            region.y.saturating_sub(reach),
        );
        let x1 = (region.x + region.width + reach).min(stored.width());
        let y1 = (region.y + region.height + reach).min(stored.height());
        self.develop = PixelRect::new(x0, y0, x1 - x0, y1 - y0);
    }
}

/// Plane rows of the spatial stage in flight: each row's first pass, and
/// which rows are done. A row is dropped once every row within the kernel's
/// reach is done.
struct SpatialStore {
    rows: Vec<Option<Arc<SpatialRow>>>,
    done: Vec<bool>,
}

/// Plane rows of the defringe pre-pass in flight (#173), as
/// [`SpatialStore`]'s for the spatial stage it feeds.
struct DefringeStore {
    rows: Vec<Option<Arc<DefringeRow>>>,
    done: Vec<bool>,
}

/// Plane rows of the noise reduction pre-pass in flight (#321), as
/// [`SpatialStore`]'s for the stage it feeds.
struct NoiseStore {
    rows: Vec<Option<Arc<NoiseRow>>>,
    done: Vec<bool>,
}

/// Output rows in flight: rows still waiting for a strip, and the scene-linear
/// sums received so far.
struct RowStore {
    pending: Vec<u32>,
    sums: Vec<Option<Vec<[f32; 3]>>>,
}

/// The spatial stage of a render: the kernel at the render's scale, and
/// the plane (the whole frame's masks with Texture or Clarity, #198).
#[derive(Clone, Copy)]
struct SpatialPass<'a> {
    kernel: Option<&'a SpatialKernel>,
    plane: &'a SpatialPlane,
}

/// Develops `plan.develop` in parallel strips, area-averages it to a plane
/// of `stored_output` (plus any 1:1 spatial margin) in scene-linear light,
/// and finishes each output row (linear stage, spatial stage, final pass,
/// orientation) as soon as its inputs are in: its last strip, and with a
/// spatial stage every plane row within the kernel's reach.
fn develop_to_rgb8(
    source: &StripSource<'_>,
    plan: &OutputPlan,
    stored_output: Dimensions,
    stages: &StageParams,
    pass: SpatialPass<'_>,
    control: &RenderControl<'_>,
) -> Result<(Vec<u8>, Duration), RenderError> {
    let SpatialPass {
        kernel: spatial,
        plane: spatial_stage,
    } = pass;
    let region = plan.develop;
    // With a margin the plane is 1:1, so it is the developed rectangle.
    let output = if region == plan.region {
        stored_output
    } else {
        Dimensions::new(region.width, region.height)?
    };
    let (left, top) = (plan.region.x - region.x, plan.region.y - region.y);
    let shown = stored_output;
    // Plane pixel `(x, y)` area-averages the region around plane point
    // `region.origin + (x + 0.5, y + 0.5) · step`.
    let step = (
        f64::from(region.width) / f64::from(output.width()),
        f64::from(region.height) / f64::from(output.height()),
    );
    let first = source.developed_point((
        f64::from(region.x) + 0.5 * step.0,
        f64::from(region.y) + 0.5 * step.1,
    ));
    let factor = f64::from(source.factor());
    let developed_step = (step.0 * factor, step.1 * factor);
    let clarity = source.clarity.as_ref().map(|base| ClaritySampling {
        base,
        placement: base.placement(first, developed_step),
    });
    // The local masks (#198) are placed the same way.
    let detail = spatial_stage.detail(first, developed_step);
    let plane_rows = output.height() as usize;
    let out_width = output.width() as usize;
    let x_map = area_map(region.width, output.width());
    let y_map = area_map(region.height, output.height());
    let x_sums = weight_sums(&x_map, output.width());
    let y_sums = weight_sums(&y_map, output.height());
    let strips = region.height.div_ceil(STRIP_ROWS) as usize;
    let strip_rows = |strip: usize| {
        let top = strip as u32 * STRIP_ROWS;
        (top, STRIP_ROWS.min(region.height - top))
    };

    let mut pending = vec![0_u32; output.height() as usize];
    for strip in 0..strips {
        let (top, rows) = strip_rows(strip);
        let (first, last) = output_rows(&y_map, top, rows);
        for count in &mut pending[first..=last] {
            *count += 1;
        }
    }
    let store = Mutex::new(RowStore {
        sums: vec![None; pending.len()],
        pending,
    });
    let target = Mutex::new(vec![0_u8; plan.output.pixel_count()? * 3]);
    let display_nanos = AtomicU64::new(0);
    let linear = (!stages.linear.is_identity()).then_some(stages.linear.matrix);
    let final_pass = stages.final_pass;
    let tone = final_pass.tone.prepare_for(final_pass.tone_curve);
    let shows = |row: usize| (top as usize..(top + shown.height()) as usize).contains(&row);
    let reach = spatial.map_or(0, SpatialKernel::reach) as usize;
    let window_of = |y: usize| y.saturating_sub(reach)..(y + reach + 1).min(plane_rows);
    let spatial_store = Mutex::new(SpatialStore {
        rows: vec![None; plane_rows],
        // Margin rows are read, never shown.
        done: (0..plane_rows).map(|row| !shows(row)).collect(),
    });

    let vignettes = plan.vignettes(source, &final_pass);
    let no_vignettes = vignettes == Vignettes::OFF;
    // Shown pixel `(x, y)` area-averages the region around plane point
    // `plan.region.origin + (x + 0.5, y + 0.5) · shown_step`.
    let shown_step = (
        f64::from(plan.region.width) / f64::from(shown.width()),
        f64::from(plan.region.height) / f64::from(shown.height()),
    );
    let curves = final_pass.curves.map(|curves| curves.table());
    let grading = final_pass.grading.map(|grading| grading.prepare());
    let lut = final_pass
        .lut
        .and_then(|lut| lut.prepare(final_pass.tone_curve));
    // The grain (#265) for output pixels of `shown_step` plane pixels.
    let footprint = (shown_step.0 * shown_step.1).sqrt() * f64::from(source.factor());
    let grain = vignettes.grain_plan(footprint);
    // The film stage (#479): the strips keep each pixel up to the film.
    let film = FilmFinish::new(
        &final_pass,
        &vignettes,
        plan.output_space,
        plan.output,
        plan.to_frame,
        footprint,
    )?;
    let write_row = |row: usize, pixels: &[[f32; 3]]| -> Result<(), RenderError> {
        let row = (row - top as usize) as u32;
        let displayed =
            |x: u32| displayed_coordinate(plan.orientation, x, row, shown.width(), shown.height());
        if let Some(film) = &film {
            let shown_pixels = pixels[left as usize..][..shown.width() as usize].iter();
            return film.put(
                &final_pass,
                shown_pixels.enumerate().map(|(x, pixel)| {
                    let stored = source.developed_point((
                        f64::from(plan.region.x) + (x as f64 + 0.5) * shown_step.0,
                        f64::from(plan.region.y) + (f64::from(row) + 0.5) * shown_step.1,
                    ));
                    (displayed(x as u32), *pixel, Some(stored))
                }),
            );
        }
        let bytes: Vec<[u8; 3]> = pixels[left as usize..][..shown.width() as usize]
            .iter()
            .enumerate()
            .map(|(x, pixel)| {
                if no_vignettes {
                    return final_pass_rgb8_in(
                        plan.output_space,
                        *pixel,
                        final_pass.exposure_scale,
                        &tone,
                        final_pass.tone_curve,
                        lut.as_ref(),
                        curves.as_ref(),
                        grading.as_ref(),
                        final_pass.profile.as_ref(),
                    );
                }
                let (u, v) = displayed(x as u32);
                let stored = source.developed_point((
                    f64::from(plan.region.x) + (x as f64 + 0.5) * shown_step.0,
                    f64::from(plan.region.y) + (f64::from(row) + 0.5) * shown_step.1,
                ));
                final_pass_at_rgb8_in(
                    plan.output_space,
                    *pixel,
                    final_pass.exposure_scale,
                    &tone,
                    final_pass.tone_curve,
                    lut.as_ref(),
                    curves.as_ref(),
                    grading.as_ref(),
                    &vignettes,
                    PixelAt {
                        stored: Some(stored),
                        frame: plan
                            .to_frame
                            .apply((f64::from(u) + 0.5, f64::from(v) + 0.5)),
                    },
                    final_pass.profile.as_ref(),
                    grain.as_ref(),
                )
            })
            .collect();
        let displayed_width = plan.output.width() as usize;
        let mut target = target.lock().map_err(|_| RenderError::WorkerPanicked)?;
        for (x, pixel) in bytes.iter().enumerate() {
            let (u, v) = displayed(x as u32);
            let start = (v as usize * displayed_width + u as usize) * 3;
            target[start..start + 3].copy_from_slice(pixel);
        }
        Ok(())
    };

    // The spatial stage: keep the row's first pass, then finish every shown
    // row whose window of plane rows is now complete.
    let spatial_row =
        |kernel: &SpatialKernel, row: usize, pixels: Vec<[f32; 3]>| -> Result<(), RenderError> {
            let first_pass = Arc::new(kernel.row(pixels));
            let mut ready = Vec::new();
            {
                let mut store = spatial_store
                    .lock()
                    .map_err(|_| RenderError::WorkerPanicked)?;
                store.rows[row] = Some(first_pass);
                for y in window_of(row) {
                    if store.done[y] || window_of(y).any(|q| store.rows[q].is_none()) {
                        continue;
                    }
                    store.done[y] = true;
                    let window: Vec<Arc<SpatialRow>> =
                        window_of(y).filter_map(|q| store.rows[q].clone()).collect();
                    ready.push((y, y - window_of(y).start, window));
                }
                for q in row.saturating_sub(2 * reach)..(row + 2 * reach + 1).min(plane_rows) {
                    if store.rows[q].is_some() && window_of(q).all(|y| store.done[y]) {
                        store.rows[q] = None;
                    }
                }
            }
            for (y, centre, window) in ready {
                let window: Vec<&SpatialRow> = window.iter().map(Arc::as_ref).collect();
                write_row(
                    y,
                    &kernel.finish_row_local(&window, centre, y, clarity, detail),
                )?;
            }
            Ok(())
        };

    // Lens ▸ Defringe (#173), the spatial stage's pre-pass: keep the row's
    // row pass, then feed the spatial stage every plane row whose window
    // is now complete. Every plane row is defringed, margin rows included,
    // since the spatial stage reads them.
    let defringe = spatial
        .map(|kernel| kernel.defringe)
        .filter(|kernel| kernel.is_active());
    let defringe_reach = defringe.map_or(0, |kernel| kernel.reach()) as usize;
    let defringe_window_of =
        |y: usize| y.saturating_sub(defringe_reach)..(y + defringe_reach + 1).min(plane_rows);
    let defringe_store = Mutex::new(DefringeStore {
        rows: vec![None; if defringe.is_some() { plane_rows } else { 0 }],
        done: vec![false; if defringe.is_some() { plane_rows } else { 0 }],
    });
    let defringe_row =
        |kernel: &SpatialKernel, row: usize, pixels: Vec<[f32; 3]>| -> Result<(), RenderError> {
            let first_pass = Arc::new(kernel.defringe.row(pixels));
            let mut ready = Vec::new();
            {
                let mut store = defringe_store
                    .lock()
                    .map_err(|_| RenderError::WorkerPanicked)?;
                store.rows[row] = Some(first_pass);
                for y in defringe_window_of(row) {
                    if store.done[y] || defringe_window_of(y).any(|q| store.rows[q].is_none()) {
                        continue;
                    }
                    store.done[y] = true;
                    let window: Vec<Arc<DefringeRow>> = defringe_window_of(y)
                        .filter_map(|q| store.rows[q].clone())
                        .collect();
                    ready.push((y, y - defringe_window_of(y).start, window));
                }
                for q in row.saturating_sub(2 * defringe_reach)
                    ..(row + 2 * defringe_reach + 1).min(plane_rows)
                {
                    if store.rows[q].is_some() && defringe_window_of(q).all(|y| store.done[y]) {
                        store.rows[q] = None;
                    }
                }
            }
            for (y, centre, window) in ready {
                let window: Vec<&DefringeRow> = window.iter().map(Arc::as_ref).collect();
                spatial_row(kernel, y, kernel.defringe.finish_row(&window, centre))?;
            }
            Ok(())
        };

    // Detail ▸ Noise Reduction ▸ Luminance (#321), the stage's first
    // pre-pass: keep the row's signal, then feed Defringe (or the spatial
    // stage) every plane row whose window is now complete. Every plane row
    // is denoised, margin rows included, since the later passes read them.
    let noise = spatial
        .map(|kernel| kernel.noise)
        .filter(|kernel| kernel.is_active());
    let noise_reach = noise.map_or(0, |kernel| kernel.reach()) as usize;
    let noise_window_of =
        |y: usize| y.saturating_sub(noise_reach)..(y + noise_reach + 1).min(plane_rows);
    let noise_store = Mutex::new(NoiseStore {
        rows: vec![None; if noise.is_some() { plane_rows } else { 0 }],
        done: vec![false; if noise.is_some() { plane_rows } else { 0 }],
    });
    let after_noise =
        |kernel: &SpatialKernel, row: usize, pixels: Vec<[f32; 3]>| -> Result<(), RenderError> {
            if defringe.is_some() {
                defringe_row(kernel, row, pixels)
            } else {
                spatial_row(kernel, row, pixels)
            }
        };
    let noise_row =
        |kernel: &SpatialKernel, row: usize, pixels: Vec<[f32; 3]>| -> Result<(), RenderError> {
            let first_pass = Arc::new(kernel.noise.row(pixels));
            let mut ready = Vec::new();
            {
                let mut store = noise_store
                    .lock()
                    .map_err(|_| RenderError::WorkerPanicked)?;
                store.rows[row] = Some(first_pass);
                for y in noise_window_of(row) {
                    if store.done[y] || noise_window_of(y).any(|q| store.rows[q].is_none()) {
                        continue;
                    }
                    store.done[y] = true;
                    let window: Vec<Arc<NoiseRow>> = noise_window_of(y)
                        .filter_map(|q| store.rows[q].clone())
                        .collect();
                    ready.push((y, y - noise_window_of(y).start, window));
                }
                for q in
                    row.saturating_sub(2 * noise_reach)..(row + 2 * noise_reach + 1).min(plane_rows)
                {
                    if store.rows[q].is_some() && noise_window_of(q).all(|y| store.done[y]) {
                        store.rows[q] = None;
                    }
                }
            }
            for (y, centre, window) in ready {
                let window: Vec<&NoiseRow> = window.iter().map(Arc::as_ref).collect();
                after_noise(kernel, y, kernel.noise.finish_row(&window, centre))?;
            }
            Ok(())
        };

    let finish_row = |row: usize, sums: Vec<[f32; 3]>| -> Result<(), RenderError> {
        let started = Instant::now();
        let y_sum = y_sums[row];
        let pixels: Vec<[f32; 3]> = sums
            .iter()
            .zip(&x_sums)
            .map(|(sum, x_sum)| {
                let weight = x_sum * y_sum;
                let pixel = sum.map(|value| value / weight);
                match linear {
                    Some(matrix) => linear_stage(matrix, pixel),
                    None => pixel,
                }
            })
            .collect();
        match spatial {
            Some(kernel) if noise.is_some() => noise_row(kernel, row, pixels)?,
            Some(kernel) if defringe.is_some() => defringe_row(kernel, row, pixels)?,
            Some(kernel) => spatial_row(kernel, row, pixels)?,
            None if shows(row) => write_row(row, &pixels)?,
            None => {}
        }
        display_nanos.fetch_add(
            u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
        Ok(())
    };

    let develop_strip = |strip: usize| -> Result<(), RenderError> {
        let (top, rows) = strip_rows(strip);
        let developed =
            source.develop(PixelRect::new(region.x, region.y + top, region.width, rows))?;
        let (first, last) = output_rows(&y_map, top, rows);
        let mut partial = vec![vec![[0.0_f32; 3]; out_width]; last - first + 1];
        let mut row_sum = vec![[0.0_f32; 3]; out_width];
        for (row, pixels) in developed
            .pixels()
            .chunks_exact(region.width as usize)
            .enumerate()
        {
            row_sum.fill([0.0; 3]);
            for (pixel, taps) in pixels.iter().zip(&x_map) {
                for &(column, weight) in taps {
                    let sum = &mut row_sum[column as usize];
                    for channel in 0..3 {
                        sum[channel] += pixel[channel] * weight;
                    }
                }
            }
            for &(out_row, weight) in &y_map[top as usize + row] {
                if weight == 0.0 {
                    continue;
                }
                let target = &mut partial[out_row as usize - first];
                for (target, sum) in target.iter_mut().zip(&row_sum) {
                    for channel in 0..3 {
                        target[channel] += sum[channel] * weight;
                    }
                }
            }
        }
        drop(developed);

        let mut ready = Vec::new();
        {
            let mut store = store.lock().map_err(|_| RenderError::WorkerPanicked)?;
            for (offset, sums) in partial.into_iter().enumerate() {
                let row = first + offset;
                store.pending[row] -= 1;
                let merged = match store.sums[row].take() {
                    None => sums,
                    Some(mut earlier) => {
                        for (target, value) in earlier.iter_mut().zip(&sums) {
                            for channel in 0..3 {
                                target[channel] += value[channel];
                            }
                        }
                        earlier
                    }
                };
                if store.pending[row] == 0 {
                    ready.push((row, merged));
                } else {
                    store.sums[row] = Some(merged);
                }
            }
        }
        for (row, sums) in ready {
            finish_row(row, sums)?;
        }
        Ok(())
    };

    run_strips(strips, control, RenderStep::Developing, develop_strip)?;

    let display = Duration::from_nanos(display_nanos.load(Ordering::Relaxed));
    if let Some(film) = film {
        if control.cancelled() {
            return Err(RenderError::Cancelled);
        }
        let (rgb, filmed) = film.finish(&final_pass, &vignettes, workers(control), |_| grain)?;
        return Ok((rgb, display + filmed));
    }
    let rgb = target
        .into_inner()
        .map_err(|_| RenderError::WorkerPanicked)?;
    Ok((rgb, display))
}

/// The source stage as the render's strips develop it: under the
/// settings' white balance (`None` for As Shot, else the multipliers the
/// source stage calibrates with in place of the camera's).
pub(crate) struct StripSource<'a> {
    source: &'a MosaicSource,
    white_balance: Option<[f32; 3]>,
    plane: Plane,
    /// The photo's Clarity base under the white balance, when the spatial
    /// stage has Clarity (#128).
    clarity: Option<ClarityBase>,
    /// The spots' patches on the plane (#131), blended over every
    /// developed rectangle.
    spots: Vec<image_domain::SpotPatch>,
}

/// The pixels a render reads: the developed frame, or a binned level of it
/// (whose pixels are blocks of [`BinGrid`]).
#[derive(Clone, Copy, Debug)]
enum Plane {
    Developed,
    Binned(BinGrid),
}

impl StripSource<'_> {
    /// The plane's size.
    pub(crate) fn dimensions(&self) -> Dimensions {
        match self.plane {
            Plane::Developed => self.source.developed_dimensions(),
            Plane::Binned(grid) => grid.dimensions(),
        }
    }

    /// The in-camera aspect crop, centred on the plane.
    fn default_crop(&self) -> Option<PixelRect> {
        match self.plane {
            Plane::Developed => self.source.in_camera_aspect_crop(),
            Plane::Binned(grid) => self
                .source
                .metadata()
                .in_camera_aspect
                .map(|aspect| aspect.centred_crop(grid.dimensions())),
        }
    }

    /// Developed pixels per plane pixel side.
    fn factor(&self) -> u32 {
        match self.plane {
            Plane::Developed => 1,
            Plane::Binned(grid) => grid.factor(),
        }
    }

    /// The developed-frame point at plane point `point`.
    fn developed_point(&self, point: (f64, f64)) -> (f64, f64) {
        match self.plane {
            Plane::Developed => point,
            Plane::Binned(grid) => {
                let factor = f64::from(grid.factor());
                let (x, y) = grid.origin();
                (
                    f64::from(x) + point.0 * factor,
                    f64::from(y) + point.1 * factor,
                )
            }
        }
    }

    /// Plane pixels per developed pixel, the spatial kernel's level scale.
    pub(crate) fn level_scale(&self) -> f64 {
        1.0 / f64::from(self.factor())
    }

    /// The developed-frame point plane pixel `(0, 0)`'s corner is at.
    pub(crate) fn level_origin(&self) -> (f64, f64) {
        match self.plane {
            Plane::Developed => (0.0, 0.0),
            Plane::Binned(grid) => {
                let (x, y) = grid.origin();
                (f64::from(x), f64::from(y))
            }
        }
    }

    /// The developed frame's size.
    pub(crate) fn stored_dimensions(&self) -> Dimensions {
        self.source.developed_dimensions()
    }

    /// Develops (or bins) one rectangle of the plane, with the spots.
    fn develop(&self, rect: PixelRect) -> Result<WorkingLinearRgb, RenderError> {
        let developed = self.develop_plain(rect)?;
        let bounds = image_domain::PixelBounds {
            x0: rect.x as i32,
            y0: rect.y as i32,
            x1: (rect.x + rect.width) as i32,
            y1: (rect.y + rect.height) as i32,
        };
        if !self
            .spots
            .iter()
            .any(|patch| patch.bounds.intersects(&bounds))
        {
            return Ok(developed);
        }
        let dimensions = developed.dimensions();
        let mut pixels = developed.into_pixels();
        for patch in &self.spots {
            patch.blend_into(&mut pixels, bounds);
        }
        Ok(WorkingLinearRgb::new(dimensions, pixels)?)
    }

    /// Develops (or bins) one rectangle of the plane as decoded, before any
    /// spot.
    pub(crate) fn develop_plain(&self, rect: PixelRect) -> Result<WorkingLinearRgb, RenderError> {
        Ok(match (self.plane, self.white_balance) {
            (Plane::Developed, Some(multipliers)) => {
                self.source.develop_region_with(rect, multipliers)?
            }
            (Plane::Developed, None) => self.source.develop_region(rect)?,
            (Plane::Binned(grid), Some(multipliers)) => {
                self.source
                    .bin_region_with(grid, rect, multipliers)?
                    .into_parts()
                    .0
            }
            (Plane::Binned(grid), None) => self.source.bin_region(grid, rect)?.into_parts().0,
        })
    }
}

/// Runs `develop_strip` for every strip on `control`'s workers, stopping at
/// the first error or a cancel.
/// The worker threads a render runs on.
fn workers(control: &RenderControl<'_>) -> usize {
    control.workers.map_or_else(
        || thread::available_parallelism().map_or(1, usize::from),
        usize::from,
    )
}

pub(crate) fn run_strips(
    strips: usize,
    control: &RenderControl<'_>,
    step: fn(f32) -> RenderStep,
    develop_strip: impl Fn(usize) -> Result<(), RenderError> + Sync,
) -> Result<(), RenderError> {
    control.report(step(0.0));
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let cancelled = AtomicBool::new(false);
    let workers = workers(control).clamp(1, strips.max(1));
    thread::scope(|scope| -> Result<(), RenderError> {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| -> Result<(), RenderError> {
                    if let Some(start) = control.worker_start {
                        start();
                    }
                    loop {
                        if control.cancelled() {
                            cancelled.store(true, Ordering::Relaxed);
                            next.store(strips, Ordering::Relaxed);
                            return Err(RenderError::Cancelled);
                        }
                        let strip = next.fetch_add(1, Ordering::Relaxed);
                        if strip >= strips {
                            return Ok(());
                        }
                        if let Err(error) = develop_strip(strip) {
                            next.store(strips, Ordering::Relaxed);
                            return Err(error);
                        }
                        let done = done.fetch_add(1, Ordering::Relaxed) + 1;
                        control.report(step(done as f32 / strips as f32));
                    }
                })
            })
            .collect();
        let mut first_error = None;
        for handle in handles {
            let result = handle.join().map_err(|_| RenderError::WorkerPanicked)?;
            if let Err(error) = result {
                first_error.get_or_insert(error);
            }
        }
        match first_error {
            Some(_) if cancelled.load(Ordering::Relaxed) => Err(RenderError::Cancelled),
            Some(error) => Err(error),
            None => Ok(()),
        }
    })?;
    Ok(())
}

/// Develops `plan.region` in parallel strips and resamples it through the
/// straightened framing: every output pixel averages `samples × samples`
/// bilinear samples at `to_stored` of its sub-pixel centres, in
/// scene-linear light. Each sample belongs to the strip holding its upper
/// bilinear row (strips develop one extra row for the lower one), so the
/// strips partition the samples exactly. Rows are finished as for the level
/// render, once every strip that can reach them is in.
///
/// A spatial stage runs on the developed pixels before the resample, so the
/// detail is the same at any angle: each strip develops the kernel's reach
/// more rows (and `plan.develop`'s columns) around its own, applies the
/// linear and spatial stages, and samples from its own rows of the result.
fn develop_rotated_to_rgb8(
    source: &StripSource<'_>,
    plan: &OutputPlan,
    to_stored: SourceMap,
    samples: u32,
    stages: &StageParams,
    pass: SpatialPass<'_>,
    control: &RenderControl<'_>,
) -> Result<(Vec<u8>, Duration), RenderError> {
    let SpatialPass {
        kernel: spatial,
        plane: spatial_stage,
    } = pass;
    let region = plan.region;
    let margin = plan.develop;
    let output = plan.output;
    let (out_width, out_height) = (output.width() as usize, output.height() as usize);
    let strips = region.height.div_ceil(STRIP_ROWS) as usize;
    let last_strip = strips - 1;
    // Output pixel coordinates → region-local coordinates with pixel centres
    // on integers, as bilinear sampling wants them.
    let local = to_stored.then(
        Affine::translation(-f64::from(region.x) - 0.5, -f64::from(region.y) - 0.5).coefficients(),
    );
    let warp = match local {
        SourceMap::Warp(warp) => Some(warp),
        SourceMap::Affine(_) => None,
    };
    let [a, b, c, d, e, f] = local.affine().unwrap_or([0.0; 6]);
    let to_local = |x: f64, y: f64| match &warp {
        None => (a * x + b * y + e, c * x + d * y + f),
        Some(warp) => warp.to_source((x, y)).unwrap_or(OUTSIDE),
    };
    let (max_u, max_v) = (f64::from(region.width - 1), f64::from(region.height - 1));
    let owner = |v: f64| (v.clamp(0.0, max_v) as u32 / STRIP_ROWS) as usize;
    // A warp's rows: the columns each strip's samples can come from.
    let warped_columns = warp.map(|warp| WarpedColumns::new(&warp, output, max_v));
    // The strips an output row's samples can fall in, from its corners.
    let row_strips: Vec<(usize, usize)> = (0..out_height)
        .map(|row| {
            if let Some(columns) = &warped_columns {
                return columns.strips(row);
            }
            let (y0, y1) = (row as f64, row as f64 + 1.0);
            let ys = [0.0, out_width as f64].map(|x| [c * x + d * y0 + f, c * x + d * y1 + f]);
            let ys = ys.as_flattened();
            let low = ys.iter().copied().fold(f64::INFINITY, f64::min);
            let high = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            (owner(low), owner(high))
        })
        .collect();
    let store = Mutex::new(RowStore {
        pending: row_strips
            .iter()
            .map(|&(first, last)| (last - first + 1) as u32)
            .collect(),
        sums: vec![None; out_height],
    });
    let target = Mutex::new(vec![0_u8; output.pixel_count()? * 3]);
    let display_nanos = AtomicU64::new(0);
    let linear = (!stages.linear.is_identity()).then_some(stages.linear.matrix);
    let final_pass = stages.final_pass;
    let tone = final_pass.tone.prepare_for(final_pass.tone_curve);
    // With a spatial stage the linear stage runs before it, per strip.
    let late_linear = if spatial.is_some() { None } else { linear };
    let step = 1.0 / f64::from(samples);
    let offsets: Vec<f64> = (0..samples)
        .map(|index| (f64::from(index) + 0.5) * step)
        .collect();
    let norm = 1.0 / (samples * samples) as f32;

    let vignettes = plan.vignettes(source, &final_pass);
    let no_vignettes = vignettes == Vignettes::OFF;
    let curves = final_pass.curves.map(|curves| curves.table());
    let grading = final_pass.grading.map(|grading| grading.prepare());
    let lut = final_pass
        .lut
        .and_then(|lut| lut.prepare(final_pass.tone_curve));
    // The grain (#265) for each output pixel's own footprint (one for the
    // frame unless it warps), as the Develop view plans it.
    let factor = f64::from(source.factor());
    let grain = vignettes.grain_plans(
        to_stored
            .affine()
            .map(|_| to_stored.scale_at((0.0, 0.0)) * factor),
    );
    // The film stage (#479): the rows keep each pixel up to the film.
    let film = FilmFinish::new(
        &final_pass,
        &vignettes,
        plan.output_space,
        output,
        plan.to_frame,
        to_stored.scale_at((out_width as f64 / 2.0, out_height as f64 / 2.0)) * factor,
    )?;
    let finish_row = |row: usize, sums: Vec<[f32; 3]>| -> Result<(), RenderError> {
        if let Some(film) = &film {
            return film.put(
                &final_pass,
                sums.iter().enumerate().map(|(x, sum)| {
                    let mut pixel = sum.map(|value| value * norm);
                    if let Some(matrix) = late_linear {
                        pixel = linear_stage(matrix, pixel);
                    }
                    let centre = (x as f64 + 0.5, row as f64 + 0.5);
                    let stored = to_stored
                        .apply(centre)
                        .map(|point| source.developed_point(point));
                    ((x as u32, row as u32), pixel, stored)
                }),
            );
        }
        let started = Instant::now();
        let bytes: Vec<u8> = sums
            .iter()
            .enumerate()
            .flat_map(|(x, sum)| {
                let mut pixel = sum.map(|value| value * norm);
                if let Some(matrix) = late_linear {
                    pixel = linear_stage(matrix, pixel);
                }
                if no_vignettes {
                    return final_pass_rgb8_in(
                        plan.output_space,
                        pixel,
                        final_pass.exposure_scale,
                        &tone,
                        final_pass.tone_curve,
                        lut.as_ref(),
                        curves.as_ref(),
                        grading.as_ref(),
                        final_pass.profile.as_ref(),
                    );
                }
                let centre = (x as f64 + 0.5, row as f64 + 0.5);
                let grain = grain.map(|grain| grain.at(|| to_stored.scale_at(centre) * factor));
                final_pass_at_rgb8_in(
                    plan.output_space,
                    pixel,
                    final_pass.exposure_scale,
                    &tone,
                    final_pass.tone_curve,
                    lut.as_ref(),
                    curves.as_ref(),
                    grading.as_ref(),
                    &vignettes,
                    PixelAt {
                        stored: to_stored
                            .apply(centre)
                            .map(|point| source.developed_point(point)),
                        frame: plan.to_frame.apply(centre),
                    },
                    final_pass.profile.as_ref(),
                    grain.as_ref(),
                )
            })
            .collect();
        {
            let mut target = target.lock().map_err(|_| RenderError::WorkerPanicked)?;
            let start = row * out_width * 3;
            target[start..start + bytes.len()].copy_from_slice(&bytes);
        }
        display_nanos.fetch_add(
            u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
        Ok(())
    };

    let develop_strip = |strip: usize| -> Result<(), RenderError> {
        let top = strip as u32 * STRIP_ROWS;
        let rows = (STRIP_ROWS + 1).min(region.height - top);
        let mut plain = None;
        let mut filtered = Vec::new();
        let pixels: &[[f32; 3]] = match spatial {
            None => plain
                .insert(source.develop(PixelRect::new(
                    region.x,
                    region.y + top,
                    region.width,
                    rows,
                ))?)
                .pixels(),
            Some(kernel) => {
                let reach = kernel.full_reach();
                // The strip's rows in `margin`, widened by the reach.
                let first = region.y + top;
                let from = first.saturating_sub(reach).max(margin.y);
                let to = (first + rows + reach).min(margin.y + margin.height);
                // The white-balanced develop, then the linear and spatial
                // stages, as in the Develop view.
                let block =
                    source.develop(PixelRect::new(margin.x, from, margin.width, to - from))?;
                let mut pixels = block.pixels().to_vec();
                drop(block);
                if let Some(matrix) = linear {
                    for pixel in &mut pixels {
                        *pixel = linear_stage(matrix, *pixel);
                    }
                }
                let factor = f64::from(source.factor());
                let at = source.developed_point((f64::from(margin.x) + 0.5, f64::from(from) + 0.5));
                let clarity = source.clarity.as_ref().map(|base| ClaritySampling {
                    base,
                    placement: base.placement(at, (factor, factor)),
                });
                // Process 9's coarse cells (#152) stay on the plane's grid
                // from strip to strip, and the local masks (#198) on the
                // frame.
                let applied = kernel.with_origin(margin.x, from).apply_local(
                    margin.width as usize,
                    (to - from) as usize,
                    &pixels,
                    clarity,
                    spatial_stage.detail(at, (factor, factor)),
                );
                let (left, skip) = ((region.x - margin.x) as usize, (first - from) as usize);
                filtered = applied
                    .chunks_exact(margin.width as usize)
                    .skip(skip)
                    .take(rows as usize)
                    .flat_map(|row| row[left..left + region.width as usize].iter().copied())
                    .collect();
                &filtered
            }
        };
        let width = region.width as usize;
        let fetch = |x: usize, y: usize| pixels[y * width + x];
        // The owned sample rows, widened to everything at the ends (samples
        // beyond the region clamp to its edge rows).
        let low = if strip == 0 {
            f64::NEG_INFINITY
        } else {
            f64::from(top)
        };
        let high = if strip == last_strip {
            f64::INFINITY
        } else {
            f64::from(top + STRIP_ROWS)
        };
        let mut partial: Vec<(usize, usize, Vec<[f32; 3]>)> = Vec::new();
        for (row, &(first, last)) in row_strips.iter().enumerate() {
            if strip < first || strip > last {
                continue;
            }
            // The pixels whose samples can reach this strip: v over pixel
            // `i` spans `c·i + base + [min(0,c)+min(0,d), max(0,c)+max(0,d)]`.
            let base = d * row as f64 + f;
            let reach = (c.min(0.0) + d.min(0.0), c.max(0.0) + d.max(0.0));
            let (from, to) = if let Some(columns) = &warped_columns {
                columns.columns(row, strip)
            } else if c.abs() < 1e-12 {
                if base + reach.1 >= low - 1.0 && base + reach.0 <= high + 1.0 {
                    (0, out_width)
                } else {
                    (0, 0)
                }
            } else {
                let bound_a = (low - 1.0 - base - reach.1) / c;
                let bound_b = (high + 1.0 - base - reach.0) / c;
                let (lo, hi) = (bound_a.min(bound_b), bound_a.max(bound_b));
                let from = (lo.floor() - 1.0).clamp(0.0, out_width as f64) as usize;
                let to = (hi.ceil() + 2.0).clamp(0.0, out_width as f64) as usize;
                (from, to.max(from))
            };
            let mut sums = vec![[0.0_f32; 3]; to - from];
            for (column, sum) in (from..to).zip(&mut sums) {
                for &dy in &offsets {
                    let y = row as f64 + dy;
                    for &dx in &offsets {
                        let x = column as f64 + dx;
                        let (u, v) = to_local(x, y);
                        let v = v.clamp(0.0, max_v);
                        let y_top = v as u32;
                        if (y_top / STRIP_ROWS) as usize != strip {
                            continue;
                        }
                        let u = u.clamp(0.0, max_u);
                        let x_left = u as usize;
                        let x_right = (x_left + 1).min(width - 1);
                        let y_upper = (y_top - top) as usize;
                        let y_lower = (y_top + 1).min(region.height - 1) as usize - top as usize;
                        let (fx, fy) = ((u - x_left as f64) as f32, (v - f64::from(y_top)) as f32);
                        let upper_left = fetch(x_left, y_upper);
                        let upper_right = fetch(x_right, y_upper);
                        let lower_left = fetch(x_left, y_lower);
                        let lower_right = fetch(x_right, y_lower);
                        for channel in 0..3 {
                            let upper = upper_left[channel]
                                + (upper_right[channel] - upper_left[channel]) * fx;
                            let lower = lower_left[channel]
                                + (lower_right[channel] - lower_left[channel]) * fx;
                            sum[channel] += upper + (lower - upper) * fy;
                        }
                    }
                }
            }
            partial.push((row, from, sums));
        }
        drop(plain);
        drop(filtered);

        let mut ready = Vec::new();
        {
            let mut store = store.lock().map_err(|_| RenderError::WorkerPanicked)?;
            for (row, from, sums) in partial {
                store.pending[row] -= 1;
                let mut merged = store.sums[row]
                    .take()
                    .unwrap_or_else(|| vec![[0.0; 3]; out_width]);
                for (target, value) in merged[from..].iter_mut().zip(&sums) {
                    for channel in 0..3 {
                        target[channel] += value[channel];
                    }
                }
                if store.pending[row] == 0 {
                    ready.push((row, merged));
                } else {
                    store.sums[row] = Some(merged);
                }
            }
        }
        for (row, sums) in ready {
            finish_row(row, sums)?;
        }
        Ok(())
    };

    run_strips(strips, control, RenderStep::Developing, develop_strip)?;

    let display = Duration::from_nanos(display_nanos.load(Ordering::Relaxed));
    if let Some(film) = film {
        if control.cancelled() {
            return Err(RenderError::Cancelled);
        }
        let (rgb, filmed) = film.finish(&final_pass, &vignettes, workers(control), |centre| {
            grain.map(|grain| grain.at(|| to_stored.scale_at(centre) * factor))
        })?;
        return Ok((rgb, display + filmed));
    }
    let rgb = target
        .into_inner()
        .map_err(|_| RenderError::WorkerPanicked)?;
    Ok((rgb, display))
}

/// Output columns per cell when bounding a warped resample's rows.
const WARP_CELL: usize = 8;

/// For a warped resample, the strips each output row's samples fall in and
/// the columns each of those strips feeds: from `v` (region-local row) at
/// every row edge and every [`WARP_CELL`]th column, each cell's range
/// padded by a pixel for the curve between its corners and the sub-pixel
/// samples.
struct WarpedColumns {
    rows: Vec<WarpedRow>,
}

struct WarpedRow {
    first: usize,
    /// Columns `[from, to)` per strip from `first`.
    columns: Vec<(usize, usize)>,
}

impl WarpedColumns {
    fn new(warp: &image_domain::Warp, output: Dimensions, max_v: f64) -> Self {
        let (width, height) = (output.width() as usize, output.height() as usize);
        let cells = width.div_ceil(WARP_CELL);
        let edge_v = |y: usize| -> Vec<f64> {
            (0..=cells)
                .map(|cell| {
                    let x = (cell * WARP_CELL).min(width) as f64;
                    warp.to_source((x, y as f64)).unwrap_or(OUTSIDE).1
                })
                .collect()
        };
        let owner = |v: f64| (v.clamp(0.0, max_v) as u32 / STRIP_ROWS) as usize;
        let mut rows = Vec::with_capacity(height);
        let mut top = edge_v(0);
        for row in 0..height {
            let bottom = edge_v(row + 1);
            let spans: Vec<(usize, usize)> = (0..cells)
                .map(|cell| {
                    let corners = [top[cell], top[cell + 1], bottom[cell], bottom[cell + 1]];
                    let low = corners.iter().copied().fold(f64::INFINITY, f64::min);
                    let high = corners.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                    (owner(low - 1.0), owner(high + 1.0))
                })
                .collect();
            let first = spans.iter().map(|span| span.0).min().unwrap_or(0);
            let last = spans.iter().map(|span| span.1).max().unwrap_or(0);
            let columns = (first..=last)
                .map(|strip| {
                    let touching = || {
                        spans
                            .iter()
                            .enumerate()
                            .filter(move |(_, span)| span.0 <= strip && strip <= span.1)
                            .map(|(cell, _)| cell)
                    };
                    match (touching().next(), touching().next_back()) {
                        (Some(lo), Some(hi)) => (lo * WARP_CELL, ((hi + 1) * WARP_CELL).min(width)),
                        _ => (0, 0),
                    }
                })
                .collect();
            rows.push(WarpedRow { first, columns });
            top = bottom;
        }
        Self { rows }
    }

    /// The first and last strip `row` samples from.
    fn strips(&self, row: usize) -> (usize, usize) {
        let row = &self.rows[row];
        (row.first, row.first + row.columns.len() - 1)
    }

    /// The columns of `row` whose samples can fall in `strip`.
    fn columns(&self, row: usize, strip: usize) -> (usize, usize) {
        let row = &self.rows[row];
        row.columns
            .get(strip.wrapping_sub(row.first))
            .copied()
            .unwrap_or((0, 0))
    }
}

/// A render failure.
#[derive(Debug)]
pub enum RenderError {
    Decode(RawDecodeError),
    Develop(DevelopError),
    Domain(DomainError),
    Settings(SettingsError),
    InvalidCrop {
        crop: PixelRect,
        frame: Dimensions,
    },
    InvalidSize,
    /// [`render_source`]'s source develops under another process than the
    /// request's, or with another lateral chromatic aberration correction
    /// (Profile corrections, #167).
    SourceProcess,
    Cancelled,
    WorkerPanicked,
    /// The film stage (#479) failed: its data could not be read.
    Film(String),
}

impl fmt::Display for RenderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decode(source) => write!(formatter, "{source}"),
            Self::Develop(source) => write!(formatter, "{source}"),
            Self::Domain(source) => write!(formatter, "invalid image: {source}"),
            Self::Settings(source) => write!(formatter, "invalid develop settings: {source}"),
            Self::InvalidCrop { crop, frame } => write!(
                formatter,
                "crop {}x{} at ({}, {}) is outside the {}x{} displayed frame",
                crop.width,
                crop.height,
                crop.x,
                crop.y,
                frame.width(),
                frame.height()
            ),
            Self::InvalidSize => write!(formatter, "the output size must be at least 1"),
            Self::SourceProcess => write!(
                formatter,
                "the decoded source develops under another process version or lens \
                 profile setting"
            ),
            Self::Cancelled => write!(formatter, "cancelled"),
            Self::WorkerPanicked => write!(formatter, "a develop worker panicked"),
            Self::Film(reason) => write!(formatter, "{reason}"),
        }
    }
}

impl std::error::Error for RenderError {}

impl From<RawDecodeError> for RenderError {
    fn from(source: RawDecodeError) -> Self {
        match source {
            RawDecodeError::Cancelled => Self::Cancelled,
            source => Self::Decode(source),
        }
    }
}

impl From<DevelopError> for RenderError {
    fn from(source: DevelopError) -> Self {
        match source {
            DevelopError::Cancelled => Self::Cancelled,
            source => Self::Develop(source),
        }
    }
}

impl From<DomainError> for RenderError {
    fn from(source: DomainError) -> Self {
        Self::Domain(source)
    }
}

impl From<SettingsError> for RenderError {
    fn from(source: SettingsError) -> Self {
        Self::Settings(source)
    }
}
