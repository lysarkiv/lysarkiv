//! The film stage (#479) in the compositor: the final pass in two passes
//! around the film (see [`crate::film`]). The first composes the film
//! window's pixels up to the tone and colour controls into a float
//! target, read back for the film (film-gpu on this device, or the CPU);
//! the second is the whole final pass with the film's output in place of
//! the display step.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError, mpsc};
use std::time::{Duration, Instant};

use image_domain::SourceMap;

use super::{
    ComposeView, DrawPlacement, LETTERBOX, ReferencePlane, TileDraw, TiledCompositor,
    reference_linear,
};
use crate::RenderError;
use crate::film::{
    FilmError, FilmGeometry, FilmPath, FilmRenderer, after_film_at, before_film, before_film_at,
    film_renderer, lut_after_film, render_film,
};
use crate::reference::PixelAt;

mod cache;
pub(super) use cache::FilmCache;

type FilmGpuOutput = (wgpu::TextureView, usize);
type FilmGpuResult = Result<Option<FilmGpuOutput>, RenderError>;

pub(super) struct FilmJob {
    scope: u64,
    input: FilmInput,
    retain: bool,
    cancel: Arc<AtomicBool>,
    result: mpsc::Receiver<FilmGpuResult>,
    worker: std::thread::JoinHandle<()>,
}

impl Drop for FilmJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

/// Reuse policy for a visible Develop view sharing a compositor.
#[derive(Clone, Copy, Debug)]
pub struct FilmCachePolicy {
    /// Stable identity of the view, independent of its content generation.
    pub scope: u64,
    /// False when the photo is not shown in Develop or the Loupe (a
    /// Survey tile): the view keeps only its last output.
    pub enabled: bool,
    /// The film input came from current, complete source planes.
    pub retain: bool,
    /// Pyramid scale of the source planes wanted for this view.
    pub source_scale: f64,
    /// A gesture may show a moved output; editing controls should not.
    pub moving: bool,
}

impl Default for FilmCachePolicy {
    fn default() -> Self {
        Self {
            scope: 0,
            enabled: true,
            retain: true,
            source_scale: 0.0,
            moving: true,
        }
    }
}

/// Which half of the final pass a compose pass runs.
pub(super) enum FilmPass<'a> {
    /// Up to the tone and colour controls, into the film's input.
    Before,
    /// From the film's output (`plane`, placed by `uniform`) on.
    After {
        uniform: [f32; 8],
        plane: &'a wgpu::TextureView,
    },
}

pub(super) struct FilmOutput {
    scope: u64,
    retained: bool,
    base: bool,
    /// The scope's newest output, kept outside the cap ([`FilmCache`]).
    last: bool,
    source_scale: f64,
    input: FilmInput,
    /// The look it renders: the film's settings and the pass before it,
    /// wherever the view is.
    look: FilmLook,
    /// The view's screen → stored map.
    screen_to_stored: SourceMap,
    geometry: FilmGeometry,
    /// Film input pixels no drawn plane covered.
    uncovered: usize,
    path: FilmPath,
    plane: wgpu::TextureView,
}

/// What a film output looks like apart from where the view is: the film's
/// settings, the photo and its edits ([`image_domain::FilmField::content`])
/// and the pass before the film with its place left out (the lens
/// correction and the masks are in the stored frame, so they move with
/// the photo).
#[derive(PartialEq)]
struct FilmLook {
    key: u64,
    seed: u32,
    content: u64,
    before: ComposeView,
}

impl FilmLook {
    fn new(view: &ComposeView, geometry: &FilmGeometry) -> Self {
        Self {
            key: geometry.field.key,
            seed: geometry.field.seed,
            content: geometry.field.content,
            before: ComposeView {
                width: 0,
                height: 0,
                screen_to_stored: image_domain::SourceMap::IDENTITY,
                clip: None,
                lut: None,
                curves: None,
                grading: None,
                vignettes: before_film(&view.vignettes),
                ..*view
            },
        }
    }
}

impl FilmOutput {
    fn bytes(&self) -> u64 {
        super::rgba16f_bytes(
            self.geometry.window[2] as u32,
            self.geometry.window[3] as u32,
        )
    }

