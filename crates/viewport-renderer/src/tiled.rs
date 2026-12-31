//! Tiled composition of RGBA16F level planes (#51).
//!
//! Level planes and tiles are uploaded once as RGBA16F textures (8 bytes per
//! pixel, half of RGBA32F). An exposure tick re-runs only [`TiledCompositor::compose`]
//! (which also applies the process's tone curve and the sRGB encoding):
//! one render pass into a fresh, immutable RGBA8 texture, drawing the
//! resident layers coarse to fine. Each draw carries its own level mapping and
//! core rectangle and all of them share the frame's screen-to-developed
//! affine, which also carries the EXIF display orientation.
//!
//! The keyed stages before it run once per plane into new planes:
//! [`TiledCompositor::apply_linear`] (a 3×3 matrix) and
//! [`TiledCompositor::apply_spatial`] (process 6's sharpening and chroma
//! noise reduction, two separable passes through an RGBA32F intermediate).
//! Texture and Clarity (#128) run as separate "rich" pipelines
//! ([`TiledCompositor::apply_spatial_with`]) that also read the photo's
//! Clarity base ([`TiledCompositor::upload_clarity_base`]); a kernel
//! without them runs exactly the pipelines it ran before.
//!
//! Frames come from an exact-size [`TexturePool`] with a byte cap (#25), so
//! a slider tick does not allocate a viewport-sized texture. The stages are
//! recorded, not submitted one by one (#138): one encoder collects the
//! stage runs until the next compose, readback or
//! [`TiledCompositor::wait_idle`], which submits them with its own work, or
//! until [`STAGE_RUNS_PER_SUBMIT`] have been recorded, so the GPU starts on
//! a long batch while the rest is recorded. Their intermediates come from a pool
//! of the same kind, with their bind groups, and their parameters from a
//! small cache keyed by the uniform bytes. Nothing is read
//! back to the CPU for display: [`TiledCompositor::readbacks`] counts every
//! readback (tests, benchmarks, snapshots and the CPU fallback), so a drag
//! can be shown to make none.

use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};

use bytemuck::cast_slice;
use half::f16;
use half::slice::{HalfBitsSliceExt, HalfFloatSliceExt};
use wgpu::util::DeviceExt;

use image_domain::{
    CameraProfile, ClarityBase, ClarityPlacement, ColourGrading, DefringeKernel, GrainPlan,
    GrainPlans, LocalDetail, LocalTerms, LookLut, Lut3d, MAX_KERNEL_RADIUS, NoiseReductionKernel,
    OutputSpace, ProfileStage, RasterKey, SourceMap, SpatialKernel, SpatialPreview,
    ToneAdjustments, ToneCurve, ToneCurves, Vignettes,
};

use crate::brush_layers::{self, BrushLayers};
use crate::histogram::{ClippingOverlay, HISTOGRAM_BINS, Histogram};
use crate::pass_timing::{PassStamp, PassTimer};
use crate::reference::{display_rgb_in, quantize};
use crate::texture_pool::{Pool, PoolKey, TextureKey, TexturePool, TexturePoolStats};
use crate::unroll;
use crate::{OUTPUT_FORMAT, RenderError};

mod film;
pub use film::{FilmCachePolicy, FilmStats, film_reach};
mod spots;

pub use spots::{SpotContext, SpotPatchPlane};

pub const TILE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
pub const TILE_BYTES_PER_PIXEL: u64 = 8;
pub const TILE_FORMAT_LABEL: &str = "RGBA16Float (8 bytes/pixel)";
/// The spatial stage's row-pass intermediate.
const SPATIAL_ROWS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
/// The masked spatial stage's row moments of the sharpening log (#127).
const SPATIAL_MOMENTS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Float;
/// The rich spatial stage's row moments and band blurs (#128).
const SPATIAL_AUX_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
/// Process 9's fine band, the row blur of the sharpening log (#184); its
/// mask moments are [`SPATIAL_MOMENTS_FORMAT`]'s.
const SPATIAL_FINE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
/// A Clarity base: the guide and the base per cell (#128).
const CLARITY_BASE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Float;
/// Supersamples per axis are capped; levels are chosen so that display
/// minification stays below this.
pub const MAX_SUPERSAMPLES: u32 = 4;
/// The colour around the photo until [`TiledCompositor::set_letterbox`]
/// changes it, and always in [`compose_reference`].
const LETTERBOX: [u8; 4] = [14, 15, 13, 255];
/// The frame uniform: 25 vec4s of parameters, then the masks and the
/// Masks tool's overlay (#198), then Calibration and the Colour Mixer
/// (#249), then the Tone Curve (#248): one vec4 saying whether it is on and
/// its table, then the camera profile (#254), then Colour Grading (#267),
/// then film grain (#265), then the film stage (#479).
const FRAME_BYTES: u64 = 400
    + 4 * (image_domain::MASK_UNIFORM_LEN
        + image_domain::OVERLAY_FLOATS
        + image_domain::COLOUR_UNIFORM_LEN
        + 4
        + image_domain::CURVE_UNIFORM_LEN
        + image_domain::PROFILE_UNIFORM_LEN
        + image_domain::GRADING_UNIFORM_LEN
        + image_domain::GRAIN_UNIFORM_LEN
        + FILM_UNIFORM_LEN) as u64;
/// Where the overlay starts in the frame uniform, in floats.
const OVERLAY_AT: usize = 100 + image_domain::MASK_UNIFORM_LEN;
/// Where Calibration and the Colour Mixer (#249) start, in floats.
const COLOUR_AT: usize = OVERLAY_AT + image_domain::OVERLAY_FLOATS;
/// Where the Tone Curve starts in the frame uniform, in floats.
const CURVES_AT: usize = COLOUR_AT + image_domain::COLOUR_UNIFORM_LEN;
/// Where the camera profile (#254) starts in the frame uniform, in floats.
const PROFILE_AT: usize = CURVES_AT + 4 + image_domain::CURVE_UNIFORM_LEN;
/// Where Colour Grading (#267) starts in the frame uniform, in floats.
const GRADING_AT: usize = PROFILE_AT + image_domain::PROFILE_UNIFORM_LEN;
/// Where film grain (#265) starts in the frame uniform, in floats.
const GRAIN_AT: usize = GRADING_AT + image_domain::GRADING_UNIFORM_LEN;
/// Where the film stage (#479) starts in the frame uniform, in floats.
const FILM_AT: usize = GRAIN_AT + image_domain::GRAIN_UNIFORM_LEN;
/// The film stage's floats: its mode (0 off, 1 before the film, 2 after
/// it) and the film window's place ([`crate::film::FilmGeometry::uniform`]).
const FILM_UNIFORM_LEN: usize = 8;
/// The film's input, read back for the film stage (#479).
const FILM_INPUT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
/// Camera profiles' tables (#254) kept on the GPU, by profile.
const PROFILE_TEXTURES: usize = 2;
/// LUT tables (#81) kept on the GPU, by table.
const LUT_TEXTURES: usize = 4;
const DRAW_BYTES: u64 = 96;
/// Default byte cap of the frame texture pool: enough for the frames two
/// side-by-side 6K viewports keep in use (on screen and being composed).
pub const FRAME_POOL_BYTES: u64 = 192 * 1024 * 1024;
/// Byte cap of the spatial stage's intermediate pool (#138): the masked
/// intermediates of a binned Fit plane of a 50 MP photo (about 77 MB) and
/// of the 1:1 tiles. A larger plane's are made for its run alone.
pub const SPATIAL_SCRATCH_POOL_BYTES: u64 = 128 * 1024 * 1024;
/// Stage runs recorded before they are submitted without waiting for the
/// next compose (#138). One submit per compose would leave the GPU idle
/// while a 1:1 view records its 48 tiles; batches of 8 overlap recording
/// with the GPU work and still cut the submits six-fold.
pub const STAGE_RUNS_PER_SUBMIT: u32 = 8;
/// The cells along a row or down a column that one workgroup of process
/// 9's cell steps covers (`CELL_RUN` in `spatial_presence.wgsl`, #184).
const PRESENCE_CELL_RUN: u32 = 64;
/// Process 9 runs whose intermediates stay held after them (#184), so the
/// next tiles of a tick each write a set of their own and the GPU can
/// overlap their passes instead of waiting for one shared set.
const PRESENCE_SCRATCH_HELD: usize = 3;
/// Stage parameter bind groups kept for reuse: a drag tick needs one per
/// drawn level.
const PARAMETER_CACHE_ENTRIES: usize = 32;
/// Clarity placement buffers kept for reuse (#128): one per drawn tile.
const PLACEMENT_CACHE_ENTRIES: usize = 256;

/// `spatial_local.wgsl`'s `local_detail` in the columns' aux group (#198).
const LOCAL_DETAIL_BINDING: u32 = 6;
/// `spatial_local.wgsl`'s `brush_rasters` (#198, step 5).
const LOCAL_BRUSH_BINDING: u32 = 7;

/// Bytes of an RGBA16F plane.
pub const fn rgba16f_bytes(width: u32, height: u32) -> u64 {
    width as u64 * height as u64 * TILE_BYTES_PER_PIXEL
}

/// Packs scene-linear RGB into RGBA16F (alpha 1). Values beyond the f16
/// range saturate to infinity, which displays as clipped white or black.
pub fn pack_rgba16f(pixels: &[[f32; 3]]) -> Vec<u16> {
    let mut rgba = Vec::with_capacity(pixels.len() * 4);
    for pixel in pixels {
        rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 1.0]);
    }
    let mut packed = vec![0_u16; rgba.len()];
    packed
        .as_mut_slice()
        .reinterpret_cast_mut::<f16>()
        .convert_from_f32_slice(&rgba);
    packed
}

/// Supersamples per axis for a draw that shows `level_per_screen` level
/// pixels per screen pixel.
pub fn supersample_factor(level_per_screen: f64) -> u32 {
    if level_per_screen.is_finite() && level_per_screen > 1.0 {
        (level_per_screen.ceil() as u32).clamp(1, MAX_SUPERSAMPLES)
    } else {
        1
    }
}

/// One RGBA16F plane on the GPU (a whole level, a tile, or a stage output).
pub struct TilePlane {
    id: u64,
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    width: u32,
    height: u32,
}

impl TilePlane {
    pub const fn width(&self) -> u32 {
        self.width
    }

    pub const fn height(&self) -> u32 {
        self.height
    }

    pub const fn bytes(&self) -> u64 {
        rgba16f_bytes(self.width, self.height)
    }

    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }
}

impl std::fmt::Debug for TilePlane {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TilePlane")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// The frame to compose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ComposeView {
    pub width: u32,
    pub height: u32,
    /// Screen pixel coordinates `(sx, sy)` (pixel centres at `.5`) → stored
    /// pixels: affine (`stored.x = m[0]·sx + m[1]·sy + m[4]`,
    /// `stored.y = m[2]·sx + m[3]·sy + m[5]`), or through a perspective and
    /// distortion warp (#121), which the shader evaluates per sample.
    pub screen_to_stored: SourceMap,
    pub exposure_scale: f32,
    /// The process's base tone curve, applied after exposure and before the
    /// sRGB encoding; `None` clips at the display encoding alone.
    pub tone_curve: Option<ToneCurve>,
    /// The tone controls (#56), applied after exposure and before the
    /// tone curve.
    pub tone: ToneAdjustments,
    /// Screen rectangle `[x0, y0, x1, y1]` outside which nothing is drawn
    /// (the letterbox shows): the crop of a cropped photo. A pixel is drawn
    /// when its centre is inside.
    pub clip: Option<[f64; 4]>,
    /// The 3D LUT look (#81), the last step after the sRGB encoding; `None`
    /// (or a strength of 0) composes exactly as without one.
    pub lut: Option<LookLut>,
    /// The Tone Curve (#248), on the display values after the LUT; `None`
    /// composes exactly as without one.
    pub curves: Option<ToneCurves>,
    /// Colour Grading (#267), on the display values after the Tone Curve;
    /// `None` composes exactly as without it.
    pub grading: Option<ColourGrading>,
    /// Lens ▸ Vignetting (in the stored frame, before exposure) and the
    /// post-crop vignette (on screen: after exposure, #197, or, painted,
    /// after the LUT), #189, and the falloff view; [`Vignettes::OFF`] composes exactly as without them.
    pub vignettes: Vignettes,
    /// The camera profile (#254), bound to the photo: on the scene before
    /// exposure and in the display step (`profile.wgsl`); `None` composes
    /// exactly as without one.
    pub profile: Option<ProfileStage>,
    /// The space the display values are encoded in: sRGB for the viewer,
    /// or Display P3 to keep the colours outside sRGB that P3 holds, as an
    /// export does (`render_core`). Process 19's soft gamut compression
    /// targets it. A film look's own output stays sRGB here.
    pub output: OutputSpace,
}

impl ComposeView {
    /// The clip rectangle, or an unbounded one.
    fn clip_rect(&self) -> [f64; 4] {
        self.clip.unwrap_or([-1e30, -1e30, 1e30, 1e30])
    }

    pub(crate) fn clips(&self, centre: (f64, f64)) -> bool {
        let [x0, y0, x1, y1] = self.clip_rect();
        centre.0 < x0 || centre.1 < y0 || centre.0 >= x1 || centre.1 >= y1
    }

    /// The inverse of an affine map; `None` when singular or warped.
    fn stored_to_screen(&self, stored: (f64, f64)) -> Option<(f64, f64)> {
        let [a, b, c, d, e, f] = self.screen_to_stored.affine()?;
        let determinant = a * d - b * c;
        if determinant.abs() < f64::EPSILON {
            return None;
        }
        let (x, y) = (stored.0 - e, stored.1 - f);
        Some(((d * x - b * y) / determinant, (a * y - c * x) / determinant))
    }

    fn screen_to_stored(&self, screen: (f64, f64)) -> (f64, f64) {
        self.screen_to_stored.apply_or_outside(screen)
    }

    /// The drawn screen rectangle: the clip within the frame.
    fn drawn_rect(&self) -> [f64; 4] {
        let [x0, y0, x1, y1] = self.clip_rect();
        [
            x0.max(0.0),
            y0.max(0.0),
            x1.min(f64::from(self.width)),
            y1.min(f64::from(self.height)),
        ]
    }

    /// Stored pixels per screen pixel: for a warp, the most anywhere on a
    /// grid over the drawn rectangle, so the densest part is supersampled
    /// enough.
    pub fn stored_per_screen(&self) -> f64 {
        if let Some([a, b, c, d, ..]) = self.screen_to_stored.affine() {
            return (a * d - b * c).abs().sqrt();
        }
        let [x0, y0, x1, y1] = self.drawn_rect();
        (0..=4)
            .flat_map(|j| (0..=4).map(move |i| (f64::from(i) / 4.0, f64::from(j) / 4.0)))
            .map(|(u, v)| {
                self.screen_to_stored
                    .scale_at((x0 + (x1 - x0) * u, y0 + (y1 - y0) * v))
            })
            .fold(0.0_f64, f64::max)
    }

    /// The grain (#265) for this view's pixels, each planned for its own
    /// footprint, the map's local scale at its centre: one number under an
    /// affine map, and through a warp each pixel's, so the grain at a
    /// stored point never depends on the rest of the view (a pan keeps it)
    /// and a 1:1 view of a warp shows the export's grain.
    pub fn grain_plans(&self) -> Option<GrainPlans> {
        self.vignettes.grain_plans(self.grain_footprint())
    }

    /// The grain's plan at the screen pixel centred on `centre`, as the
    /// shader plans it.
    pub fn grain_plan_at(&self, centre: (f64, f64)) -> Option<GrainPlan> {
        self.grain_plans()
            .map(|grain| grain.at(|| self.screen_to_stored.scale_at(centre)))
    }

    /// The footprint every pixel shares under an affine map; `None`
    /// through a warp, where each pixel has its own.
    pub fn grain_footprint(&self) -> Option<f64> {
        self.screen_to_stored
            .affine()
            .map(|_| self.screen_to_stored.scale_at((0.0, 0.0)))
    }

    /// The shader's frame map: the affine rows, then the warp's homography,
    /// radial terms and enable flag (see `tiled.wgsl`).
    fn frame_map(&self) -> [f32; 24] {
        let mut values = [0.0_f32; 24];
        match self.screen_to_stored {
            SourceMap::Affine([a, b, c, d, e, f]) => {
                values[..8].copy_from_slice(&[a, b, e, 0.0, c, d, f, 0.0].map(|v| v as f32));
            }
            SourceMap::Warp(warp) => {
                let [a, b, c, d, e, f] = warp.out();
                values[..8].copy_from_slice(&[a, b, e, 0.0, c, d, f, 0.0].map(|v| v as f32));
                let h = warp.homography();
                let [k1, k2, k3] = warp.radial();
                values[8..24].copy_from_slice(
                    &[
                        h[0],
                        h[1],
                        h[2],
                        warp.max_radius2(),
                        h[3],
                        h[4],
                        h[5],
                        0.0,
                        h[6],
                        h[7],
                        h[8],
                        1.0,
                        k1,
                        k2,
                        k3,
                        0.0,
                    ]
                    .map(|v| v as f32),
                );
            }
        }
        values
    }
}

/// Cells per side of [`WarpCells`].
const WARP_CELLS: u32 = 48;

/// A warped view's screen cut into cells, each with the stored rectangle
/// its corners map to (padded for the curve between them), so a draw's
/// scissor can cover just the cells that can reach its core. A cell with a
/// corner without a source can reach anything.
struct WarpCells {
    cells: Vec<([f64; 4], Option<[f64; 4]>)>,
}

impl WarpCells {
    fn new(view: &ComposeView) -> Option<Self> {
        if !view.screen_to_stored.is_warped() {
            return None;
        }
        let [x0, y0, x1, y1] = view.drawn_rect();
        if !(x1 > x0 && y1 > y0) {
            return Some(Self { cells: Vec::new() });
        }
        let n = WARP_CELLS as usize;
        let at = |i: usize, j: usize| {
            (
                x0 + (x1 - x0) * i as f64 / n as f64,
                y0 + (y1 - y0) * j as f64 / n as f64,
            )
        };
        let mapped: Vec<Option<(f64, f64)>> = (0..=n)
            .flat_map(|j| (0..=n).map(move |i| (i, j)))
            .map(|(i, j)| view.screen_to_stored.apply(at(i, j)))
            .collect();
        let mut cells = Vec::with_capacity(n * n);
        for j in 0..n {
            for i in 0..n {
                let (a, b) = (at(i, j), at(i + 1, j + 1));
                let screen = [a.0, a.1, b.0, b.1];
                let corners = [(i, j), (i + 1, j), (i, j + 1), (i + 1, j + 1)]
                    .map(|(x, y)| mapped[y * (n + 1) + x]);
                let stored = corners
                    .iter()
                    .try_fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |r, corner| {
                        corner.map(|(x, y)| [r[0].min(x), r[1].min(y), r[2].max(x), r[3].max(y)])
                    })
                    .map(|[sx0, sy0, sx1, sy1]| {
                        let pad = 0.25 * (sx1 - sx0).max(sy1 - sy0) + 2.0;
                        [sx0 - pad, sy0 - pad, sx1 + pad, sy1 + pad]
                    });
                cells.push((screen, stored));
            }
        }
        Some(Self { cells })
    }

    /// The screen bounds of the cells that can reach `stored` (a stored
    /// rectangle `[x0, y0, x1, y1]`).
    fn screen_bounds(&self, stored: [f64; 4]) -> Option<[f64; 4]> {
        let reaches = |cell: &[f64; 4]| {
            cell[0] < stored[2] && stored[0] < cell[2] && cell[1] < stored[3] && stored[1] < cell[3]
        };
        self.cells
            .iter()
            .filter(|(_, cell)| cell.as_ref().is_none_or(reaches))
            .map(|(screen, _)| *screen)
            .reduce(|a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            })
    }
}

/// Where one plane sits in the frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawPlacement {
    /// Level pixels per stored pixel.
    pub level_scale: f64,
    /// The stored point at level coordinate `(0, 0)`.
    pub level_origin: (f64, f64),
    /// The level coordinate of texel `(0, 0)`.
    pub texel_origin: (u32, u32),
    /// The level rectangle this draw owns, `[x0, y0, x1, y1]`.
    pub core: [f64; 4],
}

impl DrawPlacement {
    fn level_at(&self, stored: (f64, f64)) -> (f64, f64) {
        (
            (stored.0 - self.level_origin.0) * self.level_scale,
            (stored.1 - self.level_origin.1) * self.level_scale,
        )
    }

    fn samples(&self, view: &ComposeView) -> u32 {
        supersample_factor(view.stored_per_screen() * self.level_scale)
    }

    /// The screen pixels the core can cover, as a scissor rectangle.
    fn scissor(&self, view: &ComposeView, warp: Option<&WarpCells>) -> Option<[u32; 4]> {
        let [x0, y0, x1, y1] = self.core;
        let stored = |(x, y): (f64, f64)| {
            (
                x / self.level_scale + self.level_origin.0,
                y / self.level_scale + self.level_origin.1,
            )
        };
        let bounds = if let Some(cells) = warp {
            let (sx0, sy0) = stored((x0, y0));
            let (sx1, sy1) = stored((x1, y1));
            cells.screen_bounds([sx0, sy0, sx1, sy1])?
        } else {
            let corners = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)]
                .map(|corner| view.stored_to_screen(stored(corner)));
            let mut bounds = [
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ];
            for corner in corners {
                let (x, y) = corner?;
                bounds = [
                    bounds[0].min(x),
                    bounds[1].min(y),
                    bounds[2].max(x),
                    bounds[3].max(y),
                ];
            }
            bounds
        };
        let [cx0, cy0, cx1, cy1] = view.clip_rect();
        let left = (bounds[0].floor() - 1.0)
            .max(cx0.floor())
            .clamp(0.0, f64::from(view.width)) as u32;
        let top = (bounds[1].floor() - 1.0)
            .max(cy0.floor())
            .clamp(0.0, f64::from(view.height)) as u32;
        let right = (bounds[2].ceil() + 1.0)
            .min(cx1.ceil())
            .clamp(0.0, f64::from(view.width)) as u32;
        let bottom = (bounds[3].ceil() + 1.0)
            .min(cy1.ceil())
            .clamp(0.0, f64::from(view.height)) as u32;
        (right > left && bottom > top).then(|| [left, top, right - left, bottom - top])
    }
}

pub struct TileDraw<'a> {
    pub plane: &'a TilePlane,
    pub placement: DrawPlacement,
    /// A row-major 3×3 matrix applied to the plane's scene-linear RGB before
    /// the final pass, or `None` to draw it unchanged (bit-exact). The
    /// Develop view uses it to show a tile developed under an earlier white
    /// balance under the current one until the tile is redeveloped (#59).
    pub correction: Option<[f32; 9]>,
}

pub struct TiledCompositor {
    device: wgpu::Device,
    queue: wgpu::Queue,
    frame_layout: wgpu::BindGroupLayout,
    plane_layout: wgpu::BindGroupLayout,
    linear_layout: wgpu::BindGroupLayout,
    compose_pipeline: wgpu::RenderPipeline,
    linear_pipeline: wgpu::RenderPipeline,
    /// Detail ▸ Noise Reduction ▸ Luminance's single pass (#321).
    noise: wgpu::RenderPipeline,
    /// Lens ▸ Defringe's row and column passes (#173).
    defringe_rows: wgpu::RenderPipeline,
    defringe_columns: wgpu::RenderPipeline,
    /// The spatial stage's passes (#152).
    spatial: Arc<SpatialShaders>,
    clipping_pipeline: wgpu::RenderPipeline,
    /// `None` where the device cannot run the compute pass: no histogram.
    histogram: Option<HistogramPipeline>,
    /// Texture and Clarity (#128): the kernel and band uniforms.
    rich_parameter_layout: wgpu::BindGroupLayout,
    /// The row moments and bands, the Clarity base and its placement.
    rich_aux_layout: wgpu::BindGroupLayout,
    /// [`Self::rich_aux_layout`] and process 9's coarse moments (#152)
    /// and fine band (#184).
    presence_aux_layout: wgpu::BindGroupLayout,
    /// The same with local Texture and Clarity's masks (#198).
    rich_local_aux_layout: wgpu::BindGroupLayout,
    presence_local_aux_layout: wgpu::BindGroupLayout,
    /// Process 9's cell steps' storage targets (#184).
    cell_rows_store: wgpu::BindGroupLayout,
    cells_store: wgpu::BindGroupLayout,
    /// Bound by a run without Clarity, which never reads it.
    no_clarity_base: ClarityTexture,
    draw_stride: u64,
    maximum_texture_dimension_2d: u32,
    frames: TexturePool,
    scratch: Pool<ScratchKey, SpatialScratch>,
    /// The intermediates of the last [`PRESENCE_SCRATCH_HELD`] process 9
    /// runs (#184).
    held_presence_scratch: Mutex<VecDeque<Arc<SpatialScratch>>>,
    parameters: Mutex<BytesCache<wgpu::BindGroup>>,
    rich_parameters: Mutex<BytesCache<wgpu::BindGroup>>,
    placements: Mutex<BytesCache<wgpu::Buffer>>,
    /// Stage runs recorded since the last submit.
    pending: Mutex<Option<wgpu::CommandEncoder>>,
    /// How many runs `pending` holds.
    pending_runs: AtomicU32,
    submits: AtomicU64,
    readbacks: AtomicU64,
    readback_bytes: AtomicU64,
    histogram_readbacks: AtomicU64,
    /// The frame's clear colour around the photo, `0x00RRGGBB`.
    letterbox: AtomicU32,
    /// GPU timestamps around the spatial passes (`spatial_bench`, #152).
    pass_timer: PassTimer,
    /// Spot removal's passes (#131).
    spots: spots::SpotPipelines,
    /// Bound while a frame has no LUT (#81), which never reads it.
    no_lut: wgpu::TextureView,
    /// Bound while a frame or run has no brush mask (#198, step 5).
    no_brush: wgpu::TextureView,
    /// The brush masks' rasters on the GPU.
    brush_layers: Mutex<Option<BrushLayers>>,
    /// The LUT tables uploaded (#81), most recent last, by the address of
    /// their interned table (tables live for the process, so an address
    /// names one table).
    luts: Mutex<Vec<(usize, wgpu::TextureView)>>,
    /// Bound while a frame has no camera profile (#254).
    no_profile: wgpu::TextureView,
    /// The compose pass writing the film's input (#479).
    film_pipeline: wgpu::RenderPipeline,
    /// Bound while a frame has no film (#479).
    no_film: wgpu::TextureView,
    /// The last film render's timings (#479).
    film_stats: Mutex<Option<film::FilmStats>>,
    film_cache: Mutex<film::FilmCache>,
    /// The film's GPU path, made on first use (`None`: the device cannot).
    film_gpu: std::sync::OnceLock<Option<Mutex<film::FilmGpuPath>>>,
    interactive_film: std::sync::OnceLock<std::sync::Weak<Self>>,
    film_job: Mutex<Option<film::FilmJob>>,
    /// This compositor's number, unique in the process
    /// ([`crate::film::FilmGpuRequest::device_id`]).
    id: u64,
    /// The camera profiles' tables uploaded (#254), most recent last, by
    /// the address of their interned profile.
    profiles: Mutex<Vec<(usize, wgpu::TextureView)>>,
}

struct HistogramPipeline {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
}

/// Bytes of the histogram's counters: four channels of 256 `u32`s.
const HISTOGRAM_BYTES: u64 = 4 * HISTOGRAM_BINS as u64 * 4;
/// Bytes of the histogram pass's region uniform (`histogram.wgsl`).
const REGION_BYTES: usize = 128;
/// Frame pixels per side a histogram workgroup bins.
const HISTOGRAM_BLOCK: u32 = 64;

/// A histogram on its way back from the GPU (#144): 4 KiB of counters,
/// mapped without blocking. Poll with [`TiledCompositor::poll`] and
/// [`Self::try_take`], or wait with [`TiledCompositor::wait_histogram`].
pub struct PendingHistogram {
    buffer: wgpu::Buffer,
    mapped: Arc<std::sync::Mutex<Option<Result<(), wgpu::BufferAsyncError>>>>,
}

impl std::fmt::Debug for PendingHistogram {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PendingHistogram")
            .finish_non_exhaustive()
    }
}

impl PendingHistogram {
    /// The counts, once the GPU has finished and the buffer is mapped;
    /// `Some(None)` if mapping failed.
    pub fn try_take(&self) -> Option<Option<Histogram>> {
        let mapped = self.mapped.lock().ok()?.take()?;
        if mapped.is_err() {
            return Some(None);
        }
        let counts = self
            .buffer
            .slice(..)
            .get_mapped_range()
            .ok()
            .map(|view| Histogram::from_counts(bytemuck::cast_slice(&view)));
        self.buffer.unmap();
        Some(counts)
    }
}

/// What makes two spatial intermediates interchangeable.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ScratchKey {
    width: u32,
    height: u32,
    masked: bool,
    /// Texture or Clarity (#128): the moments target is the RGBA32F aux,
    /// except in process 9.
    rich: bool,
    /// Process 9's coarse cells across and down (#152), `[0, 0]` without:
    /// the RG32F row-of-cells and cells targets, and the R32F fine band
    /// beside the masked RG32F moments (#184).
    cells: [u32; 2],
}

impl PoolKey for ScratchKey {
    fn bytes(&self) -> u64 {
        let texel = if self.cells[0] > 0 {
            16 + 4 + if self.masked { 8 } else { 0 }
        } else if self.rich {
            16 + 16
        } else if self.masked {
            16 + 8
        } else {
            16
        };
        let [across, down] = self.cells.map(u64::from);
        u64::from(self.width) * u64::from(self.height) * texel
            + across * (u64::from(self.height) + down) * 8
    }
}

/// A photo's Clarity base on the GPU (#128), from
/// [`TiledCompositor::upload_clarity_base`]. Its placement on each plane is
/// passed with the run.
pub struct ClarityTexture {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
}

impl ClarityTexture {
    /// GPU bytes: two `f32` per cell.
    pub const fn bytes(&self) -> u64 {
        self.width as u64 * self.height as u64 * 8
    }
}

impl std::fmt::Debug for ClarityTexture {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ClarityTexture")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// A render target the spatial stage writes and then samples.
struct ScratchTarget {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    group: wgpu::BindGroup,
}

/// A [`ScratchTarget`] a compute step writes instead (#184): `store` binds
/// it for writing.
struct StoreTarget {
    target: ScratchTarget,
    store: wgpu::BindGroup,
}

/// One spatial run's intermediates: the rows, and the row moments of a
/// masked kernel (#127) or the moments and bands of a rich one (#128).
/// Process 9's moments are only a masked kernel's again, beside its fine
/// band (#184). Reusing them is safe on the GPU for the same reason as
/// reusing a frame: every pass that sampled them was recorded on the same
/// queue before the pass that overwrites them, and that pass clears or
/// writes every texel.
struct SpatialScratch {
    rows: ScratchTarget,
    moments: Option<ScratchTarget>,
    /// Process 9's fine band (#184).
    fine: Option<ScratchTarget>,
    /// Process 9's coarse moments (#152): per row of cells, then per cell.
    cell_rows: Option<StoreTarget>,
    cells: Option<StoreTarget>,
}

/// Uniform buffers (or their bind groups), keyed by their bytes, least
/// recently used out. The buffers are never written after creation: a
/// stage run recorded but not yet submitted still reads what it was
/// recorded with.
struct BytesCache<T> {
    entries: Vec<(Box<[u8]>, T, u64)>,
    clock: u64,
}

impl<T> Default for BytesCache<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            clock: 0,
        }
    }
}