    /// Places a retained output over a moving view or on the exact grid
    /// of a settled view.
    fn placed(
        &self,
        view: &ComposeView,
        geometry: &FilmGeometry,
        full: &FilmGeometry,
    ) -> Option<[f32; 8]> {
        // This output's screen → the view's screen.
        let [sx, shear_y, shear_x, sy, ox, oy] =
            match (self.screen_to_stored, view.screen_to_stored) {
                (
                    SourceMap::Affine([a, b, c, d, e, f]),
                    SourceMap::Affine([na, nb, nc, nd, ne, nf]),
                ) => {
                    let det = na * nd - nb * nc;
                    if det.abs() < 1e-12 {
                        return None;
                    }
                    let to_view = |x, y| ((nd * x - nb * y) / det, (na * y - nc * x) / det);
                    let (sx, shear_x) = to_view(a, c);
                    let (shear_y, sy) = to_view(b, d);
                    let (ox, oy) = to_view(e - ne, f - nf);
                    [sx, shear_y, shear_x, sy, ox, oy]
                }
                (SourceMap::Warp(old), SourceMap::Warp(new)) => old.input_affine_to(&new)?,
                _ => return None,
            };
        let to_view = |(x, y): (f64, f64)| (sx * x + shear_y * y + ox, shear_x * x + sy * y + oy);
        let ratio = sx.abs().max(1e-12);
        if sx <= 0.0
            || (sy - sx).abs() > 1e-6 * ratio
            || shear_x.abs() > 1e-6 * ratio
            || shear_y.abs() > 1e-6 * ratio
        {
            return None;
        }
        let ours = &self.geometry;
        let mut scale = ours.scale * ratio;
        let grid_origin = to_view(ours.frame_origin);
        let corner_at = |origin: (f64, f64), scale| {
            (
                origin.0 + ours.window[0] as f64 * scale,
                origin.1 + ours.window[1] as f64 * scale,
            )
        };
        let same_scale = (scale - full.scale).abs() <= 1e-6 * full.scale
            && (ours.pitch_um - full.pitch_um).abs() <= 1e-6 * full.pitch_um
            && ours.full_pitch_um == full.full_pitch_um;
        let phase = (grid_origin.0 - full.frame_origin.0)
            .abs()
            .max((grid_origin.1 - full.frame_origin.1).abs());
        let mut corner = corner_at(grid_origin, scale);
        let (w, h) = (ours.window[2] as f64, ours.window[3] as f64);
        if geometry.field.draft {
            if !self.base && scale > geometry.scale * (1.0 + 1e-6) {
                return None;
            }
            // At the same pitch, put the cached grain on the grid a fresh
            // render will use. Its origin can round differently after a pan.
            if same_scale && phase <= 0.5 * (ratio + 1.0) + 1e-5 {
                scale = full.scale;
                corner = corner_at(full.frame_origin, full.scale);
            }
            let [x0, y0, x1, y1] = view.drawn_rect();
            // A whole-frame base can clamp its rounded edge even when
            // zoomed in far enough for that edge to span a screen pixel.
            let slack = if self.base { scale.max(1.0) } else { 1.0 };
            if corner.0 > x0 + slack
                || corner.1 > y0 + slack
                || corner.0 + w * scale < x1 - slack
                || corner.1 + h * scale < y1 - slack
            {
                return None;
            }
        } else {
            // Reuse only the same grid (including its phase for grain),
            // and require the entire window, including its blur margin.
            let [x, y, width, height] = geometry.window;
            let [left, top, old_width, old_height] = ours.window;
            if !same_scale
                || ours.size != geometry.size
                || phase > 1e-5
                || left > x
                || top > y
                || left + old_width < x + width
                || top + old_height < y + height
            {
                return None;
            }
            scale = geometry.scale;
            corner = corner_at(geometry.frame_origin, geometry.scale);
        }
        Some([
            2.0,
            scale as f32,
            corner.0 as f32,
            corner.1 as f32,
            w as f32,
            h as f32,
            0.0,
            0.0,
        ])
    }
}

/// What a film output was rendered from: the film's settings and window,
/// the pass before the film and the planes it drew. A plane's texture is
/// never written after it is made, so its ID identifies the exact input
/// without keeping the texture alive after its own cache evicts it.
#[derive(PartialEq)]
struct FilmInput {
    scene: FilmInputScene,
    draws: Vec<(u64, DrawPlacement, Option<[f32; 9]>)>,
}

#[derive(PartialEq)]
struct FilmInputScene {
    key: u64,
    seed: u32,
    content: u64,
    origin: (usize, usize),
    size: (usize, usize),
    pitch: (u64, u64),
    before: ComposeView,
}