impl<T: Clone> BytesCache<T> {
    fn get_or_insert(&mut self, bytes: &[u8], capacity: usize, create: impl FnOnce() -> T) -> T {
        self.clock += 1;
        let clock = self.clock;
        if let Some(entry) = self.entries.iter_mut().find(|entry| *entry.0 == *bytes) {
            entry.2 = clock;
            return entry.1.clone();
        }
        let value = create();
        if self.entries.len() >= capacity
            && let Some(oldest) = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| entry.2)
                .map(|(index, _)| index)
        {
            self.entries.swap_remove(oldest);
        }
        self.entries.push((bytes.into(), value.clone(), clock));
        value
    }
}

impl TiledCompositor {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> Result<Self, RenderError> {
        Self::with_frame_pool(device, queue, FRAME_POOL_BYTES)
    }

    /// Like [`Self::new`], with a frame pool of `frame_pool_bytes`.
    pub fn with_frame_pool(
        device: wgpu::Device,
        queue: wgpu::Queue,
        frame_pool_bytes: u64,
    ) -> Result<Self, RenderError> {
        let out_of_memory_scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        // Process 9's cell steps (#184) are compute dispatches.
        let uniform = |binding, dynamic| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT.union(wgpu::ShaderStages::COMPUTE),
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: dynamic,
                min_binding_size: None,
            },
            count: None,
        };
        let plane_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        // The brush masks' rasters (#198, step 5).
        let brush_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        };
        let frame_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tiled compose frame and draw parameters"),
            entries: &[
                uniform(0, false),
                uniform(1, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
                brush_entry(3),
                plane_entry(4),
                // The film's output (#479).
                plane_entry(5),
            ],
        });
        let linear_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("linear stage parameters"),
            entries: &[uniform(0, false)],
        });
        let plane_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("RGBA16F level plane"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT.union(wgpu::ShaderStages::COMPUTE),
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let pipeline = |label, source: &str, layout: &wgpu::BindGroupLayout, format| {
            render_pipeline(
                &device,
                label,
                source,
                "fragment_main",
                &[Some(layout), Some(&plane_layout)],
                &[format],
            )
        };
        let compose_source = concat!(
            include_str!("display.wgsl"),
            include_str!("mask.wgsl"),
            include_str!("profile.wgsl"),
            include_str!("tiled.wgsl")
        );
        let compose_pipeline = pipeline(
            "tiled develop compose",
            compose_source,
            &frame_layout,
            OUTPUT_FORMAT,
        );
        let film_pipeline = pipeline(
            "tiled develop compose before the film",
            compose_source,
            &frame_layout,
            FILM_INPUT_FORMAT,
        );
        let linear_pipeline = pipeline(
            "linear develop stage",
            include_str!("linear.wgsl"),
            &linear_layout,
            TILE_FORMAT,
        );
        let noise = render_pipeline(
            &device,
            "noise reduction",
            include_str!("noise.wgsl"),
            "noise_main",
            &[Some(&linear_layout), Some(&plane_layout)],
            &[TILE_FORMAT],
        );
        let defringe_rows = render_pipeline(
            &device,
            "defringe rows",
            include_str!("defringe.wgsl"),
            "rows_main",
            &[Some(&linear_layout), Some(&plane_layout)],
            &[SPATIAL_ROWS_FORMAT, SPATIAL_AUX_FORMAT],
        );
        let defringe_columns = render_pipeline(
            &device,
            "defringe columns",
            include_str!("defringe.wgsl"),
            "columns_main",
            &[
                Some(&linear_layout),
                Some(&plane_layout),
                Some(&plane_layout),
                Some(&plane_layout),
            ],
            &[TILE_FORMAT],
        );
        let clipping_pipeline = pipeline(
            "clipping overlay",
            include_str!("clipping.wgsl"),
            &linear_layout,
            OUTPUT_FORMAT,
        );
        // Texture and Clarity (#128): the rich passes' layouts.
        let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let rich_parameter_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("rich spatial stage parameters"),
                entries: &[uniform(0, false), uniform(1, false)],
            });
        let rich_aux_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rich spatial stage bands and Clarity base"),
            entries: &[texture_entry(0), texture_entry(1), uniform(2, false)],
        });
        let presence_aux_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("process 9 spatial stage bands, coarse moments and Clarity base"),
                entries: &[
                    texture_entry(0),
                    texture_entry(1),
                    uniform(2, false),
                    texture_entry(3),
                    texture_entry(4),
                ],
            });
        // Local Texture and Clarity (#198): the same, and the masks at
        // `local_detail`'s binding.
        let rich_local_aux_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("local rich spatial stage bands, Clarity base and masks"),
                entries: &[
                    texture_entry(0),
                    texture_entry(1),
                    uniform(2, false),
                    uniform(LOCAL_DETAIL_BINDING, false),
                    brush_entry(LOCAL_BRUSH_BINDING),
                ],
            });
        let presence_local_aux_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("local process 9 spatial stage bands, Clarity base and masks"),
                entries: &[
                    texture_entry(0),
                    texture_entry(1),
                    uniform(2, false),
                    texture_entry(3),
                    texture_entry(4),
                    uniform(LOCAL_DETAIL_BINDING, false),
                    brush_entry(LOCAL_BRUSH_BINDING),
                ],
            });
        // Process 9's cell steps' targets (#184), at `cell_rows_out`'s and
        // `cells_out`'s bindings.
        let cell_store = |label, binding| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: SPATIAL_MOMENTS_FORMAT,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                }],
            })
        };
        let cell_rows_store = cell_store("process 9 coarse moments by row target", 1);
        let cells_store = cell_store("process 9 coarse moments target", 5);
        let spatial = Arc::new(SpatialShaders::new(
            &device,
            SpatialLayouts {
                parameters: linear_layout.clone(),
                rich_parameters: rich_parameter_layout.clone(),
                plane: plane_layout.clone(),
                rich_aux: rich_aux_layout.clone(),
                presence_aux: presence_aux_layout.clone(),
                rich_local_aux: rich_local_aux_layout.clone(),
                presence_local_aux: presence_local_aux_layout.clone(),
                cell_rows_store: cell_rows_store.clone(),
                cells_store: cells_store.clone(),
            },
        ));
        let no_clarity_base = clarity_texture(&device, &queue, 1, 1, &[[0.0; 2]]);
        let no_lut = lut_texture(&device, &queue, 2, &[[0.0; 4]; 8]);
        let no_brush = brush_layers::placeholder(&device);
        let no_profile = profile_texture(&device, &queue, &[[0.0; 4]]);
        let no_film = profile_texture(&device, &queue, &[[0.0; 4]]);
        let limits = device.limits();
        let alignment = u64::from(limits.min_uniform_buffer_offset_alignment);
        let draw_stride = DRAW_BYTES.div_ceil(alignment) * alignment;
        let maximum_texture_dimension_2d = limits.max_texture_dimension_2d;
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| RenderError::Poll(error.to_string()))?;
        if let Some(error) = pollster::block_on(validation_scope.pop()) {
            return Err(RenderError::UnsupportedSourceFormat {
                format: TILE_FORMAT,
                required_usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::RENDER_ATTACHMENT,
                reason: error.to_string(),
            });
        }
        if let Some(error) = pollster::block_on(out_of_memory_scope.pop()) {
            return Err(RenderError::OutOfMemory(error.to_string()));
        }
        let histogram = Self::histogram_pipeline(&device);
        let spots = spots::SpotPipelines::new(&device, &linear_layout, &plane_layout);
        Ok(Self {
            device,
            queue,
            frame_layout,
            plane_layout,
            linear_layout,
            compose_pipeline,
            linear_pipeline,
            noise,
            defringe_rows,
            defringe_columns,
            spatial,
            clipping_pipeline,
            histogram,
            rich_parameter_layout,
            rich_aux_layout,
            presence_aux_layout,
            rich_local_aux_layout,
            presence_local_aux_layout,
            cell_rows_store,
            cells_store,
            no_clarity_base,
            draw_stride,
            maximum_texture_dimension_2d,
            frames: TexturePool::new(frame_pool_bytes),
            scratch: Pool::new(SPATIAL_SCRATCH_POOL_BYTES),
            held_presence_scratch: Mutex::new(VecDeque::new()),
            parameters: Mutex::new(BytesCache::default()),
            rich_parameters: Mutex::new(BytesCache::default()),
            placements: Mutex::new(BytesCache::default()),
            pending: Mutex::new(None),
            pending_runs: AtomicU32::new(0),
            submits: AtomicU64::new(0),
            readbacks: AtomicU64::new(0),
            readback_bytes: AtomicU64::new(0),
            histogram_readbacks: AtomicU64::new(0),
            letterbox: AtomicU32::new(u32::from_be_bytes([
                0,
                LETTERBOX[0],
                LETTERBOX[1],
                LETTERBOX[2],
            ])),
            pass_timer: PassTimer::new(),
            spots,
            no_lut,
            no_brush,
            brush_layers: Mutex::new(None),
            luts: Mutex::new(Vec::new()),
            no_profile,
            profiles: Mutex::new(Vec::new()),
            film_pipeline,
            no_film,
            film_stats: Mutex::new(None),
            film_cache: Mutex::new(film::FilmCache::default()),
            film_gpu: std::sync::OnceLock::new(),
            interactive_film: std::sync::OnceLock::new(),
            film_job: Mutex::new(None),
            id: {
                static NEXT: AtomicU64 = AtomicU64::new(1);
                NEXT.fetch_add(1, Ordering::Relaxed)
            },
        })
    }

    /// The view of `profile`'s tables on the GPU, uploaded on first use
    /// (#254).
    fn profile_view(&self, profile: &'static CameraProfile) -> wgpu::TextureView {
        let address = std::ptr::from_ref(profile) as usize;
        let mut profiles = self.profiles.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(index) = profiles.iter().position(|(known, _)| *known == address) {
            let entry = profiles.remove(index);
            let view = entry.1.clone();
            profiles.push(entry);
            return view;
        }
        let mut texels = profile.texels();
        if texels.is_empty() {
            texels.push([0.0; 4]);
        }
        let view = profile_texture(&self.device, &self.queue, &texels);
        if profiles.len() >= PROFILE_TEXTURES {
            profiles.remove(0);
        }
        profiles.push((address, view.clone()));
        view
    }

    /// The view of `table` on the GPU, uploaded on first use (#81).
    fn lut_view(&self, table: &'static Lut3d) -> wgpu::TextureView {
        let address = std::ptr::from_ref(table) as usize;
        let mut luts = self.luts.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(index) = luts.iter().position(|(known, _)| *known == address) {
            let entry = luts.remove(index);
            let view = entry.1.clone();
            luts.push(entry);
            return view;
        }
        let texels: Vec<[f32; 4]> = table
            .table()
            .iter()
            .map(|&[r, g, b]| [r, g, b, 1.0])
            .collect();
        let size = u32::try_from(table.size()).expect("LUT sizes are at most 65");
        let view = lut_texture(&self.device, &self.queue, size, &texels);
        if luts.len() >= LUT_TEXTURES {
            luts.remove(0);
        }
        luts.push((address, view.clone()));
        view
    }

    /// The view holding `keys`' rasters and each key's layer (#198, step
    /// 5), uploading those not on the GPU in the pending encoder; the
    /// placeholder without keys.
    fn brush_view(&self, keys: &[RasterKey]) -> (wgpu::TextureView, Vec<u32>) {
        if keys.is_empty() {
            return (self.no_brush.clone(), Vec::new());
        }
        let mut layers = self
            .brush_layers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut pending = self.pending();
        brush_layers::request(&self.device, self.encoder(&mut pending), &mut layers, keys)
    }

    /// The brush masks' rasters on the GPU (#198, step 5): bytes held and
    /// layers uploaded so far.
    pub fn brush_layer_stats(&self) -> (u64, u64) {
        self.brush_layers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map_or((0, 0), |layers| (layers.bytes(), layers.uploads()))
    }

    /// The same compositor never specialising a kernel's spatial passes
    /// (#152): every kernel runs the passes with their tap loops as
    /// written, which compute the same bits, slower. For the tests and the
    /// benchmark that compare the two.
    #[doc(hidden)]
    #[must_use]
    pub fn with_rolled_spatial_loops(self) -> Self {
        self.spatial.specialise.store(false, Ordering::Relaxed);
        self
    }

    /// Compiles `kernel`'s own spatial passes now, unless they are already
    /// (#152), and returns whether its runs use them. A kernel's first run
    /// otherwise starts their compile in the background and, like every
    /// run until it is done, runs the generic passes, which compute the
    /// same bits, slower. `kernel` is as run: without Clarity if it will
    /// have no base.
    pub fn prepare_spatial(&self, kernel: &SpatialKernel) -> bool {
        self.spatial.prepare(kernel)
    }

    /// Sets the colour composed frames show around the photo (the app's
    /// theme surround) and returns whether it changed; frames composed
    /// before keep the old one. Each channel is kept within 1..=254 so the
    /// clipping overlay, which marks code 0 and 255, never marks it. Photo
    /// pixels are not affected.
    pub fn set_letterbox(&self, rgb: [u8; 3]) -> bool {
        let [r, g, b] = rgb.map(|channel| channel.clamp(1, 254));
        let packed = u32::from_be_bytes([0, r, g, b]);
        self.letterbox.swap(packed, Ordering::Relaxed) != packed
    }

    /// The colour around the photo, RGBA.
    pub fn letterbox(&self) -> [u8; 4] {
        let [_, r, g, b] = self.letterbox.load(Ordering::Relaxed).to_be_bytes();
        [r, g, b, 255]
    }

    /// The histogram's compute pipeline, or `None` where the device
    /// cannot make it (a downlevel GL adapter without compute shaders).
    fn histogram_pipeline(device: &wgpu::Device) -> Option<HistogramPipeline> {
        // Downlevel adapters without compute shaders report no workgroups.
        let limits = device.limits();
        if limits.max_compute_invocations_per_workgroup < 256
            || limits.max_compute_workgroup_storage_size < HISTOGRAM_BYTES as u32
            || limits.max_storage_buffers_per_shader_stage == 0
        {
            return None;
        }
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("histogram"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(HISTOGRAM_BYTES),
                    },
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("histogram"),
            source: wgpu::ShaderSource::Wgsl(include_str!("histogram.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("histogram"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("histogram"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("histogram_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        if let Some(error) = pollster::block_on(scope.pop()) {
            eprintln!("viewport-renderer: no histogram on this device: {error}");
            return None;
        }
        Some(HistogramPipeline { layout, pipeline })
    }

    /// Whether [`Self::histogram`] can run on this device.
    pub const fn has_histogram(&self) -> bool {
        self.histogram.is_some()
    }

    /// Starts counting the display codes of `frame`, a frame composed for
    /// `view`, over the pixels that show the photo of a `developed`-sized
    /// frame (#144). Nothing waits: the counts come back through the
    /// returned [`PendingHistogram`]. `None` without a compute pipeline.
    pub fn histogram(
        &self,
        frame: &wgpu::Texture,
        view: &ComposeView,
        developed: (u32, u32),
    ) -> Option<PendingHistogram> {
        let histogram = self.histogram.as_ref()?;
        let map = view.frame_map();
        let mut region = [0.0_f32; REGION_BYTES / 4];
        region[..8].copy_from_slice(&map[..8]);
        region[8..12].copy_from_slice(&view.clip_rect().map(|value| value as f32));
        region[12..28].copy_from_slice(&map[8..]);
        region[28..32].copy_from_slice(&[
            developed.0 as f32,
            developed.1 as f32,
            frame.width() as f32,
            frame.height() as f32,
        ]);
        let uniform = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("histogram region"),
                contents: cast_slice(&region),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let counts = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("histogram counts"),
            size: HISTOGRAM_BYTES,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("histogram readback"),
            size: HISTOGRAM_BYTES,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let frame_view = frame.create_view(&wgpu::TextureViewDescriptor::default());
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("histogram"),
            layout: &histogram.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&frame_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: counts.as_entire_binding(),
                },
            ],
        });
        // Submitted with any stage runs still recorded (#138), before the
        // readback is mapped.
        let mut pending = self.pending();
        let encoder = self.encoder(&mut pending);
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("histogram"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&histogram.pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(
                frame.width().div_ceil(HISTOGRAM_BLOCK),
                frame.height().div_ceil(HISTOGRAM_BLOCK),
                1,
            );
        }
        encoder.copy_buffer_to_buffer(&counts, 0, &readback, 0, HISTOGRAM_BYTES);
        self.submit(&mut pending);
        drop(pending);
        self.histogram_readbacks.fetch_add(1, Ordering::Relaxed);
        let mapped = Arc::new(std::sync::Mutex::new(None));
        let done = Arc::clone(&mapped);
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                if let Ok(mut slot) = done.lock() {
                    *slot = Some(result);
                }
            });
        Some(PendingHistogram {
            buffer: readback,
            mapped,
        })
    }

    /// Lets finished GPU work report back (a histogram's mapping), without
    /// waiting.
    pub fn poll(&self) {
        let _ = self.device.poll(wgpu::PollType::Poll);
    }

    /// Waits for a histogram (tests and benchmarks; the app polls).
    pub fn wait_histogram(&self, pending: &PendingHistogram) -> Result<Histogram, RenderError> {
        loop {
            if let Some(histogram) = pending.try_take() {
                return histogram
                    .ok_or_else(|| RenderError::Poll("histogram mapping failed".into()));
            }
            self.device
                .poll(wgpu::PollType::wait_indefinitely())
                .map_err(|error| RenderError::Poll(error.to_string()))?;
        }
    }

    /// Histograms read back so far, 4 KiB each; frames are never read back
    /// for them (see [`Self::readbacks`]).
    pub fn histogram_readbacks(&self) -> u64 {
        self.histogram_readbacks.load(Ordering::Relaxed)
    }

    /// `frame` (composed by [`Self::compose`]) with the clipping overlay's
    /// `sides` marked (#144), as a new pooled frame of the same size; the
    /// photo's frame is left as it is, for the histogram. A viewport mode:
    /// nothing exported passes through here.
    pub fn clipping_overlay(
        &self,
        frame: &wgpu::Texture,
        sides: ClippingOverlay,
        readable: bool,
    ) -> Result<Arc<wgpu::Texture>, RenderError> {
        let parameters = self.parameters("clipping overlay sides", cast_slice(&sides.uniform()));
        let frame_view = frame.create_view(&wgpu::TextureViewDescriptor::default());
        let input = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("clipping overlay frame"),
            layout: &self.plane_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&frame_view),
            }],
        });
        let mut usage =
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        if readable {
            usage |= wgpu::TextureUsages::COPY_SRC;
        }
        let output = self.frames.acquire(
            &self.device,
            TextureKey {
                width: frame.width(),
                height: frame.height(),
                format: OUTPUT_FORMAT,
                usage,
            },
            "Develop viewport frame with the clipping overlay",
        )?;
        let target = output.create_view(&wgpu::TextureViewDescriptor::default());
        let mut pending = self.pending();
        {
            let mut pass = begin_pass(self.encoder(&mut pending), &target, wgpu::Color::BLACK);
            pass.set_pipeline(&self.clipping_pipeline);
            pass.set_bind_group(0, &parameters, &[]);
            pass.set_bind_group(1, &input, &[]);
            pass.draw(0..3, 0..1);
        }
        self.submit(&mut pending);
        Ok(output)
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    pub const fn maximum_texture_dimension_2d(&self) -> u32 {
        self.maximum_texture_dimension_2d
    }

    /// Whether a `width × height` frame or plane fits the device's texture
    /// limit (and is not empty).
    pub const fn fits(&self, width: u32, height: u32) -> bool {
        width > 0
            && height > 0
            && width <= self.maximum_texture_dimension_2d
            && height <= self.maximum_texture_dimension_2d
    }

    /// GPU → CPU readbacks so far, and their bytes. The app never reads
    /// back for display; only tests, benchmarks, snapshots and the CPU
    /// fallback do.
    pub fn readbacks(&self) -> (u64, u64) {
        (
            self.readbacks.load(Ordering::Relaxed),
            self.readback_bytes.load(Ordering::Relaxed),
        )
    }

    /// The frame texture pool.
    pub fn frame_pool(&self) -> TexturePoolStats {
        self.frames.stats()
    }

    /// The spatial stage's intermediate pool (#138); `textures` counts
    /// sets of intermediates.
    pub fn spatial_scratch_pool(&self) -> TexturePoolStats {
        self.scratch.stats()
    }

    /// Queue submits so far: one per compose, readback, histogram or
    /// clipping overlay, plus one per [`STAGE_RUNS_PER_SUBMIT`] stage runs
    /// recorded before it (#138).
    pub fn submits(&self) -> u64 {
        self.submits.load(Ordering::Relaxed)
    }

    /// Drops the pooled frames and spatial intermediates no one holds (for
    /// example when the Develop view closes).
    pub fn trim_frame_pool(&self) {
        self.frames.trim();
        self.held_presence_scratch
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.scratch.trim();
    }

    /// The encoder collecting stage runs until the next submit.
    fn pending(&self) -> MutexGuard<'_, Option<wgpu::CommandEncoder>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn encoder<'a>(
        &self,
        pending: &'a mut Option<wgpu::CommandEncoder>,
    ) -> &'a mut wgpu::CommandEncoder {
        pending.get_or_insert_with(|| {
            self.device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("develop stages and compose"),
                })
        })
    }

    /// Counts a stage run recorded into `pending`, submitting the batch once
    /// it holds [`STAGE_RUNS_PER_SUBMIT`].
    fn recorded_run(&self, pending: &mut Option<wgpu::CommandEncoder>) {
        if self.pending_runs.fetch_add(1, Ordering::Relaxed) + 1 >= STAGE_RUNS_PER_SUBMIT {
            self.submit(pending);
        }
    }

    /// Submits what `pending` holds, if anything.
    fn submit(&self, pending: &mut Option<wgpu::CommandEncoder>) -> Option<wgpu::SubmissionIndex> {
        self.pending_runs.store(0, Ordering::Relaxed);
        pending.take().map(|encoder| {
            let submission = self.queue.submit([encoder.finish()]);
            self.submits.fetch_add(1, Ordering::Relaxed);
            submission
        })
    }

    /// A bind group of the one-uniform stage layout holding `bytes`.
    fn parameters(&self, label: &str, bytes: &[u8]) -> wgpu::BindGroup {
        self.parameters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert(bytes, PARAMETER_CACHE_ENTRIES, || {
                let buffer = self.uniform_buffer(label, bytes);
                self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some(label),
                    layout: &self.linear_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buffer.as_entire_binding(),
                    }],
                })
            })
    }

    /// A bind group of the rich spatial layout (#128) holding the kernel's
    /// two uniforms.
    fn rich_parameters(&self, kernel: &[u8], bands: &[u8]) -> wgpu::BindGroup {
        let key = [kernel, bands].concat();
        self.rich_parameters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert(&key, PARAMETER_CACHE_ENTRIES, || {
                let label = "rich spatial stage kernel";
                let (kernel, bands) = (
                    self.uniform_buffer(label, kernel),
                    self.uniform_buffer(label, bands),
                );
                self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some(label),
                    layout: &self.rich_parameter_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: kernel.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: bands.as_entire_binding(),
                        },
                    ],
                })
            })
    }

    fn uniform_buffer(&self, label: &str, bytes: &[u8]) -> wgpu::Buffer {
        self.device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytes,
                usage: wgpu::BufferUsages::UNIFORM,
            })
    }

    fn scratch_target(
        &self,
        label: &str,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> ScratchTarget {
        self.scratch_target_with(
            label,
            format,
            width,
            height,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        )
    }

    /// A process 9 cell step's target (#184), bound for writing through
    /// `store`, one of the cell steps' layouts, at `binding`.
    fn store_target(
        &self,
        label: &str,
        width: u32,
        height: u32,
        store: &wgpu::BindGroupLayout,
        binding: u32,
    ) -> StoreTarget {
        let target = self.scratch_target_with(
            label,
            SPATIAL_MOMENTS_FORMAT,
            width,
            height,
            wgpu::TextureUsages::STORAGE_BINDING,
        );
        let store = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: store,
            entries: &[wgpu::BindGroupEntry {
                binding,
                resource: wgpu::BindingResource::TextureView(&target.view),
            }],
        });
        StoreTarget { target, store }
    }

    fn scratch_target_with(
        &self,
        label: &str,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        written: wgpu::TextureUsages,
    ) -> ScratchTarget {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | written,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &self.plane_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });
        ScratchTarget {
            _texture: texture,
            view,
            group,
        }
    }

    fn spatial_scratch(&self, key: ScratchKey) -> Arc<SpatialScratch> {
        let create = || {
            Ok::<_, Infallible>(SpatialScratch {
                rows: self.scratch_target(
                    "spatial stage rows",
                    SPATIAL_ROWS_FORMAT,
                    key.width,
                    key.height,
                ),
                // Only a masked kernel writes and reads the row moments
                // (#127); a rich one (#128) writes them with its bands,
                // except in process 9 (#184).
                moments: if key.rich && key.cells[0] == 0 {
                    Some(self.scratch_target(
                        "rich spatial stage bands",
                        SPATIAL_AUX_FORMAT,
                        key.width,
                        key.height,
                    ))
                } else {
                    key.masked.then(|| {
                        self.scratch_target(
                            "spatial stage moments",
                            SPATIAL_MOMENTS_FORMAT,
                            key.width,
                            key.height,
                        )
                    })
                },
                fine: (key.cells[0] > 0).then(|| {
                    self.scratch_target(
                        "spatial stage fine band",
                        SPATIAL_FINE_FORMAT,
                        key.width,
                        key.height,
                    )
                }),
                cell_rows: (key.cells[0] > 0).then(|| {
                    self.store_target(
                        "spatial stage coarse moments by row",
                        key.cells[0],
                        key.height,
                        &self.cell_rows_store,
                        1,
                    )
                }),
                cells: (key.cells[0] > 0).then(|| {
                    self.store_target(
                        "spatial stage coarse moments",
                        key.cells[0],
                        key.cells[1],
                        &self.cells_store,
                        5,
                    )
                }),
            })
        };
        let Ok(scratch) = self.scratch.acquire(key, create);
        scratch
    }

    fn validate(&self, width: u32, height: u32) -> Result<(), RenderError> {
        let dimensions =
            image_domain::Dimensions::new(width, height).map_err(RenderError::Domain)?;
        if width > self.maximum_texture_dimension_2d || height > self.maximum_texture_dimension_2d {
            return Err(RenderError::DimensionsExceedDevice {
                dimensions,
                maximum: self.maximum_texture_dimension_2d,
            });
        }
        Ok(())
    }

    fn plane_from(&self, texture: wgpu::Texture, width: u32, height: u32) -> TilePlane {
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("RGBA16F level plane"),
            layout: &self.plane_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });
        TilePlane {
            id: {
                static NEXT_PLANE: AtomicU64 = AtomicU64::new(1);
                NEXT_PLANE.fetch_add(1, Ordering::Relaxed)
            },
            texture,
            bind_group,
            width,
            height,
        }
    }

    fn create_plane_texture(&self, width: u32, height: u32, render: bool) -> wgpu::Texture {
        let mut usage = wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC;
        if render {
            usage |= wgpu::TextureUsages::RENDER_ATTACHMENT;
        }
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("RGBA16F develop plane"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: TILE_FORMAT,
            usage,
            view_formats: &[],
        })
    }

    /// Uploads a packed RGBA16F plane (see [`pack_rgba16f`]). Safe to call
    /// from worker threads.
    pub fn upload_plane(
        &self,
        width: u32,
        height: u32,
        rgba16f: &[u16],
    ) -> Result<TilePlane, RenderError> {
        self.validate(width, height)?;
        let expected = width as usize * height as usize * 4;
        if rgba16f.len() != expected {
            return Err(RenderError::Allocation {
                bytes: rgba16f.len() * 2,
            });
        }
        let out_of_memory_scope = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let texture = self.create_plane_texture(width, height, false);
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            cast_slice(rgba16f),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * TILE_BYTES_PER_PIXEL as u32),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        if let Some(error) = pollster::block_on(out_of_memory_scope.pop()) {
            return Err(RenderError::OutOfMemory(error.to_string()));
        }
        Ok(self.plane_from(texture, width, height))
    }

    /// Runs the linear stage (`rgb' = M · rgb`, row-major) into a new plane.
    /// The run is recorded and submitted with the next compose, readback or
    /// [`Self::wait_idle`], or with its batch ([`STAGE_RUNS_PER_SUBMIT`]).
    pub fn apply_linear(&self, input: &TilePlane, matrix: [f32; 9]) -> TilePlane {
        let mut rows = [0_f32; 12];
        for row in 0..3 {
            rows[row * 4..row * 4 + 3].copy_from_slice(&matrix[row * 3..row * 3 + 3]);
        }
        let parameters = self.parameters("linear stage matrix", cast_slice(&rows));
        let texture = self.create_plane_texture(input.width, input.height, true);
        let target = texture.create_view(&wgpu::TextureViewDescriptor::default());
        {
            let mut pending = self.pending();
            {
                let mut pass = begin_pass(self.encoder(&mut pending), &target, wgpu::Color::BLACK);
                pass.set_pipeline(&self.linear_pipeline);
                pass.set_bind_group(0, &parameters, &[]);
                pass.set_bind_group(1, &input.bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
            self.recorded_run(&mut pending);
        }
        self.plane_from(texture, input.width, input.height)
    }

    /// Runs the spatial stage (`kernel`, already resampled to the plane's
    /// level) into a new plane. A tile's halo must cover the kernel's reach
    /// beyond every texel that is drawn: texels within
    /// [`SpatialKernel::reach`] of a plane edge see only the plane. The run
    /// is recorded and submitted with the next compose, readback or
    /// [`Self::wait_idle`], or with its batch ([`STAGE_RUNS_PER_SUBMIT`]);
    /// its intermediates come from a pool and its parameters from a cache
    /// (#138).
    pub fn apply_spatial(&self, input: &TilePlane, kernel: &SpatialKernel) -> TilePlane {
        self.apply_spatial_with(input, kernel, None)
    }

    /// Uploads a photo's Clarity base (#128) for
    /// [`Self::apply_spatial_with`].
    pub fn upload_clarity_base(&self, base: &ClarityBase) -> ClarityTexture {
        let (width, height) = base.dimensions();
        clarity_texture(&self.device, &self.queue, width, height, base.texels())
    }

    /// [`Self::apply_spatial`], reading Clarity's base through `clarity`
    /// (#128): the photo's uploaded base and where this plane's pixels fall
    /// on it. Without one, Clarity is skipped, as by
    /// [`SpatialKernel::apply_with`]. A kernel without Texture or Clarity
    /// runs exactly [`Self::apply_spatial`]'s passes.
    pub fn apply_spatial_with(
        &self,
        input: &TilePlane,
        kernel: &SpatialKernel,
        clarity: Option<(&ClarityTexture, ClarityPlacement)>,
    ) -> TilePlane {
        self.apply_spatial_local(input, kernel, clarity, None)
    }

    /// [`Self::apply_spatial_with`] under local Texture and Clarity
    /// `local` (#198), as [`SpatialKernel::apply_local`]: the local passes
    /// read each pixel's amounts from its masks. Without `local`, the
    /// kernel's local terms are dropped, which renders the same.
    pub fn apply_spatial_local(
        &self,
        input: &TilePlane,
        kernel: &SpatialKernel,
        clarity: Option<(&ClarityTexture, ClarityPlacement)>,
        local: Option<&LocalDetail<'_>>,
    ) -> TilePlane {
        // Detail ▸ Noise Reduction ▸ Luminance (#321) runs first, then Lens
        // ▸ Defringe (#173), each into its own plane; off, the stage runs
        // exactly the passes it had before them. The noise mask is the
        // first pre-pass's alone.
        if kernel.preview == SpatialPreview::Noise {
            return self.apply_noise(input, &kernel.noise.with_preview(true));
        }
        let denoised;
        let input = if kernel.noise.is_active() {
            denoised = self.apply_noise(input, &kernel.noise);
            &denoised
        } else {
            input
        };
        let defringed;
        let input = if kernel.defringe.is_active() {
            defringed = self.apply_defringe(input, &kernel.defringe);
            &defringed
        } else {
            input
        };
        let mut kernel = *kernel;
        if local.is_none() {
            kernel.local = LocalTerms::NONE;
        }
        let clarity = clarity.filter(|_| kernel.has_clarity());
        if clarity.is_none() {
            kernel = kernel.without_clarity();
        }
        let local = local.filter(|_| kernel.is_local());
        if kernel.has_moments() {
            return self.apply_presence_spatial(input, &kernel, clarity, local);
        }
        if kernel.is_rich() {
            return self.apply_rich_spatial(input, &kernel, clarity, local);
        }
        let parameters = self.parameters("spatial stage kernel", cast_slice(&kernel.uniform()));
        let passes = self.spatial.passes(&kernel);
        let scratch = self.spatial_scratch(ScratchKey {
            width: input.width,
            height: input.height,
            masked: kernel.is_masked(),
            rich: false,
            cells: [0, 0],
        });
        let texture = self.create_plane_texture(input.width, input.height, true);
        let target = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut pending = self.pending();
        let encoder = self.encoder(&mut pending);
        {
            let attachment = |view| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })
            };
            let stamp = self.pass_timer.stamp(if scratch.moments.is_some() {
                "masked rows"
            } else {
                "rows"
            });
            let mut pass = match &scratch.moments {
                None => begin_timed_pass(
                    encoder,
                    &scratch.rows.view,
                    wgpu::Color::BLACK,
                    stamp.as_ref(),
                ),
                Some(moments) => encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("masked spatial stage rows"),
                    color_attachments: &[attachment(&scratch.rows.view), attachment(&moments.view)],
                    depth_stencil_attachment: None,
                    timestamp_writes: stamp.as_ref().map(PassStamp::render),
                    occlusion_query_set: None,
                    multiview_mask: None,
                }),
            };
            pass.set_pipeline(&passes.rows);
            pass.set_bind_group(0, &parameters, &[]);
            pass.set_bind_group(1, &input.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        {
            let stamp = self.pass_timer.stamp(if scratch.moments.is_some() {
                "masked columns"
            } else {
                "columns"
            });
            let mut pass = begin_timed_pass(encoder, &target, wgpu::Color::BLACK, stamp.as_ref());
            pass.set_bind_group(0, &parameters, &[]);
            pass.set_bind_group(1, &input.bind_group, &[]);
            pass.set_bind_group(2, &scratch.rows.group, &[]);
            pass.set_pipeline(&passes.columns);
            if let Some(moments) = &scratch.moments {
                pass.set_bind_group(3, &moments.group, &[]);
            }
            pass.draw(0..3, 0..1);
        }
        self.recorded_run(&mut pending);
        drop(pending);
        self.plane_from(texture, input.width, input.height)
    }

    /// Detail ▸ Noise Reduction ▸ Luminance (#321), the spatial stage's
    /// first pre-pass (`noise.wgsl`): one pass into a new plane.
    /// [`Self::apply_spatial_with`] runs it for a kernel whose noise
    /// reduction is active; the halo must also cover its reach. An inactive
    /// kernel with the preview on draws black (nothing is smoothed).
    pub fn apply_noise(&self, input: &TilePlane, kernel: &NoiseReductionKernel) -> TilePlane {
        let parameters = self.parameters("noise reduction kernel", cast_slice(&kernel.uniform()));
        let texture = self.create_plane_texture(input.width, input.height, true);
        let target = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut pending = self.pending();
        let encoder = self.encoder(&mut pending);
        {
            let stamp = self.pass_timer.stamp("noise reduction");
            let mut pass = begin_timed_pass(encoder, &target, wgpu::Color::BLACK, stamp.as_ref());
            if kernel.is_active() {
                pass.set_pipeline(&self.noise);
                pass.set_bind_group(0, &parameters, &[]);
                pass.set_bind_group(1, &input.bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        self.recorded_run(&mut pending);
        drop(pending);
        self.plane_from(texture, input.width, input.height)
    }

    /// Lens ▸ Defringe (#173), the spatial stage's pre-pass
    /// (`defringe.wgsl`): its rows into two RGBA32F intermediates, then its
    /// columns into a new plane. [`Self::apply_spatial_with`] runs it for a
    /// kernel whose defringe is active; the halo must also cover its reach.
    pub fn apply_defringe(&self, input: &TilePlane, kernel: &DefringeKernel) -> TilePlane {
        let parameters = self.parameters("defringe kernel", cast_slice(&kernel.uniform()));
        // The rich stage's intermediates have the two RGBA32F targets.
        let scratch = self.spatial_scratch(ScratchKey {
            width: input.width,
            height: input.height,
            masked: false,
            rich: true,
            cells: [0, 0],
        });
        let sums = scratch
            .moments
            .as_ref()
            .expect("the rich intermediates have an aux target");
        let texture = self.create_plane_texture(input.width, input.height, true);
        let target = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut pending = self.pending();
        let encoder = self.encoder(&mut pending);
        {
            let attachment = |view| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })
            };
            let stamp = self.pass_timer.stamp("defringe rows");
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("defringe rows"),
                color_attachments: &[attachment(&scratch.rows.view), attachment(&sums.view)],
                depth_stencil_attachment: None,
                timestamp_writes: stamp.as_ref().map(PassStamp::render),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.defringe_rows);
            pass.set_bind_group(0, &parameters, &[]);
            pass.set_bind_group(1, &input.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        {
            let stamp = self.pass_timer.stamp("defringe columns");
            let mut pass = begin_timed_pass(encoder, &target, wgpu::Color::BLACK, stamp.as_ref());
            pass.set_pipeline(&self.defringe_columns);
            pass.set_bind_group(0, &parameters, &[]);
            pass.set_bind_group(1, &input.bind_group, &[]);
            pass.set_bind_group(2, &scratch.rows.group, &[]);
            pass.set_bind_group(3, &sums.group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.recorded_run(&mut pending);
        drop(pending);
        self.plane_from(texture, input.width, input.height)
    }

    /// The rich passes (#128): `spatial_rich.wgsl`'s rows into the rows and
    /// aux targets, then its columns, reading the aux, the Clarity base and
    /// its placement.
    fn apply_rich_spatial(
        &self,
        input: &TilePlane,
        kernel: &SpatialKernel,
        clarity: Option<(&ClarityTexture, ClarityPlacement)>,
        local: Option<&LocalDetail<'_>>,
    ) -> TilePlane {
        let parameters = self.rich_parameters(
            cast_slice(&kernel.uniform()),
            cast_slice(&kernel.rich_uniform()),
        );
        let passes = self.spatial.passes(kernel);
        let scratch = self.spatial_scratch(ScratchKey {
            width: input.width,
            height: input.height,
            masked: kernel.is_masked(),
            rich: true,
            cells: [0, 0],
        });
        let aux = scratch.moments.as_ref().expect("a rich run has bands");
        let (base, placement) = self.clarity_inputs(clarity);
        let local = local.map(|local| self.local_detail_buffer(local, kernel));
        let mut entries = vec![
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&aux.view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&base.view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: placement.as_entire_binding(),
            },
        ];
        if let Some((local, brushes)) = &local {
            entries.push(wgpu::BindGroupEntry {
                binding: LOCAL_DETAIL_BINDING,
                resource: local.as_entire_binding(),
            });
            entries.push(wgpu::BindGroupEntry {
                binding: LOCAL_BRUSH_BINDING,
                resource: wgpu::BindingResource::TextureView(brushes),
            });
        }
        let bands = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rich spatial stage bands and Clarity base"),
            layout: if local.is_some() {
                &self.rich_local_aux_layout
            } else {
                &self.rich_aux_layout
            },
            entries: &entries,
        });
        let texture = self.create_plane_texture(input.width, input.height, true);
        let target = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut pending = self.pending();
        let encoder = self.encoder(&mut pending);
        {
            let attachment = |view| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })
            };
            let stamp = self.pass_timer.stamp("rich rows");
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rich spatial stage rows"),
                color_attachments: &[attachment(&scratch.rows.view), attachment(&aux.view)],
                depth_stencil_attachment: None,
                timestamp_writes: stamp.as_ref().map(PassStamp::render),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&passes.rows);
            pass.set_bind_group(0, &parameters, &[]);
            pass.set_bind_group(1, &input.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        {
            let stamp = self.pass_timer.stamp("rich columns");
            let mut pass = begin_timed_pass(encoder, &target, wgpu::Color::BLACK, stamp.as_ref());
            pass.set_pipeline(&passes.columns);
            pass.set_bind_group(0, &parameters, &[]);
            pass.set_bind_group(1, &input.bind_group, &[]);
            pass.set_bind_group(2, &scratch.rows.group, &[]);
            pass.set_bind_group(3, &bands, &[]);
            pass.draw(0..3, 0..1);
        }
        self.recorded_run(&mut pending);
        drop(pending);
        self.plane_from(texture, input.width, input.height)
    }

    /// The local masks' uniform for `kernel` (`spatial_local.wgsl`'s
    /// `local_detail`).
    fn local_detail_buffer(
        &self,
        local: &LocalDetail<'_>,
        kernel: &SpatialKernel,
    ) -> (wgpu::Buffer, wgpu::TextureView) {
        let mut values = local.uniform(kernel);
        let brushes = local.brushes();
        let keys: Vec<RasterKey> = brushes.iter().map(|(_, key)| *key).collect();
        let (view, layers) = self.brush_view(&keys);
        for ((at, _), layer) in brushes.iter().zip(layers) {
            values[*at] = layer as f32;
        }
        (
            self.uniform_buffer("local Texture and Clarity masks", cast_slice(&values)),
            view,
        )
    }

    /// Clarity's base and the placement buffer for `clarity`, or the
    /// stand-in base when Clarity is skipped.
    fn clarity_inputs<'base>(
        &'base self,
        clarity: Option<(&'base ClarityTexture, ClarityPlacement)>,
    ) -> (&'base ClarityTexture, wgpu::Buffer) {
        let (base, placement) = match clarity {
            Some((base, placement)) => (base, placement.uniform()),
            None => (&self.no_clarity_base, [0.0; ClarityPlacement::UNIFORM_LEN]),
        };
        let placement: &[u8] = cast_slice(&placement);
        let placement = self
            .placements
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert(placement, PLACEMENT_CACHE_ENTRIES, || {
                self.uniform_buffer("Clarity placement", placement)
            });
        (base, placement)
    }

    /// Process 9's passes (#172, #184): `spatial_presence.wgsl`'s rows
    /// into the rows, the fine band and, masked, the moments; one compute
    /// pass with both coarse moment steps (#152) on the cells; then its
    /// columns. The intermediates of the last few runs are held so that
    /// consecutive tiles of a tick write distinct ones and the GPU need not
    /// finish one tile's columns before the next tile's rows.
    fn apply_presence_spatial(
        &self,
        input: &TilePlane,
        kernel: &SpatialKernel,
        clarity: Option<(&ClarityTexture, ClarityPlacement)>,
        local: Option<&LocalDetail<'_>>,
    ) -> TilePlane {
        let parameters = self.rich_parameters(
            cast_slice(&kernel.uniform()),
            cast_slice(&kernel.rich_uniform()),
        );
        let passes = self.spatial.passes(kernel);
        let steps = passes.presence.as_ref().expect("process 9 has its steps");
        let (across, down) = kernel.cells(input.width, input.height);
        let scratch = self.spatial_scratch(ScratchKey {
            width: input.width,
            height: input.height,
            masked: kernel.is_masked(),
            rich: true,
            cells: [across, down],
        });
        {
            let mut held = self
                .held_presence_scratch
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            held.push_back(Arc::clone(&scratch));
            if held.len() > PRESENCE_SCRATCH_HELD {
                held.pop_front();
            }
        }
        let fine = scratch.fine.as_ref().expect("process 9 has a fine band");
        let cell_rows = scratch.cell_rows.as_ref().expect("process 9 has cells");
        let cells = scratch.cells.as_ref().expect("process 9 has cells");
        let (base, placement) = self.clarity_inputs(clarity);
        // Unmasked, the columns never read the moments; the fine band
        // stands in for them.
        let moments = scratch.moments.as_ref().unwrap_or(fine);
        let view = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        let local = local.map(|local| self.local_detail_buffer(local, kernel));
        let mut entries = vec![
            view(0, &moments.view),
            view(1, &base.view),
            wgpu::BindGroupEntry {
                binding: 2,
                resource: placement.as_entire_binding(),
            },
            view(3, &cells.target.view),
            view(4, &fine.view),
        ];
        if let Some((local, brushes)) = &local {
            entries.push(wgpu::BindGroupEntry {
                binding: LOCAL_DETAIL_BINDING,
                resource: local.as_entire_binding(),
            });
            entries.push(wgpu::BindGroupEntry {
                binding: LOCAL_BRUSH_BINDING,
                resource: wgpu::BindingResource::TextureView(brushes),
            });
        }
        let bands = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("process 9 spatial stage bands and Clarity base"),
            layout: if local.is_some() {
                &self.presence_local_aux_layout
            } else {
                &self.presence_aux_layout
            },
            entries: &entries,
        });
        let texture = self.create_plane_texture(input.width, input.height, true);
        let target = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut pending = self.pending();
        let encoder = self.encoder(&mut pending);
        {
            let attachment = |view| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })
            };
            let mut attachments = vec![attachment(&scratch.rows.view), attachment(&fine.view)];
            let rows = match &scratch.moments {
                Some(moments) => {
                    attachments.push(attachment(&moments.view));
                    &steps.masked_rows
                }
                None => &passes.rows,
            };
            let stamp = self.pass_timer.stamp("process 9 rows");
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("process 9 spatial stage rows"),
                color_attachments: &attachments,
                depth_stencil_attachment: None,
                timestamp_writes: stamp.as_ref().map(PassStamp::render),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(rows);
            pass.set_bind_group(0, &parameters, &[]);
            pass.set_bind_group(1, &input.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        {
            let stamp = self.pass_timer.stamp("process 9 cells");
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("process 9 coarse moments"),
                timestamp_writes: stamp.as_ref().map(PassStamp::compute),
            });
            pass.set_bind_group(0, &parameters, &[]);
            pass.set_bind_group(1, &input.bind_group, &[]);
            pass.set_pipeline(&steps.cell_rows);
            pass.set_bind_group(2, &cell_rows.store, &[]);
            pass.dispatch_workgroups(across.div_ceil(PRESENCE_CELL_RUN), input.height, 1);
            pass.set_pipeline(&steps.cell_columns);
            pass.set_bind_group(2, &cell_rows.target.group, &[]);
            pass.set_bind_group(3, &cells.store, &[]);
            pass.dispatch_workgroups(across, down.div_ceil(PRESENCE_CELL_RUN), 1);
        }
        {
            let stamp = self.pass_timer.stamp("process 9 columns");
            let mut pass = begin_timed_pass(encoder, &target, wgpu::Color::BLACK, stamp.as_ref());
            pass.set_pipeline(&passes.columns);
            pass.set_bind_group(0, &parameters, &[]);
            pass.set_bind_group(1, &input.bind_group, &[]);
            pass.set_bind_group(2, &scratch.rows.group, &[]);
            pass.set_bind_group(3, &bands, &[]);
            pass.draw(0..3, 0..1);
        }
        self.recorded_run(&mut pending);
        drop(pending);
        self.plane_from(texture, input.width, input.height)
    }

    /// Composes `draws` (coarse first) into an RGBA8 frame from the pool.
    /// Nothing else writes the frame while the caller holds it: keep it
    /// while it is on screen, and drop it once it is replaced so the pool
    /// can reuse it.
    pub fn compose(
        &self,
        view: &ComposeView,
        draws: &[TileDraw<'_>],
    ) -> Result<Arc<wgpu::Texture>, RenderError> {
        self.compose_with_usage(view, draws, false)
    }

    /// Like [`Self::compose`], but the result can be read back with
    /// [`Self::read_rgba8`] (tests, benchmarks and snapshot evidence).
    pub fn compose_readable(
        &self,
        view: &ComposeView,
        draws: &[TileDraw<'_>],
    ) -> Result<Arc<wgpu::Texture>, RenderError> {
        self.compose_with_usage(view, draws, true)
    }

    fn compose_with_usage(
        &self,
        view: &ComposeView,
        draws: &[TileDraw<'_>],
        readable: bool,
    ) -> Result<Arc<wgpu::Texture>, RenderError> {
        self.compose_with_film(view, draws, readable, film::FilmCachePolicy::default())
    }

    /// Composes a view whose film cache is shared with other visible panes.
    pub fn compose_with_film(
        &self,
        view: &ComposeView,
        draws: &[TileDraw<'_>],
        readable: bool,
        policy: FilmCachePolicy,
    ) -> Result<Arc<wgpu::Texture>, RenderError> {
        if let Some((geometry, renderer)) = film::film_view(view) {
            return self.compose_film(view, draws, readable, &geometry, renderer, policy);
        }
        self.clear_film_cache(policy.scope);
        self.compose_pass(view, draws, readable, None)
    }

    /// One compose pass: the whole final pass, or (#479) the part before
    /// the film into a film input, or the part after it.
    fn compose_pass(
        &self,
        view: &ComposeView,
        draws: &[TileDraw<'_>],
        readable: bool,
        film: Option<film::FilmPass<'_>>,
    ) -> Result<Arc<wgpu::Texture>, RenderError> {
        self.validate(view.width, view.height)?;
        let map = view.frame_map();
        let mut frame = [0.0_f32; FRAME_BYTES as usize / 4];
        frame[..8].copy_from_slice(&map[..8]);
        let p3 = f32::from(u8::from(view.output == OutputSpace::DisplayP3));
        frame[8..12].copy_from_slice(&[view.exposure_scale, p3, 0.0, 0.0]);
        frame[12..20].copy_from_slice(&view.tone_curve.map_or([0.0; 8], ToneCurve::uniform));
        frame[20..24].copy_from_slice(&view.clip_rect().map(|value| value as f32));
        frame[24..32].copy_from_slice(&view.tone.uniform());
        frame[32..48].copy_from_slice(&map[8..]);
        frame[48..60].copy_from_slice(&view.tone.black_white.uniform());
        let lut = view.lut.filter(LookLut::is_active);
        if let Some(lut) = lut {
            frame[60..72].copy_from_slice(&lut.uniform(view.tone_curve));
        }
        frame[72..100].copy_from_slice(&view.vignettes.uniform());
        frame[100..OVERLAY_AT].copy_from_slice(&view.vignettes.masks.uniform(&view.tone));
        if let Some(overlay) = view.vignettes.overlay {
            frame[OVERLAY_AT..COLOUR_AT].copy_from_slice(&overlay.uniform());
        }
        frame[COLOUR_AT..CURVES_AT].copy_from_slice(&view.tone.colour_uniform());
        if let Some(curves) = view.curves {
            frame[CURVES_AT] = 1.0;
            for (at, sample) in curves.table().samples().iter().enumerate() {
                let at = CURVES_AT + 4 + 4 * at;
                frame[at..at + 4].copy_from_slice(sample);
            }
        }
        if let Some(profile) = &view.profile {
            frame[PROFILE_AT..PROFILE_AT + image_domain::PROFILE_UNIFORM_LEN]
                .copy_from_slice(&profile.uniform());
        }
        if let Some(grading) = view.grading {
            frame[GRADING_AT..GRADING_AT + image_domain::GRADING_UNIFORM_LEN]
                .copy_from_slice(&grading.prepare().uniform());
        }
        if let Some(grain) = view.vignettes.grain_field() {
            frame[GRAIN_AT..GRAIN_AT + image_domain::GRAIN_UNIFORM_LEN]
                .copy_from_slice(&grain.uniform(view.grain_footprint()));
        }
        let before_film = matches!(film, Some(film::FilmPass::Before));
        let mut film_plane = None;
        match film {
            Some(film::FilmPass::Before) => frame[FILM_AT] = 1.0,
            Some(film::FilmPass::After { uniform, plane }) => {
                frame[FILM_AT..FILM_AT + FILM_UNIFORM_LEN].copy_from_slice(&uniform);
                film_plane = Some(plane);
            }
            None => {}
        }
        let profile_view = view
            .profile
            .map(|profile| self.profile_view(profile.profile.profile()));
        // Brush masks (#198, step 5): each one's layer in the rasters.
        let mut brushes: Vec<(usize, RasterKey)> = view
            .vignettes
            .masks
            .brushes()
            .into_iter()
            .map(|(at, key)| (100 + at, key))
            .collect();
        if let Some((at, key)) = view.vignettes.overlay.and_then(|overlay| overlay.brush()) {
            brushes.push((OVERLAY_AT + at, key));
        }
        let keys: Vec<RasterKey> = brushes.iter().map(|(_, key)| *key).collect();
        let (brush_view, layers) = self.brush_view(&keys);
        for ((at, _), layer) in brushes.iter().zip(layers) {
            frame[*at] = layer as f32;
        }
        let lut_view = lut.map(|lut| self.lut_view(lut.table));
        let frame_buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tiled compose frame"),
                contents: cast_slice(&frame),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let warp = WarpCells::new(view);
        let planned: Vec<(&TileDraw<'_>, [u32; 4])> = draws
            .iter()
            .filter_map(|draw| {
                draw.placement
                    .scissor(view, warp.as_ref())
                    .map(|rect| (draw, rect))
            })
            .collect();
        let stride = self.draw_stride as usize;
        let mut draw_bytes = vec![0_u8; stride * planned.len().max(1)];
        for (index, (draw, _)) in planned.iter().enumerate() {
            let placement = draw.placement;
            let correction = draw.correction.unwrap_or([0.0; 9]);
            let enabled = if draw.correction.is_some() { 1.0 } else { 0.0 };
            let values: [f32; 24] = [
                placement.level_scale as f32,
                placement.level_origin.0 as f32,
                placement.level_origin.1 as f32,
                placement.samples(view) as f32,
                placement.texel_origin.0 as f32,
                placement.texel_origin.1 as f32,
                draw.plane.width as f32,
                draw.plane.height as f32,
                placement.core[0] as f32,
                placement.core[1] as f32,
                placement.core[2] as f32,
                placement.core[3] as f32,
                correction[0],
                correction[1],
                correction[2],
                enabled,
                correction[3],
                correction[4],
                correction[5],
                0.0,
                correction[6],
                correction[7],
                correction[8],
                0.0,
            ];
            draw_bytes[index * stride..index * stride + DRAW_BYTES as usize]
                .copy_from_slice(cast_slice(&values));
        }
        let draw_buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tiled compose draws"),
                contents: &draw_bytes,
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let frame_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tiled compose frame"),
            layout: &self.frame_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &frame_buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(FRAME_BYTES),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &draw_buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(DRAW_BYTES),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(
                        lut_view.as_ref().unwrap_or(&self.no_lut),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&brush_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(
                        profile_view.as_ref().unwrap_or(&self.no_profile),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(
                        film_plane.unwrap_or(&self.no_film),
                    ),
                },
            ],
        });
        let mut usage =
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        if readable || before_film {
            usage |= wgpu::TextureUsages::COPY_SRC;
        }
        let output = self.frames.acquire(
            &self.device,
            TextureKey {
                width: view.width,
                height: view.height,
                format: if before_film {
                    FILM_INPUT_FORMAT
                } else {
                    OUTPUT_FORMAT
                },
                usage,
            },
            if before_film {
                "Develop film input"
            } else {
                "Develop viewport frame"
            },
        )?;
        let target = output.create_view(&wgpu::TextureViewDescriptor::default());
        // One submit carries the frame and the stage runs recorded since the
        // last batch went (#138).
        let mut pending = self.pending();
        {
            let [r, g, b, _] = self.letterbox();
            let clear = if before_film {
                wgpu::Color::TRANSPARENT
            } else {
                wgpu::Color {
                    r: f64::from(r) / 255.0,
                    g: f64::from(g) / 255.0,
                    b: f64::from(b) / 255.0,
                    a: 1.0,
                }
            };
            let mut pass = begin_pass(self.encoder(&mut pending), &target, clear);
            pass.set_pipeline(if before_film {
                &self.film_pipeline
            } else {
                &self.compose_pipeline
            });
            for (index, (draw, [x, y, width, height])) in planned.iter().enumerate() {
                let offset = (index * stride) as u32;
                pass.set_scissor_rect(*x, *y, *width, *height);
                pass.set_bind_group(0, &frame_group, &[offset]);
                pass.set_bind_group(1, &draw.plane.bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        self.submit(&mut pending);
        Ok(output)
    }

    /// Waits for the GPU and reads an RGBA8 texture made by
    /// [`Self::compose_readable`] back, tightly packed.
    pub fn read_rgba8(&self, texture: &wgpu::Texture) -> Result<Vec<u8>, RenderError> {
        self.read_texture(texture, 4)
    }

    /// Waits for the GPU and reads a plane back as packed RGBA16F, as
    /// [`pack_rgba16f`] makes it (the CPU fallback).
    pub fn read_plane_rgba16f(&self, plane: &TilePlane) -> Result<Vec<u16>, RenderError> {
        let bytes = self.read_texture(&plane.texture, TILE_BYTES_PER_PIXEL as u32)?;
        Ok(bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect())
    }

    /// Waits for the GPU and reads a plane back as scene-linear RGB, row by
    /// row (tests and evidence; a stage's output never leaves the GPU in the
    /// app).
    pub fn read_plane(&self, plane: &TilePlane) -> Result<Vec<[f32; 3]>, RenderError> {
        let bytes = self.read_texture(&plane.texture, TILE_BYTES_PER_PIXEL as u32)?;
        Ok(bytes
            .chunks_exact(8)
            .map(|texel| {
                let channel =
                    |c: usize| f16::from_le_bytes([texel[2 * c], texel[2 * c + 1]]).to_f32();
                [channel(0), channel(1), channel(2)]
            })
            .collect())
    }

    fn read_texture(
        &self,
        texture: &wgpu::Texture,
        bytes_per_pixel: u32,
    ) -> Result<Vec<u8>, RenderError> {
        let unpadded = (texture.width() * bytes_per_pixel) as usize;
        self.with_mapped_texture(texture, bytes_per_pixel, |mapped, padded| {
            let mut bytes = Vec::with_capacity(unpadded * texture.height() as usize);
            for row in mapped.chunks_exact(padded).take(texture.height() as usize) {
                bytes.extend_from_slice(&row[..unpadded]);
            }
            bytes
        })
    }

    /// Copies `texture` back and hands its mapped bytes, rows `padded`
    /// bytes apart, to `read`.
    fn with_mapped_texture<T>(
        &self,
        texture: &wgpu::Texture,
        bytes_per_pixel: u32,
        read: impl FnOnce(&[u8], usize) -> T,
    ) -> Result<T, RenderError> {
        let (width, height) = (texture.width(), texture.height());
        let unpadded = width * bytes_per_pixel;
        self.readbacks.fetch_add(1, Ordering::Relaxed);
        self.readback_bytes
            .fetch_add(u64::from(unpadded) * u64::from(height), Ordering::Relaxed);
        let padded = unpadded.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("develop frame readback"),
            size: u64::from(padded) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut pending = self.pending();
        self.encoder(&mut pending).copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(height),
                },
            },
            texture.size(),
        );
        self.submit(&mut pending);
        drop(pending);
        let slice = buffer.slice(..);
        let (sender, receiver) = mpsc::sync_channel(1);
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| RenderError::Poll(error.to_string()))?;
        receiver
            .recv()
            .map_err(|error| RenderError::Poll(error.to_string()))?
            .map_err(|error| RenderError::Poll(error.to_string()))?;
        let mapped = match slice.get_mapped_range() {
            Ok(mapped) => mapped,
            Err(error) => {
                buffer.unmap();
                return Err(RenderError::Poll(error.to_string()));
            }
        };
        let value = read(&mapped, padded as usize);
        drop(mapped);
        buffer.unmap();
        Ok(value)
    }

    /// Times every spatial pass from now on with GPU timestamps (#152),
    /// for [`Self::take_pass_timings`]; `false` where the device was not
    /// created with [`wgpu::Features::TIMESTAMP_QUERY`] (benchmarks).
    pub fn enable_pass_timing(&self) -> bool {
        self.pass_timer.enable(&self.device, &self.queue)
    }

    /// Submits any recorded stage runs, waits for them and returns, per
    /// label, the GPU milliseconds the spatial passes timed since the last
    /// call span and their number (`"all"` spans every pass). Empty while
    /// timing is off.
    pub fn take_pass_timings(&self) -> std::collections::BTreeMap<&'static str, (f64, u32)> {
        let mut pending = self.pending();
        self.pending_runs.store(0, Ordering::Relaxed);
        let encoder = match pending.take() {
            Some(encoder) => encoder,
            None => self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("spatial pass timestamps"),
                }),
        };
        self.submits.fetch_add(1, Ordering::Relaxed);
        drop(pending);
        self.pass_timer.take(&self.device, &self.queue, encoder)
    }

    /// Submits any recorded stage runs and blocks until the GPU has
    /// finished them and everything submitted before (benchmarks).
    pub fn wait_idle(&self) -> Result<(), RenderError> {
        self.submit(&mut self.pending());
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map(|_| ())
            .map_err(|error| RenderError::Poll(error.to_string()))
    }
}

/// A camera profile's tables (#254) as an RGBA32F 2D texture,
/// `PROFILE_TEXTURE_WIDTH` texels a row (the last row padded).
fn profile_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texels: &[[f32; 4]],
) -> wgpu::TextureView {
    let width = texels.len().min(image_domain::PROFILE_TEXTURE_WIDTH);
    let height = texels.len().div_ceil(width);
    let mut padded = texels.to_vec();
    padded.resize(width * height, [0.0; 4]);
    device
        .create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("camera profile"),
                size: wgpu::Extent3d {
                    width: width as u32,
                    height: height as u32,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            cast_slice(&padded),
        )
        .create_view(&wgpu::TextureViewDescriptor::default())
}

/// An RG32F texture of a Clarity base's cells (#128).
/// A LUT's table as a `size³` RGBA32F 3D texture (#81): red along x, green
/// along y, blue along z, as `Lut3d::table` orders it.
fn lut_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    size: u32,
    texels: &[[f32; 4]],
) -> wgpu::TextureView {
    device
        .create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("LUT"),
                size: wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: size,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format: wgpu::TextureFormat::Rgba32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            cast_slice(texels),
        )
        .create_view(&wgpu::TextureViewDescriptor::default())
}

fn clarity_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    width: u32,
    height: u32,
    texels: &[[f32; 2]],
) -> ClarityTexture {
    let texture = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: Some("Clarity base"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: CLARITY_BASE_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        cast_slice(texels),
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    ClarityTexture {
        _texture: texture,
        view,
        width,
        height,
    }
}

/// A render pipeline drawing `source`'s `vertex_main` and `entry` into
/// `formats`.
fn render_pipeline(
    device: &wgpu::Device,
    label: &str,
    source: &str,
    entry: &str,
    layouts: &[Option<&wgpu::BindGroupLayout>],
    formats: &[wgpu::TextureFormat],
) -> wgpu::RenderPipeline {
    let targets: Vec<_> = formats
        .iter()
        .map(|format| Some(wgpu::ColorTargetState::from(*format)))
        .collect();
    render_pipeline_targets(device, label, source, entry, layouts, &targets)
}

/// A compute pipeline running `source`'s `entry`.
fn compute_pipeline(
    device: &wgpu::Device,
    label: &str,
    source: &str,
    entry: &str,
    layouts: &[Option<&wgpu::BindGroupLayout>],
) -> wgpu::ComputePipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: layouts,
        immediate_size: 0,
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(label),
        layout: Some(&pipeline_layout),
        module: &shader,
        entry_point: Some(entry),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    })
}