impl FilmInput {
    fn new(view: &ComposeView, draws: &[TileDraw<'_>], geometry: &FilmGeometry) -> Self {
        let before = before_film_view(view, geometry);
        Self {
            scene: FilmInputScene {
                key: geometry.field.key,
                seed: geometry.field.seed,
                content: geometry.field.content,
                origin: (geometry.window[0], geometry.window[1]),
                size: (geometry.window[2], geometry.window[3]),
                pitch: (
                    geometry.pitch_um.to_bits(),
                    geometry.full_pitch_um.to_bits(),
                ),
                // What only the pass after the film reads does not change
                // the film's input.
                before: ComposeView {
                    lut: None,
                    curves: None,
                    grading: None,
                    ..before
                },
            },
            draws: draws
                .iter()
                .map(|draw| (draw.plane.id, draw.placement, draw.correction))
                .collect(),
        }
    }

    // Under cache pressure, retries can restage the same source tiles onto
    // fresh textures. The live view's content generation identifies edits
    // to those tiles; placement and correction still identify what was drawn.
    fn same_layout(&self, next: &Self) -> bool {
        self.scene == next.scene
            && self.draws.len() == next.draws.len()
            && self.draws.iter().zip(&next.draws).all(
                |((_, at, correction), (_, next_at, next_correction))| {
                    (at, correction) == (next_at, next_correction)
                },
            )
    }
}

/// How the last film frame went.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilmStats {
    pub path: FilmPath,
    /// The film window, pixels.
    pub window: (usize, usize),
    /// How many times coarser than full quality the film rendered: 1, or
    /// more in a draft (`FilmField::draft`). A draft that could reuse the
    /// full-quality output (only a slider after the film moved) does, at 1.
    pub draft: usize,
    /// Submitting the film's input pass (zero when its last output was reused).
    pub before: Duration,
    /// Preparing and submitting the film, including any input readback or
    /// coverage wait (zero on reuse). Not the GPU's execution time.
    pub film: Duration,
    /// A kept output was reused rather than running the film again.
    pub reused: bool,
    /// Film input pixels no drawn plane covered, so the film read black
    /// there. Zero when the caller draws everything [`film_reach`] names.
    pub uncovered: usize,
    /// Uploading its output and composing the frame from it.
    pub after: Duration,
}

/// The film over `view`, if it has a film look the installed renderer
/// can render and any of its frame is drawn.
pub(super) fn film_view(view: &ComposeView) -> Option<(FilmGeometry, Arc<dyn FilmRenderer>)> {
    let field = view.vignettes.film_field()?;
    let renderer = film_renderer()?;
    let geometry = FilmGeometry::new(
        field,
        view.stored_per_screen(),
        Some(view.drawn_rect()),
        renderer.as_ref(),
    )?;
    Some((geometry, renderer))
}

/// The full-quality film over `view` when `geometry` is a draft.
fn full_quality(
    view: &ComposeView,
    geometry: &FilmGeometry,
    renderer: &dyn FilmRenderer,
) -> Option<FilmGeometry> {
    (geometry.draft > 1)
        .then(|| {
            FilmGeometry::full_quality(
                geometry.field,
                view.stored_per_screen(),
                Some(view.drawn_rect()),
                renderer,
            )
        })
        .flatten()
}

/// The stored pixels the film over `view` reads, `[x0, y0, x1, y1]`: its
/// window with the look's margin, which reaches past what is drawn because
/// the film blurs. A caller must draw planes over all of it, or the film
/// reads black at the edges ([`FilmStats::uncovered`]). `None` without a
/// film look the installed renderer can render.
pub fn film_reach(view: &ComposeView) -> Option<[f64; 4]> {
    let (geometry, renderer) = film_view(view)?;
    // A draft reads what the settled frame will, so the same tiles serve
    // both; its coarser pixels can reach a pixel or two further.
    let full = full_quality(view, &geometry, renderer.as_ref());
    [Some(geometry), full]
        .into_iter()
        .flatten()
        .filter_map(|geometry| window_reach(view, &geometry))
        .reduce(|a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        })
}

/// The stored pixels `geometry`'s window reads.
fn window_reach(view: &ComposeView, geometry: &FilmGeometry) -> Option<[f64; 4]> {
    let before = before_film_view(view, geometry);
    let (width, height) = (f64::from(before.width), f64::from(before.height));
    // The window's edge, sampled: a warp can bend it.
    const STEPS: u32 = 16;
    let mut reach = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for step in 0..=STEPS {
        let t = f64::from(step) / f64::from(STEPS);
        for point in [
            (width * t, 0.0),
            (width * t, height),
            (0.0, height * t),
            (width, height * t),
        ] {
            if let Some((x, y)) = before.screen_to_stored.apply(point) {
                reach = [
                    reach[0].min(x),
                    reach[1].min(y),
                    reach[2].max(x),
                    reach[3].max(y),
                ];
            }
        }
    }
    (reach[0] <= reach[2] && reach[1] <= reach[3]).then_some(reach)
}

/// The view of the film window's pixels for the pass before the film: one
/// pixel per film pixel, at the frame's place.
fn before_film_view(view: &ComposeView, geometry: &FilmGeometry) -> ComposeView {
    let (x, y) = geometry.drawn_centre(0, 0);
    let half = 0.5 * geometry.scale;
    ComposeView {
        width: geometry.window[2] as u32,
        height: geometry.window[3] as u32,
        screen_to_stored: view.screen_to_stored.after([
            geometry.scale,
            0.0,
            0.0,
            geometry.scale,
            x - half,
            y - half,
        ]),
        clip: None,
        vignettes: before_film(&view.vignettes),
        ..*view
    }
}

/// The view of the pass after the film: the LUT reads the film's display
/// values.
fn after_film_view(view: &ComposeView) -> ComposeView {
    ComposeView {
        lut: lut_after_film(view.lut),
        ..*view
    }
}

/// The film's input and output kept on the GPU (#336): the pass that turns
/// the pass before the film into film-gpu's input, and the buffers, kept
/// from frame to frame and replaced only by bigger ones.
pub(super) struct FilmGpuPath {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
    output_pipeline: wgpu::ComputePipeline,
    input: Option<wgpu::Buffer>,
    output: Option<wgpu::Buffer>,
    /// The uncovered pixels' count, and a copy of it to read.
    counter: wgpu::Buffer,
    count: wgpu::Buffer,
}

impl FilmGpuPath {
    /// `None` where the device cannot build the compute pass.
    fn new(device: &wgpu::Device) -> Option<Self> {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let storage = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: false },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("film input"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                storage(1),
                storage(2),
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("film input"),
            source: wgpu::ShaderSource::Wgsl(include_str!("film_input.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("film input"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("film input"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("film_input_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let output_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("film preview output"),
            source: wgpu::ShaderSource::Wgsl(include_str!("film_output.wgsl").into()),
        });
        let output_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("film preview output"),
            layout: None,
            module: &output_shader,
            entry_point: Some("film_output_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let small = |label, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: 4,
                usage,
                mapped_at_creation: false,
            })
        };
        let counter = small(
            "film uncovered pixels",
            wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
        );
        let count = small(
            "film uncovered pixels readback",
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        );
        if let Some(error) = pollster::block_on(scope.pop()) {
            eprintln!("viewport-renderer: the film's input stays on the CPU: {error}");
            return None;
        }
        Some(Self {
            layout,
            pipeline,
            output_pipeline,
            input: None,
            output: None,
            counter,
            count,
        })
    }
}

/// `kept`, or a new buffer when it is smaller than `size`.
fn kept_buffer<'a>(
    device: &wgpu::Device,
    kept: &'a mut Option<wgpu::Buffer>,
    label: &str,
    size: u64,
    usage: wgpu::BufferUsages,
) -> &'a wgpu::Buffer {
    if kept.as_ref().is_none_or(|buffer| buffer.size() < size) {
        *kept = None;
        *kept = Some(device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage,
            mapped_at_creation: false,
        }));
    }
    kept.as_ref().expect("just made")
}

/// Threads for the film's CPU-side copies: a 13-megapixel window has
/// 200 MB to convert each way.
fn copy_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get().min(8))
}

impl TiledCompositor {
    /// Reads back the pass before the film (RGBA32F) as the film's RGB
    /// input, with the number of pixels no plane covered (alpha 0), in row
    /// bands on several threads straight from the mapped buffer.
    fn read_film_input(&self, pass: &wgpu::Texture) -> Result<(Vec<f32>, usize), RenderError> {
        let (width, height) = (pass.width() as usize, pass.height() as usize);
        self.with_mapped_texture(pass, 16, |mapped, padded| {
            let mut rgb = vec![0.0_f32; width * height * 3];
            let band = height.div_ceil(copy_threads()).max(1);
            let uncovered = std::thread::scope(|scope| {
                let workers: Vec<_> = rgb
                    .chunks_mut(band * width * 3)
                    .enumerate()
                    .map(|(index, out)| {
                        scope.spawn(move || {
                            let mut uncovered = 0;
                            for (y, out) in (index * band..).zip(out.chunks_exact_mut(width * 3)) {
                                let row = &mapped[y * padded..y * padded + width * 16];
                                let texels = bytemuck::cast_slice::<u8, f32>(row).chunks_exact(4);
                                for (texel, out) in texels.zip(out.chunks_exact_mut(3)) {
                                    out.copy_from_slice(&texel[..3]);
                                    // The pass writes alpha 1 wherever a
                                    // plane covers the pixel.
                                    uncovered += usize::from(texel[3] == 0.0);
                                }
                            }
                            uncovered
                        })
                    })
                    .collect();
                workers
                    .into_iter()
                    .map(|worker| worker.join().expect("film input band"))
                    .sum()
            });
            (rgb, uncovered)
        })
    }