fn render_pipeline_targets(
    device: &wgpu::Device,
    label: &str,
    source: &str,
    entry: &str,
    layouts: &[Option<&wgpu::BindGroupLayout>],
    targets: &[Option<wgpu::ColorTargetState>],
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: layouts,
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vertex_main"),
            buffers: &[],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some(entry),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets,
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

/// The spatial stage's passes (#152). Every kernel can run the generic
/// passes, their tap loops bounded by the kernel's radii in its uniform,
/// compiled with the compositor. Each kernel variant also gets passes of
/// its own, the loops unrolled over its radii, which compute the same bits
/// faster; they compile in the background on its first run, so a drag that
/// reaches a new variant is not held up, and are kept for the
/// compositor's life.
struct SpatialShaders {
    device: wgpu::Device,
    layouts: SpatialLayouts,
    /// Per [`SpatialKind`].
    generic: [SpatialPasses; SpatialKind::ALL.len()],
    /// Off for [`TiledCompositor::with_rolled_spatial_loops`].
    specialise: AtomicBool,
    /// `None` while compiling.
    specialised: Mutex<HashMap<SpatialVariant, Option<SpatialPasses>>>,
}

struct SpatialLayouts {
    /// The plain and masked passes' one uniform (the linear stage's).
    parameters: wgpu::BindGroupLayout,
    /// The rich passes' two uniforms.
    rich_parameters: wgpu::BindGroupLayout,
    plane: wgpu::BindGroupLayout,
    rich_aux: wgpu::BindGroupLayout,
    presence_aux: wgpu::BindGroupLayout,
    rich_local_aux: wgpu::BindGroupLayout,
    presence_local_aux: wgpu::BindGroupLayout,
    cell_rows_store: wgpu::BindGroupLayout,
    cells_store: wgpu::BindGroupLayout,
}

/// A kernel's two passes, and process 9's steps between them (#152).
#[derive(Clone)]
struct SpatialPasses {
    /// Process 9's unmasked rows: no moments target (#184).
    rows: wgpu::RenderPipeline,
    columns: wgpu::RenderPipeline,
    presence: Option<PresenceSteps>,
}

/// Process 9's masked rows, with the moments target, and its two coarse
/// moment steps, compute dispatches since #184.
#[derive(Clone)]
struct PresenceSteps {
    masked_rows: wgpu::RenderPipeline,
    cell_rows: wgpu::ComputePipeline,
    cell_columns: wgpu::ComputePipeline,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum SpatialKind {
    Plain,
    /// With Masking (#127).
    Masked,
    /// With Texture or Clarity (#128), masked or not.
    Rich,
    /// [`Self::Rich`] with process 9's coarse moments (#172, #152).
    Presence,
    /// [`Self::Rich`] with local Texture or Clarity (#198).
    RichLocal,
    /// [`Self::Presence`] with local Texture or Clarity (#198).
    PresenceLocal,
}

impl SpatialKind {
    /// Every kind, in declaration order (the generic passes' index).
    const ALL: [Self; 6] = [
        Self::Plain,
        Self::Masked,
        Self::Rich,
        Self::Presence,
        Self::RichLocal,
        Self::PresenceLocal,
    ];

    fn of(kernel: &SpatialKernel) -> Self {
        match (kernel.has_moments(), kernel.is_rich(), kernel.is_local()) {
            (true, _, true) => Self::PresenceLocal,
            (true, _, false) => Self::Presence,
            (false, true, true) => Self::RichLocal,
            (false, true, false) => Self::Rich,
            (false, false, _) if kernel.is_masked() => Self::Masked,
            (false, false, _) => Self::Plain,
        }
    }
}

/// The passes a kernel runs and the bounds their loops are unrolled over:
/// the kernel's radii, so no unrolled copy is a tap it never takes.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct SpatialVariant {
    kind: SpatialKind,
    /// The chroma and sharpening sums' reach.
    reach: u32,
    /// The edge mask's radius; 0 unless masked.
    mask: u32,
    /// Texture's fine and coarse reach; 0 unless rich. Process 9's fine
    /// radius.
    bands: u32,
    /// Process 9's coarse radius, in cells; 0 otherwise.
    coarse: u32,
}

impl SpatialVariant {
    /// `kernel`'s variant, or `None` for a radius beyond
    /// [`MAX_KERNEL_RADIUS`], which its constructors never make and which
    /// runs the generic passes.
    fn of(kernel: &SpatialKernel) -> Option<Self> {
        let kind = SpatialKind::of(kernel);
        let mask = if kernel.is_masked() {
            kernel.mask_radius
        } else {
            0
        };
        let (bands, coarse) = match kind {
            SpatialKind::Rich | SpatialKind::RichLocal => {
                (kernel.fine_radius.max(kernel.coarse_radius), 0)
            }
            SpatialKind::Presence | SpatialKind::PresenceLocal => {
                (kernel.fine_radius, kernel.coarse_radius)
            }
            SpatialKind::Plain | SpatialKind::Masked => (0, 0),
        };
        let variant = Self {
            kind,
            reach: kernel.chroma_radius.max(kernel.sharpen_radius),
            mask,
            bands,
            coarse,
        };
        (variant.reach.max(mask).max(bands).max(coarse) <= MAX_KERNEL_RADIUS).then_some(variant)
    }
}

impl SpatialShaders {
    fn new(device: &wgpu::Device, layouts: SpatialLayouts) -> Self {
        let generic = SpatialKind::ALL.map(|kind| compile_spatial(device, &layouts, kind, None));
        Self {
            device: device.clone(),
            layouts,
            generic,
            specialise: AtomicBool::new(true),
            specialised: Mutex::new(HashMap::new()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<SpatialVariant, Option<SpatialPasses>>> {
        self.specialised
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn variant(&self, kernel: &SpatialKernel) -> Option<SpatialVariant> {
        SpatialVariant::of(kernel).filter(|_| self.specialise.load(Ordering::Relaxed))
    }

    /// The passes `kernel` runs now: its own once compiled, the generic
    /// ones until then, starting its own compile on a thread of their own
    /// the first time.
    fn passes(self: &Arc<Self>, kernel: &SpatialKernel) -> SpatialPasses {
        let generic = &self.generic[SpatialKind::of(kernel) as usize];
        let Some(variant) = self.variant(kernel) else {
            return generic.clone();
        };
        let mut specialised = self.lock();
        match specialised.get(&variant) {
            Some(Some(passes)) => return passes.clone(),
            Some(None) => {}
            None => {
                specialised.insert(variant, None);
                let shaders = Arc::clone(self);
                let compile = std::thread::Builder::new()
                    .name("spatial stage compile".to_owned())
                    .spawn(move || shaders.specialise(variant));
                if compile.is_err() {
                    specialised.remove(&variant);
                }
            }
        }
        generic.clone()
    }

    fn prepare(&self, kernel: &SpatialKernel) -> bool {
        let Some(variant) = self.variant(kernel) else {
            return false;
        };
        if !matches!(self.lock().get(&variant), Some(Some(_))) {
            self.specialise(variant);
        }
        true
    }

    fn specialise(&self, variant: SpatialVariant) {
        let passes = compile_spatial(&self.device, &self.layouts, variant.kind, Some(variant));
        self.lock().insert(variant, Some(passes));
    }
}

/// `kind`'s passes, unrolled over `variant`'s bounds, or generic.
fn compile_spatial(
    device: &wgpu::Device,
    layouts: &SpatialLayouts,
    kind: SpatialKind,
    variant: Option<SpatialVariant>,
) -> SpatialPasses {
    let source = match kind {
        SpatialKind::Plain | SpatialKind::Masked => include_str!("spatial.wgsl"),
        // Texture and Clarity (#128) compile spatial.wgsl with the rich
        // entry points into a module of their own.
        SpatialKind::Rich => concat!(
            include_str!("spatial.wgsl"),
            include_str!("spatial_rich.wgsl")
        ),
        // Process 9's (#172) with its own entry points as well.
        SpatialKind::Presence => concat!(
            include_str!("spatial.wgsl"),
            include_str!("spatial_rich.wgsl"),
            include_str!("spatial_presence.wgsl")
        ),
        // Local Texture and Clarity (#198) in modules of their own, with
        // the masks.
        SpatialKind::RichLocal => concat!(
            include_str!("spatial.wgsl"),
            include_str!("spatial_rich.wgsl"),
            include_str!("mask.wgsl"),
            include_str!("spatial_local.wgsl")
        ),
        SpatialKind::PresenceLocal => concat!(
            include_str!("spatial.wgsl"),
            include_str!("spatial_rich.wgsl"),
            include_str!("spatial_presence.wgsl"),
            include_str!("mask.wgsl"),
            include_str!("spatial_local.wgsl"),
            include_str!("spatial_presence_local.wgsl")
        ),
    };
    let source = match variant {
        Some(variant) => {
            // Process 9's module never runs the earlier rich entry points.
            let (bands, fine) = match kind {
                SpatialKind::Presence | SpatialKind::PresenceLocal => (0, variant.bands),
                SpatialKind::Plain
                | SpatialKind::Masked
                | SpatialKind::Rich
                | SpatialKind::RichLocal => (variant.bands, 0),
            };
            unroll::unrolled(
                source,
                &[
                    ("REACH", variant.reach),
                    ("MASK_REACH", variant.mask),
                    ("BAND_REACH", bands),
                    ("FINE_REACH", fine),
                    ("COARSE_REACH", variant.coarse),
                    ("PRESENCE_REACH", variant.reach.max(variant.mask).max(fine)),
                ],
            )
        }
        None => source.to_owned(),
    };
    let pipeline = |label, entry, layouts: &[_], formats: &[_]| {
        render_pipeline(device, label, &source, entry, layouts, formats)
    };
    let plane = Some(&layouts.plane);
    match kind {
        SpatialKind::Plain => {
            let parameters = Some(&layouts.parameters);
            SpatialPasses {
                rows: pipeline(
                    "spatial develop stage rows",
                    "rows_main",
                    &[parameters, plane],
                    &[SPATIAL_ROWS_FORMAT],
                ),
                columns: pipeline(
                    "spatial develop stage columns",
                    "columns_main",
                    &[parameters, plane, plane],
                    &[TILE_FORMAT],
                ),
                presence: None,
            }
        }
        SpatialKind::Masked => {
            let parameters = Some(&layouts.parameters);
            SpatialPasses {
                rows: pipeline(
                    "masked spatial develop stage rows",
                    "rows_masked_main",
                    &[parameters, plane],
                    &[SPATIAL_ROWS_FORMAT, SPATIAL_MOMENTS_FORMAT],
                ),
                columns: pipeline(
                    "masked spatial develop stage columns",
                    "columns_masked_main",
                    &[parameters, plane, plane, plane],
                    &[TILE_FORMAT],
                ),
                presence: None,
            }
        }
        SpatialKind::Rich | SpatialKind::RichLocal => {
            let parameters = Some(&layouts.rich_parameters);
            let (columns, aux) = if kind == SpatialKind::RichLocal {
                ("columns_rich_local_main", &layouts.rich_local_aux)
            } else {
                ("columns_rich_main", &layouts.rich_aux)
            };
            SpatialPasses {
                rows: pipeline(
                    "rich spatial develop stage rows",
                    "rows_rich_main",
                    &[parameters, plane],
                    &[SPATIAL_ROWS_FORMAT, SPATIAL_AUX_FORMAT],
                ),
                columns: pipeline(
                    "rich spatial develop stage columns",
                    columns,
                    &[parameters, plane, plane, Some(aux)],
                    &[TILE_FORMAT],
                ),
                presence: None,
            }
        }
        SpatialKind::Presence | SpatialKind::PresenceLocal => {
            let (columns, aux) = if kind == SpatialKind::PresenceLocal {
                ("columns_presence_local_main", &layouts.presence_local_aux)
            } else {
                ("columns_presence_main", &layouts.presence_aux)
            };
            let parameters = Some(&layouts.rich_parameters);
            let step = |label, entry, layouts: &[_]| {
                compute_pipeline(device, label, &source, entry, layouts)
            };
            SpatialPasses {
                rows: pipeline(
                    "process 9 spatial develop stage rows",
                    "rows_presence_main",
                    &[parameters, plane],
                    &[SPATIAL_ROWS_FORMAT, SPATIAL_FINE_FORMAT],
                ),
                columns: pipeline(
                    "process 9 spatial develop stage columns",
                    columns,
                    &[parameters, plane, plane, Some(aux)],
                    &[TILE_FORMAT],
                ),
                presence: Some(PresenceSteps {
                    masked_rows: pipeline(
                        "process 9 masked spatial develop stage rows",
                        "rows_presence_main",
                        &[parameters, plane],
                        &[
                            SPATIAL_ROWS_FORMAT,
                            SPATIAL_FINE_FORMAT,
                            SPATIAL_MOMENTS_FORMAT,
                        ],
                    ),
                    cell_rows: step(
                        "process 9 coarse moments by row",
                        "cell_rows_main",
                        &[parameters, plane, Some(&layouts.cell_rows_store)],
                    ),
                    cell_columns: step(
                        "process 9 coarse moments",
                        "cell_columns_main",
                        &[parameters, plane, plane, Some(&layouts.cells_store)],
                    ),
                }),
            }
        }
    }
}

fn begin_pass<'encoder>(
    encoder: &'encoder mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    clear: wgpu::Color,
) -> wgpu::RenderPass<'encoder> {
    begin_timed_pass(encoder, target, clear, None)
}

fn begin_timed_pass<'encoder>(
    encoder: &'encoder mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    clear: wgpu::Color,
    stamp: Option<&PassStamp>,
) -> wgpu::RenderPass<'encoder> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("develop pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(clear),
                store: wgpu::StoreOp::Store,
            },
            depth_slice: None,
        })],
        depth_stencil_attachment: None,
        timestamp_writes: stamp.map(PassStamp::render),
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