    /// Uploads the film's RGB output as an RGBA16F plane, each row band
    /// converted and written on its own thread.
    fn upload_film_output(&self, rgb: &[f32], width: usize, height: usize) -> wgpu::TextureView {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("film output"),
            size: wgpu::Extent3d {
                width: width as u32,
                height: height as u32,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        in_bands(height, copy_threads(), |rows| {
            let texels: Vec<u16> = rgb[rows.start * width * 3..rows.end * width * 3]
                .chunks_exact(3)
                .flat_map(|rgb| [rgb[0], rgb[1], rgb[2], 1.0])
                .map(|value| half::f16::from_f32(value).to_bits())
                .collect();
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: rows.start as u32,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(&texels),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width as u32 * 8),
                    rows_per_image: Some(rows.len() as u32),
                },
                wgpu::Extent3d {
                    width: width as u32,
                    height: rows.len() as u32,
                    depth_or_array_layers: 1,
                },
            );
            Vec::<()>::new()
        });
        texture.create_view(&wgpu::TextureViewDescriptor::default())
    }

    /// The film over `pass` (the pass before the film) without leaving the
    /// GPU: `pass` becomes film-gpu's input buffer, the film renders into
    /// an f32 output buffer, and that is converted into the preview plane. Returns
    /// the plane and the pixels no plane covered; `Ok(None)` when the
    /// device or the renderer cannot, so the caller copies through the
    /// CPU.
    fn film_on_gpu(
        &self,
        pass: &wgpu::Texture,
        geometry: &FilmGeometry,
        renderer: &dyn FilmRenderer,
        cancelled: Option<&dyn Fn() -> bool>,
    ) -> FilmGpuResult {
        if cancelled.is_some_and(|check| check()) {
            return Ok(None);
        }
        let Some(path) = self
            .film_gpu
            .get_or_init(|| FilmGpuPath::new(&self.device).map(std::sync::Mutex::new))
        else {
            return Ok(None);
        };
        let mut path = path
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (width, height) = (pass.width(), pass.height());
        let FilmGpuPath {
            layout,
            pipeline,
            output_pipeline,
            input: kept_input,
            output: kept_output,
            counter,
            count,
        } = &mut *path;
        let storage = wgpu::BufferUsages::STORAGE;
        let input_size = u64::from(width) * u64::from(height) * 16;
        // A window whose buffers the device cannot bind goes through the
        // CPU (film-gpu then renders it in tiles): binding one would fail
        // validation, which panics outside an error scope.
        let limits = self.device.limits();
        let limit = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size);
        if input_size > limit {
            *kept_input = None;
            *kept_output = None;
            return Ok(None);
        }
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let input = kept_buffer(&self.device, kept_input, "film input", input_size, storage);
        let output = kept_buffer(
            &self.device,
            kept_output,
            "film output",
            input_size,
            storage,
        );
        let view = pass.create_view(&wgpu::TextureViewDescriptor::default());
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("film input"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: input.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: counter.as_entire_binding(),
                },
            ],
        });
        if let Some(error) = pollster::block_on(scope.pop()) {
            eprintln!("viewport-renderer: the film goes through the CPU: {error}");
            *kept_input = None;
            *kept_output = None;
            return Ok(None);
        }
        let submission_index = {
            let mut pending = self.pending();
            let encoder = self.encoder(&mut pending);
            encoder.clear_buffer(counter, 0, None);
            {
                let mut compute = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("film input"),
                    timestamp_writes: None,
                });
                compute.set_pipeline(pipeline);
                compute.set_bind_group(0, &group, &[]);
                compute.dispatch_workgroups(width.div_ceil(16), height.div_ceil(16), 1);
            }
            encoder.copy_buffer_to_buffer(counter, 0, count, 0, 4);
            self.submit(&mut pending)
        };
        // Only the input pass produces the coverage count. Read it before
        // submitting the film so a settled window doesn't block the UI.
        let slice = count.slice(..);
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index,
                timeout: None,
            })
            .map_err(|error| RenderError::Poll(error.to_string()))?;
        receiver
            .recv()
            .map_err(|error| RenderError::Poll(error.to_string()))?
            .map_err(|error| RenderError::Poll(error.to_string()))?;
        let bytes = slice.get_mapped_range().expect("mapped");
        let uncovered = u32::from_le_bytes(bytes[..4].try_into().expect("4 bytes")) as usize;
        drop(bytes);
        count.unmap();

        let request = geometry.gpu_request(
            self.id,
            input,
            width as usize * 4,
            output,
            width as usize * 4,
        );
        let rendered = if let Some(cancelled) = cancelled {
            renderer.render_on_gpu_interruptible(&self.device, &self.queue, &request, cancelled)
        } else {
            renderer
                .render_on_gpu(&self.device, &self.queue, &request)
                .map(|()| true)
        };
        match rendered {
            Ok(true) if !cancelled.is_some_and(|check| check()) => {}
            Ok(_) => return Ok(None),
            Err(FilmError::Refused(_)) => return Ok(None),
            Err(error) => {
                eprintln!("viewport-renderer: film could not render: {error}");
                return Ok(None);
            }
        }
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("film output"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let output_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("film preview output"),
            layout: &output_pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: output.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
            ],
        });
        {
            let mut pending = self.pending();
            {
                let mut compute =
                    self.encoder(&mut pending)
                        .begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some("film preview output"),
                            timestamp_writes: None,
                        });
                compute.set_pipeline(output_pipeline);
                compute.set_bind_group(0, &output_group, &[]);
                compute.dispatch_workgroups(width.div_ceil(16), height.div_ceil(16), 1);
            }
            self.submit(&mut pending);
        }
        Ok(Some((view, uncovered)))
    }

    /// Enables bounded background Film work for a compositor sharing the
    /// queue with a live UI. Offline and readback callers stay synchronous.
    pub fn enable_interactive_film(self: &Arc<Self>) {
        self.interactive_film.get_or_init(|| Arc::downgrade(self));
    }

    pub fn film_job_pending(&self) -> bool {
        self.film_job
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// Whether a retry for this scope can wait without staging the same
    /// source tiles again. A moved view or new edit must still compose.
    pub fn film_job_running(&self, scope: u64) -> bool {
        self.film_job
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|job| job.scope == scope && !job.worker.is_finished())
    }

    /// How the last frame with a film look went.
    pub fn film_stats(&self) -> Option<FilmStats> {
        *self
            .film_stats
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Keeps only one view's last output for a view stepped away from
    /// (#526), under the film cache cap, and stops its film job.
    pub fn park_film(&self, scope: u64) {
        self.film_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .park(scope);
        self.cancel_film_job(scope);
    }

    /// For a parked view shown again under the same film edits: its kept
    /// output, if the cache still has it, is its last output again, outside
    /// the cap (see [`Self::park_film`]).
    pub fn unpark_film(&self, scope: u64) {
        self.film_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .unpark(scope);
    }

    /// Drops the outputs of one view without disturbing other panes.
    pub fn clear_film_cache(&self, scope: u64) {
        self.film_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .invalidate(scope, None);
        self.cancel_film_job(scope);
    }

    fn cancel_film_job(&self, scope: u64) {
        if let Some(job) = self
            .film_job
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            && job.scope == scope
        {
            job.cancel.store(true, Ordering::Release);
        }
    }

    /// Sets the film output cap instead of the one from physical RAM (tests
    /// of a small machine). Each view's last output stays outside it.
    #[doc(hidden)]
    pub fn set_film_cache_cap(&self, bytes: u64) {
        self.film_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .set_cap(bytes);
    }

    /// Bytes of film output textures retained across all visible panes.
    pub fn film_cache_bytes(&self) -> u64 {
        self.film_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .bytes()
    }

    /// Whether gestures already have a whole-frame output for this view.
    pub fn has_film_base(&self, scope: u64) -> bool {
        self.film_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entries()
            .iter()
            .any(|output| output.scope == scope && output.base)
    }

    /// The source plane scale the view's whole-frame output was rendered
    /// from, if it has one.
    pub fn film_base_scale(&self, scope: u64) -> Option<f64> {
        self.film_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entries()
            .iter()
            .find(|output| output.scope == scope && output.base)
            .map(|output| output.source_scale)
    }

    /// Keeps a Fit output for later gestures without presenting a frame or
    /// replacing the visible view's last output. Only the direct GPU path
    /// is used: warming must not pay for a CPU round trip.
    pub fn warm_film_base(
        &self,
        view: &ComposeView,
        draw: TileDraw<'_>,
        scope: u64,
    ) -> Result<(), RenderError> {
        let Some((geometry, renderer)) = film_view(view) else {
            return Ok(());
        };
        let [x, y, width, height] = geometry.window;
        if geometry.field.draft || (x, y) != (0, 0) || (width, height) != geometry.size {
            return Ok(());
        }
        let mut cache = self
            .film_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let look = FilmLook::new(view, &geometry);
        if cache
            .entries()
            .iter()
            .any(|output| output.scope == scope && output.base && output.look == look)
            || !cache.fits(super::rgba16f_bytes(width as u32, height as u32))
        {
            return Ok(());
        }
        let draws = std::slice::from_ref(&draw);
        let pass = self.compose_pass(
            &before_film_view(view, &geometry),
            draws,
            false,
            Some(FilmPass::Before),
        )?;
        if let Some((plane, 0)) = self.film_on_gpu(&pass, &geometry, renderer.as_ref(), None)? {
            cache.insert(FilmOutput {
                scope,
                retained: true,
                base: true,
                last: false,
                source_scale: draw.placement.level_scale,
                input: FilmInput::new(view, draws, &geometry),
                look,
                screen_to_stored: view.screen_to_stored,
                geometry,
                uncovered: 0,
                path: FilmPath::Gpu,
                plane,
            });
        }
        Ok(())
    }

    pub(super) fn compose_film(
        &self,
        view: &ComposeView,
        draws: &[TileDraw<'_>],
        readable: bool,
        geometry: &FilmGeometry,
        renderer: Arc<dyn FilmRenderer>,
        policy: FilmCachePolicy,
    ) -> Result<Arc<wgpu::Texture>, RenderError> {
        let started = Instant::now();
        let mut cache = self
            .film_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let look = FilmLook::new(view, geometry);
        cache.invalidate(policy.scope, Some(&look));
        if !policy.enabled {
            cache.keep_last_only(policy.scope);
        }
        let retain = policy.enabled && !geometry.field.draft && policy.retain;
        let input = FilmInput::new(view, draws, geometry);
        let full = full_quality(view, geometry, renderer.as_ref());
        let full_input = full.map(|full| FilmInput::new(view, draws, &full));
        let entries = || {
            cache
                .entries()
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, output)| output.scope == policy.scope)
        };
        let exact_full = entries().find_map(|(index, output)| {
            if output.retained && output.input == input {
                Some((index, geometry.uniform(), *geometry))
            } else if full_input.as_ref() == Some(&output.input) {
                full.map(|full| (index, full.uniform(), full))
            } else {
                None
            }
        });
        let placed = || {
            if geometry.field.draft && !policy.moving {
                return None;
            }
            entries()
                .filter(|(_, output)| output.retained)
                .filter(|(_, output)| {
                    geometry.field.draft || output.source_scale == policy.source_scale
                })
                // A low-level caller can change the input planes in place
                // without a scope or a new content generation.
                .filter(|(_, output)| {
                    policy.scope != 0
                        || (output.input.scene.before != input.scene.before
                            && (!geometry.field.draft
                                || output.screen_to_stored != view.screen_to_stored))
                })
                .filter_map(|(index, output)| {
                    let uniform =
                        output.placed(view, geometry, full.as_ref().unwrap_or(geometry))?;
                    Some((index, uniform, output.geometry))
                })
                .min_by(|a, b| a.1[1].total_cmp(&b.1[1]))
        };
        let exact_other = || {
            entries()
                .find(|(_, output)| output.input == input)
                .map(|(i, _)| (i, geometry.uniform(), *geometry))
        };
        let found = exact_full.or_else(placed).or_else(exact_other);
        let found = found.map(|(index, uniform, shown)| {
            let output = cache.touch(index);
            (
                output.path,
                output.uncovered,
                output.plane.clone(),
                uniform,
                shown,
            )
        });
        let reused = found.is_some();
        let mut job = self.film_job.lock().unwrap_or_else(PoisonError::into_inner);
        let mut finished = None;
        if let Some(active) = job.as_ref() {
            let matches = active.scope == policy.scope
                && (active.input == input
                    || (policy.scope != 0
                        && !active.retain
                        && !retain
                        && active.input.same_layout(&input)))
                && !active.cancel.load(Ordering::Acquire);
            if active.scope == policy.scope && !matches {
                active.cancel.store(true, Ordering::Release);
            }
            match active.result.try_recv() {
                Ok(result) => {
                    job.take();
                    if matches {
                        finished = Some(result?);
                    }
                }
                Err(mpsc::TryRecvError::Empty) if found.is_none() => {
                    return Err(RenderError::FilmPending);
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    job.take();
                    return Err(RenderError::Validation(
                        "the Film worker disconnected".into(),
                    ));
                }
            }
        }
        let mut before = Duration::ZERO;
        let mut film = Duration::ZERO;
        let (path, uncovered, plane, uniform, geometry) = match found {
            Some(found) => found,
            None => {
                let background = self
                    .interactive_film
                    .get()
                    .and_then(std::sync::Weak::upgrade)
                    .filter(|_| {
                        policy.enabled
                            && !readable
                            && !geometry.field.draft
                            && renderer.can_interrupt_gpu()
                    })
                    .filter(|_| geometry.window[2] * geometry.window[3] >= 2_000_000);
                let compose_input = || {
                    self.compose_pass(
                        &before_film_view(view, geometry),
                        draws,
                        false,
                        Some(FilmPass::Before),
                    )
                };
                let mut input_pass = None;
                let read;
                let on_gpu = match finished {
                    Some(output) => {
                        read = Instant::now();
                        output
                    }
                    None => {
                        let pass = compose_input()?;
                        read = Instant::now();
                        if let Some(compositor) = background {
                            let cancel = Arc::new(AtomicBool::new(false));
                            let worker_cancel = Arc::clone(&cancel);
                            let (send, result) = mpsc::sync_channel(1);
                            let geometry = *geometry;
                            let worker = std::thread::Builder::new()
                                .name("film-settle".into())
                                .spawn(move || {
                                    let output = compositor.film_on_gpu(
                                        &pass,
                                        &geometry,
                                        renderer.as_ref(),
                                        Some(&|| worker_cancel.load(Ordering::Acquire)),
                                    );
                                    let _ = send.send(output);
                                })
                                .map_err(|error| {
                                    RenderError::Validation(format!(
                                        "could not start Film worker: {error}"
                                    ))
                                })?;
                            *job = Some(FilmJob {
                                scope: policy.scope,
                                input,
                                retain,
                                cancel,
                                result,
                                worker,
                            });
                            return Err(RenderError::FilmPending);
                        }
                        let output = self.film_on_gpu(&pass, geometry, renderer.as_ref(), None)?;
                        input_pass = Some(pass);
                        output
                    }
                };
                before = read - started;
                let (plane, uncovered, path) = match on_gpu {
                    Some((plane, uncovered)) => (plane, uncovered, FilmPath::Gpu),
                    None => {
                        // Through the CPU: film-gpu in tiles of its own, or
                        // film-model.
                        let pass = input_pass.map_or_else(compose_input, Ok)?;
                        let (rgb, uncovered) = self.read_film_input(&pass)?;
                        let (output, path) = match render_film(
                            renderer.as_ref(),
                            Some((&self.device, &self.queue)),
                            &geometry.request(&rgb),
                        ) {
                            Ok(output) => output,
                            Err(_) => return self.compose_pass(view, draws, readable, None),
                        };
                        drop(rgb);
                        let plane = self.upload_film_output(
                            &output,
                            geometry.window[2],
                            geometry.window[3],
                        );
                        (plane, uncovered, path)
                    }
                };
                film = read.elapsed();
                let retained = retain && uncovered == 0;
                let [x, y, width, height] = geometry.window;
                cache.insert(FilmOutput {
                    scope: policy.scope,
                    retained,
                    base: retained && (x, y) == (0, 0) && (width, height) == geometry.size,
                    last: true,
                    source_scale: policy.source_scale,
                    input,
                    look,
                    screen_to_stored: view.screen_to_stored,
                    geometry: *geometry,
                    uncovered,
                    path,
                    plane: plane.clone(),
                });
                (path, uncovered, plane, geometry.uniform(), *geometry)
            }
        };
        let filmed = Instant::now();
        let frame = self.compose_pass(
            &after_film_view(view),
            draws,
            readable,
            Some(FilmPass::After {
                uniform,
                plane: &plane,
            }),
        )?;
        *self
            .film_stats
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(FilmStats {
            path,
            window: (geometry.window[2], geometry.window[3]),
            draft: geometry.draft,
            before,
            film,
            reused,
            uncovered,
            after: filmed.elapsed(),
        });
        Ok(frame)
    }
}