/// A CPU-side plane for [`compose_reference`].
pub struct ReferencePlane<'a> {
    pub width: u32,
    pub height: u32,
    pub rgba16f: &'a [u16],
    pub placement: DrawPlacement,
    /// As [`TileDraw::correction`].
    pub correction: Option<[f32; 9]>,
}

/// CPU reference for [`TiledCompositor::compose`], evaluated in f32 on the
/// same packed f16 data. GPU results agree within one code value.
pub fn compose_reference(view: &ComposeView, planes: &[ReferencePlane<'_>]) -> Vec<u8> {
    compose_reference_parallel(view, planes, 1)
}

/// Rows `rows` of [`compose_reference`].
fn compose_reference_rows(
    view: &ComposeView,
    planes: &[ReferencePlane<'_>],
    rows: std::ops::Range<u32>,
) -> Vec<u8> {
    let mut output = Vec::with_capacity(view.width as usize * rows.len() * 4);
    let prepared = view.tone.prepare_for(view.tone_curve);
    let curves = view.curves.map(|curves| curves.table());
    let grading = view.grading.map(|grading| grading.prepare());
    let lut = view.lut.and_then(|lut| lut.prepare(view.tone_curve));
    let grain = view.grain_plans();
    for y in rows {
        for x in 0..view.width {
            let centre = (f64::from(x) + 0.5, f64::from(y) + 0.5);
            let mut pixel = LETTERBOX;
            if view.clips(centre) {
                output.extend_from_slice(&pixel);
                continue;
            }
            if let Some(mut linear) = reference_linear(view, planes, x, y) {
                let stored = view.screen_to_stored.apply(centre);
                if let Some(grey) = view.vignettes.preview_grey(stored, centre) {
                    pixel = [quantize(grey), quantize(grey), quantize(grey), 255];
                    output.extend_from_slice(&pixel);
                    continue;
                }
                if let (Some(lens), Some(stored)) = (view.vignettes.lens, stored) {
                    linear = lens.apply(linear, stored);
                }
                let scene = linear.map(|channel| channel * view.exposure_scale);
                if let Some(profile) = &view.profile {
                    linear = profile.scene(linear);
                }
                let mut exposed = linear.map(|channel| channel * view.exposure_scale);
                let mut tone = prepared;
                if let Some(stored) = stored.filter(|_| !view.vignettes.masks.is_empty()) {
                    let local;
                    (exposed, local) = view
                        .vignettes
                        .masks
                        .apply_reading(exposed, scene, &view.tone, stored);
                    tone = prepared.with_controls(&local);
                }
                if let Some(vignette) = view.vignettes.post_crop {
                    exposed = vignette.apply_exposed(exposed, centre);
                }
                let mut shown = display_rgb_in(
                    view.output,
                    tone.apply(exposed),
                    view.tone_curve,
                    lut.as_ref(),
                    curves.as_ref(),
                    grading.as_ref(),
                    view.profile.as_ref(),
                );
                if let Some(vignette) = view.vignettes.post_crop {
                    shown = vignette.apply_display(shown, centre);
                }
                if let (Some(grain), Some(stored)) = (&grain, stored) {
                    // As `grain_plan_at`, with the view's plans made once.
                    shown = grain
                        .at(|| view.screen_to_stored.scale_at(centre))
                        .apply(shown, stored);
                }
                if let (Some(overlay), Some(stored)) = (view.vignettes.overlay, stored) {
                    shown = overlay.apply(shown, stored, scene);
                }
                pixel[..3].copy_from_slice(&shown.map(quantize));
                pixel[3] = 255;
            }
            output.extend_from_slice(&pixel);
        }
    }
    output
}

/// [`compose_reference`] split into bands of rows on up to `threads`
/// threads, with an identical result: the CPU fallback of the Develop view
/// when a frame does not fit the GPU (#25).
pub fn compose_reference_parallel(
    view: &ComposeView,
    planes: &[ReferencePlane<'_>],
    threads: usize,
) -> Vec<u8> {
    if let Some((geometry, renderer)) = film::film_view(view)
        && let Some(frame) =
            film::compose_reference_film(view, planes, &geometry, renderer.as_ref(), threads)
    {
        return frame;
    }
    let threads = threads.clamp(1, view.height.max(1) as usize) as u32;
    if threads == 1 {
        return compose_reference_rows(view, planes, 0..view.height);
    }
    let rows = view.height.div_ceil(threads);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..view.height)
            .step_by(rows as usize)
            .map(|top| {
                let band = top..(top + rows).min(view.height);
                scope.spawn(move || compose_reference_rows(view, planes, band))
            })
            .collect();
        let mut output = Vec::with_capacity(view.width as usize * view.height as usize * 4);
        for worker in workers {
            output.extend(worker.join().expect("CPU compose band"));
        }
        output
    })
}

/// The scene-linear pixel the finest plane covering screen pixel `(x, y)`
/// gives (supersampled as the GPU samples it, with its correction), or
/// `None` where no plane does.
fn reference_linear(
    view: &ComposeView,
    planes: &[ReferencePlane<'_>],
    x: u32,
    y: u32,
) -> Option<[f32; 3]> {
    let centre = (f64::from(x) + 0.5, f64::from(y) + 0.5);
    for plane in planes.iter().rev() {
        let placement = plane.placement;
        let level = placement.level_at(view.screen_to_stored(centre));
        let [x0, y0, x1, y1] = placement.core;
        if level.0 < x0 || level.1 < y0 || level.0 >= x1 || level.1 >= y1 {
            continue;
        }
        let samples = placement.samples(view);
        let mut sum = [0_f32; 3];
        let mut count = 0_u32;
        for j in 0..samples {
            for i in 0..samples {
                let screen = (
                    f64::from(x) + (f64::from(i) + 0.5) / f64::from(samples),
                    f64::from(y) + (f64::from(j) + 0.5) / f64::from(samples),
                );
                // A warp's samples without a source are skipped.
                let Some(stored) = view.screen_to_stored.apply(screen) else {
                    continue;
                };
                let value = reference_bilinear(plane, placement.level_at(stored));
                for channel in 0..3 {
                    sum[channel] += value[channel];
                }
                count += 1;
            }
        }
        if count == 0 {
            sum = reference_bilinear(plane, level);
            count = 1;
        }
        let linear = sum.map(|channel| channel / count as f32);
        return Some(match plane.correction {
            Some(m) => std::array::from_fn(|row| {
                m[row * 3] * linear[0] + m[row * 3 + 1] * linear[1] + m[row * 3 + 2] * linear[2]
            }),
            None => linear,
        });
    }
    None
}

fn reference_bilinear(plane: &ReferencePlane<'_>, level: (f64, f64)) -> [f32; 3] {
    let placement = plane.placement;
    let position = (
        (level.0 - f64::from(placement.texel_origin.0) - 0.5) as f32,
        (level.1 - f64::from(placement.texel_origin.1) - 0.5) as f32,
    );
    let base = (position.0.floor(), position.1.floor());
    let weight = (position.0 - base.0, position.1 - base.1);
    let texel = |dx: i64, dy: i64| -> [f32; 3] {
        let x = (base.0 as i64 + dx).clamp(0, i64::from(plane.width) - 1) as usize;
        let y = (base.1 as i64 + dy).clamp(0, i64::from(plane.height) - 1) as usize;
        let index = (y * plane.width as usize + x) * 4;
        [0, 1, 2].map(|channel| f16::from_bits(plane.rgba16f[index + channel]).to_f32())
    };
    let mix = |a: [f32; 3], b: [f32; 3], t: f32| [0, 1, 2].map(|c| a[c] + (b[c] - a[c]) * t);
    let top = mix(texel(0, 0), texel(1, 0), weight.0);
    let bottom = mix(texel(0, 1), texel(1, 1), weight.0);
    mix(top, bottom, weight.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packing_keeps_headroom_and_negative_values() {
        let packed = pack_rgba16f(&[[4.0, -0.25, 0.001], [70000.0, 0.5, 1.0]]);
        let values: Vec<f32> = packed
            .iter()
            .map(|bits| f16::from_bits(*bits).to_f32())
            .collect();
        assert_eq!(
            values[0..4],
            [4.0, -0.25, f16::from_f32(0.001).to_f32(), 1.0]
        );
        assert!(values[4].is_infinite());
        assert_eq!(rgba16f_bytes(512, 512), 2 * 1024 * 1024);
    }

    #[test]
    fn supersampling_follows_minification() {
        assert_eq!(supersample_factor(0.25), 1);
        assert_eq!(supersample_factor(1.0), 1);
        assert_eq!(supersample_factor(1.03), 2);
        assert_eq!(supersample_factor(3.5), 4);
        assert_eq!(supersample_factor(40.0), MAX_SUPERSAMPLES);
        assert_eq!(supersample_factor(f64::NAN), 1);
    }

    fn fnv1a(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
        })
    }

    /// One 48x12 plane of a ramp over the whole scene-linear range, drawn
    /// at a minifying, fractional zoom.
    fn pinned_compose(view: &ComposeView) -> Vec<u8> {
        let pixels: Vec<[f32; 3]> = (0..12)
            .flat_map(|y| {
                (0..48).map(move |x| {
                    let t = x as f32 / 47.0;
                    let level = -0.05 + 8.0 * t * t * t;
                    let tint = y as f32 / 11.0;
                    [
                        level,
                        level * (0.4 + 0.6 * tint),
                        level * (1.0 - 0.7 * tint),
                    ]
                })
            })
            .collect();
        let packed = pack_rgba16f(&pixels);
        let plane = ReferencePlane {
            width: 48,
            height: 12,
            rgba16f: &packed,
            placement: DrawPlacement {
                level_scale: 1.0,
                level_origin: (0.0, 0.0),
                texel_origin: (0, 0),
                core: [0.0, 0.0, 48.0, 12.0],
            },
            correction: None,
        };
        compose_reference(view, &[plane])
    }

    #[test]
    fn composing_without_a_tone_curve_keeps_its_pinned_output() {
        for (exposure_scale, expected) in [
            (0.25_f32, 0x966b_ac98_0749_b8bd_u64),
            (1.0, 0x089e_f8ef_b537_f732),
            (2.83, 0x051c_2a27_41e5_da5f),
        ] {
            let view = ComposeView {
                width: 40,
                height: 12,
                screen_to_stored: [1.3, 0.0, 0.0, 1.3, -1.0, -1.5].into(),
                exposure_scale,
                tone_curve: None,
                tone: ToneAdjustments::IDENTITY,
                clip: None,
                lut: None,
                curves: None,
                grading: None,
                vignettes: Vignettes::OFF,
                profile: None,
                output: OutputSpace::Srgb,
            };
            let hash = fnv1a(&pinned_compose(&view));
            assert_eq!(hash, expected, "x{exposure_scale}: {hash:#018x}");
        }
    }

    #[test]
    fn scissor_covers_the_core_on_screen() {
        let view = ComposeView {
            width: 100,
            height: 80,
            screen_to_stored: [2.0, 0.0, 0.0, 2.0, 10.0, 0.0].into(),
            exposure_scale: 1.0,
            tone_curve: None,
            tone: ToneAdjustments::IDENTITY,
            clip: None,
            lut: None,
            curves: None,
            grading: None,
            vignettes: Vignettes::OFF,
            profile: None,
            output: OutputSpace::Srgb,
        };
        let placement = DrawPlacement {
            level_scale: 0.5,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: [10.0, 0.0, 30.0, 20.0],
        };
        // Level x 10..30 = stored 20..60 = screen 5..25.
        assert_eq!(placement.scissor(&view, None), Some([4, 0, 22, 21]));
        let outside = DrawPlacement {
            core: [500.0, 0.0, 600.0, 10.0],
            ..placement
        };
        assert_eq!(outside.scissor(&view, None), None);
        // A clip narrows the scissor to the crop.
        let clipped = ComposeView {
            clip: Some([7.5, 2.0, 12.25, 90.0]),
            ..view
        };
        assert_eq!(placement.scissor(&clipped, None), Some([7, 2, 6, 19]));
        let gone = ComposeView {
            clip: Some([50.0, 0.0, 60.0, 80.0]),
            ..view
        };
        assert_eq!(placement.scissor(&gone, None), None);
    }

    #[test]
    fn the_reference_letterboxes_outside_the_clip() {
        let view = ComposeView {
            width: 40,
            height: 12,
            screen_to_stored: [1.3, 0.0, 0.0, 1.3, -1.0, -1.5].into(),
            exposure_scale: 1.0,
            tone_curve: None,
            tone: ToneAdjustments::IDENTITY,
            clip: Some([10.0, 2.5, 30.0, 12.0]),
            lut: None,
            curves: None,
            grading: None,
            vignettes: Vignettes::OFF,
            profile: None,
            output: OutputSpace::Srgb,
        };
        let clipped = pinned_compose(&view);
        let full = pinned_compose(&ComposeView { clip: None, ..view });
        for y in 0..12 {
            for x in 0..40 {
                let index = (y * 40 + x) * 4;
                let inside = (10..30).contains(&x) && y >= 2;
                let expected = if inside {
                    &full[index..index + 4]
                } else {
                    &LETTERBOX[..]
                };
                assert_eq!(&clipped[index..index + 4], expected, "({x}, {y})");
            }
        }
    }

    /// `tiled.wgsl` writes the local Temp and Tint constants (#198) out by
    /// hand; they must be `image_domain`'s, digit for digit.
    #[test]
    fn the_shader_holds_image_domains_temp_and_tint_constants() {
        let shader = include_str!("tiled.wgsl");
        let vector = |values: [f32; 3]| {
            format!(
                "vec3<f32>({:?}, {:?}, {:?})",
                values[0], values[1], values[2]
            )
        };
        let mut expected = vec![
            format!(
                "const LOCAL_COLOUR_MAX: f32 = {:?};",
                image_domain::LOCAL_COLOUR_MAX
            ),
            format!(
                "const WHITE_LUMINANCE: vec3<f32> = {};",
                vector(image_domain::WHITE_LUMINANCE)
            ),
            format!(
                "const TEMPERATURE_LOG2: vec3<f32> = {};",
                vector(image_domain::TEMPERATURE_LOG2)
            ),
            format!(
                "const TINT_LOG2: vec3<f32> = {};",
                vector(image_domain::TINT_LOG2)
            ),
        ];
        for (name, matrix) in [
            ("RGB_TO_LMS", image_domain::RGB_TO_LMS),
            ("LMS_TO_RGB", image_domain::LMS_TO_RGB),
        ] {
            for (row, values) in matrix.into_iter().enumerate() {
                expected.push(format!(
                    "const {name}_{row}: vec3<f32> = {};",
                    vector(values)
                ));
            }
        }
        for line in expected {
            assert!(shader.contains(&line), "tiled.wgsl lacks `{line}`");
        }
    }
}