/// Runs `rows` of `height` in bands on up to `threads` threads, in order.
fn in_bands<T: Send>(
    height: usize,
    threads: usize,
    rows: impl Fn(std::ops::Range<usize>) -> Vec<T> + Sync,
) -> Vec<T> {
    let threads = threads.clamp(1, height.max(1));
    if threads == 1 {
        return rows(0..height);
    }
    let band = height.div_ceil(threads);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..height)
            .step_by(band)
            .map(|top| {
                let rows = &rows;
                scope.spawn(move || rows(top..(top + band).min(height)))
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("CPU film band"))
            .collect()
    })
}

/// [`super::compose_reference_parallel`] with a film look: the CPU twin of
/// [`TiledCompositor::compose_film`], with the film on the CPU. `None`
/// when the film fails, so the frame composes without it.
pub(super) fn compose_reference_film(
    view: &ComposeView,
    planes: &[ReferencePlane<'_>],
    geometry: &FilmGeometry,
    renderer: &dyn FilmRenderer,
    threads: usize,
) -> Option<Vec<u8>> {
    let before = before_film_view(view, geometry);
    let tone = view.tone.prepare_for(view.tone_curve);
    let width = before.width as usize;
    let input: Vec<f32> = in_bands(before.height as usize, threads, |rows| {
        let mut out = Vec::with_capacity(rows.len() * width * 3);
        for y in rows {
            for x in 0..width {
                let centre = (x as f64 + 0.5, y as f64 + 0.5);
                let adjusted = reference_linear(&before, planes, x as u32, y as u32).map_or(
                    [0.0; 3],
                    |linear| {
                        before_film_at(
                            linear,
                            view.exposure_scale,
                            &tone,
                            &before.vignettes,
                            before.screen_to_stored.apply(centre),
                            view.profile.as_ref(),
                        )
                        .0
                    },
                );
                out.extend_from_slice(&adjusted);
            }
        }
        out
    });
    let film = renderer.render_cpu(&geometry.request(&input)).ok()?;
    let after = after_film_view(view);
    let lut = after.lut.and_then(|lut| lut.prepare(view.tone_curve));
    let curves = view.curves.map(|curves| curves.table());
    let grading = view.grading.map(|grading| grading.prepare());
    let grain = view.grain_plans();
    Some(in_bands(view.height as usize, threads, |rows| {
        let mut out = Vec::with_capacity(rows.len() * view.width as usize * 4);
        for y in rows {
            for x in 0..view.width {
                let centre = (f64::from(x) + 0.5, y as f64 + 0.5);
                let linear = if view.clips(centre) {
                    None
                } else {
                    reference_linear(view, planes, x, y as u32)
                };
                let Some(linear) = linear else {
                    out.extend_from_slice(&LETTERBOX);
                    continue;
                };
                let stored = view.screen_to_stored.apply(centre);
                let scene = match (view.vignettes.lens, stored) {
                    (Some(lens), Some(stored)) => lens.apply(linear, stored),
                    _ => linear,
                }
                .map(|channel| channel * view.exposure_scale);
                let grain = grain
                    .as_ref()
                    .map(|grain| grain.at(|| view.screen_to_stored.scale_at(centre)));
                let rgb = after_film_at(
                    geometry.sample(&film, centre),
                    lut.as_ref(),
                    curves.as_ref(),
                    grading.as_ref(),
                    &view.vignettes,
                    PixelAt {
                        stored,
                        frame: centre,
                    },
                    grain.as_ref(),
                    scene,
                );
                out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
        }
        out
    }))
}
