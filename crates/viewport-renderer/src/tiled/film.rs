//! The film stage (#479) in the compositor: the final pass in two passes
//! around the film (see [`crate::film`]). The first composes the film
//! window's pixels up to the tone and colour controls into a float
//! target, read back for the film (film-gpu on this device, or the CPU);
//! the second is the whole final pass with the film's output in place of
//! the display step.

use std::sync::Arc;
use std::time::{Duration, Instant};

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

/// The last film outputs: the last at full quality and the last draft.
/// One is reused as it is while the film's input and settings stay the
/// same (a slider after the film: LUT, curves, grading, grain). While the
/// view moves, a draft can show the full-quality output moved and scaled
/// instead (see [`FilmOutput::placed`]).
#[derive(Default)]
pub(super) struct FilmCache {
    full: Option<FilmOutput>,
    draft: Option<FilmOutput>,
}

pub(super) struct FilmOutput {
    input: FilmInput,
    /// The look it renders: the film's settings and the pass before it,
    /// wherever the view is.
    look: FilmLook,
    /// The view's screen → stored map.
    screen_to_stored: Option<[f64; 6]>,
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
    /// This output placed in `view` for the draft `geometry` (while the
    /// view moves; a small one drafts at full quality), as the
    /// uniform of the pass after the film: when it shows the same look,
    /// only moved and scaled (a pan or a zoom), covers all that is drawn,
    /// and its pixels on screen are no bigger than the draft's would be.
    /// A draft then shows it at once instead of rendering (#336).
    fn placed(&self, view: &ComposeView, geometry: &FilmGeometry) -> Option<[f32; 8]> {
        if !geometry.field.draft || self.look != FilmLook::new(view, geometry) {
            return None;
        }
        let [a, b, c, d, e, f] = self.screen_to_stored?;
        let [na, nb, nc, nd, ne, nf] = view.screen_to_stored.affine()?;
        // Only a moved view: with the view where it was, the draft is for
        // something else (a dragged control, a tile developed again),
        // which only a new render shows.
        if [a, b, c, d, e, f] == [na, nb, nc, nd, ne, nf] {
            return None;
        }
        let det = na * nd - nb * nc;
        if det.abs() < 1e-12 {
            return None;
        }
        // This output's screen → the view's screen.
        let to_view = |(x, y): (f64, f64)| {
            let (sx, sy) = (a * x + b * y + e - ne, c * x + d * y + f - nf);
            ((nd * sx - nb * sy) / det, (na * sy - nc * sx) / det)
        };
        let (ox, oy) = to_view((0.0, 0.0));
        let (xx, xy) = to_view((1.0, 0.0));
        let (yx, yy) = to_view((0.0, 1.0));
        let (sx, shear_x, shear_y, sy) = (xx - ox, xy - oy, yx - ox, yy - oy);
        let ratio = sx.abs().max(1e-12);
        if sx <= 0.0
            || (sy - sx).abs() > 1e-6 * ratio
            || shear_x.abs() > 1e-6 * ratio
            || shear_y.abs() > 1e-6 * ratio
        {
            return None;
        }
        let ours = &self.geometry;
        let scale = ours.scale * ratio;
        if scale > geometry.scale * (1.0 + 1e-6) {
            return None;
        }
        let corner = to_view((
            ours.frame_origin.0 + ours.window[0] as f64 * ours.scale,
            ours.frame_origin.1 + ours.window[1] as f64 * ours.scale,
        ));
        let (w, h) = (ours.window[2] as f64, ours.window[3] as f64);
        let [x0, y0, x1, y1] = view.drawn_rect();
        // A pixel's slack: frames round to whole pixels.
        let covers = corner.0 <= x0 + 1.0
            && corner.1 <= y0 + 1.0
            && corner.0 + w * scale >= x1 - 1.0
            && corner.1 + h * scale >= y1 - 1.0;
        covers.then_some([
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
/// never written after it is made, and the cache holds it, so the same
/// textures with the same view give the same input without reading it
/// back. Equal inputs from other planes (a tile developed again) render
/// again.
#[derive(PartialEq)]
struct FilmInput {
    key: u64,
    seed: u32,
    origin: (usize, usize),
    size: (usize, usize),
    pitch: (u64, u64),
    before: ComposeView,
    draws: Vec<(wgpu::Texture, DrawPlacement, Option<[f32; 9]>)>,
}

impl FilmInput {
    fn new(view: &ComposeView, draws: &[TileDraw<'_>], geometry: &FilmGeometry) -> Self {
        let before = before_film_view(view, geometry);
        Self {
            key: geometry.field.key,
            seed: geometry.field.seed,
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
            draws: draws
                .iter()
                .map(|draw| (draw.plane.texture.clone(), draw.placement, draw.correction))
                .collect(),
        }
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
    /// Composing and reading back the film's input (zero when its last
    /// output was reused).
    pub before: Duration,
    /// The film itself (zero when its last output was reused).
    pub film: Duration,
    /// The last output was reused: nothing before the film changed.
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

    /// Uploads the film's RGB output as an RGBA32F plane, each row band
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
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        in_bands(height, copy_threads(), |rows| {
            let texels: Vec<f32> = rgb[rows.start * width * 3..rows.end * width * 3]
                .chunks_exact(3)
                .flat_map(|rgb| [rgb[0], rgb[1], rgb[2], 1.0])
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
                    bytes_per_row: Some(width as u32 * 16),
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
    /// an output buffer, and that is copied into the output plane. Returns
    /// the plane and the pixels no plane covered; `Ok(None)` when the
    /// device or the renderer cannot, so the caller copies through the
    /// CPU.
    fn film_on_gpu(
        &self,
        pass: &wgpu::Texture,
        geometry: &FilmGeometry,
        renderer: &dyn FilmRenderer,
    ) -> Result<Option<(wgpu::TextureView, usize)>, FilmError> {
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
            input: kept_input,
            output: kept_output,
            counter,
            count,
        } = &mut *path;
        let storage = wgpu::BufferUsages::STORAGE;
        // Rows padded for the copy into the output plane.
        let output_row = (width * 16).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let input_size = u64::from(width) * u64::from(height) * 16;
        let output_size = u64::from(output_row) * u64::from(height);
        // A window whose buffers the device cannot bind goes through the
        // CPU (film-gpu then renders it in tiles): binding one would fail
        // validation, which panics outside an error scope.
        let limits = self.device.limits();
        let limit = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size);
        if input_size.max(output_size) > limit {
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
            output_size,
            storage | wgpu::BufferUsages::COPY_SRC,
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
        {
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
            self.submit(&mut pending);
        }
        let request = geometry.gpu_request(
            self.id,
            input,
            width as usize * 4,
            output,
            output_row as usize / 4,
        );
        match renderer.render_on_gpu(&self.device, &self.queue, &request) {
            Ok(()) => {}
            Err(FilmError::Refused(_)) => return Ok(None),
            Err(error) => return Err(error),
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
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        {
            let mut pending = self.pending();
            self.encoder(&mut pending).copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo {
                    buffer: output,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(output_row),
                        rows_per_image: Some(height),
                    },
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                texture.size(),
            );
            self.submit(&mut pending);
        }
        // Waits for the film, as the copy through the CPU does.
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        count
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        let mapped = self
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .ok()
            .and_then(|_| receiver.recv().ok())
            .is_some_and(|result| result.is_ok());
        let uncovered = if mapped {
            let bytes = count.slice(..).get_mapped_range().expect("mapped");
            let value = u32::from_le_bytes(bytes[..4].try_into().expect("4 bytes"));
            drop(bytes);
            count.unmap();
            value as usize
        } else {
            0
        };
        Ok(Some((
            texture.create_view(&wgpu::TextureViewDescriptor::default()),
            uncovered,
        )))
    }

    /// How the last frame with a film look went.
    pub fn film_stats(&self) -> Option<FilmStats> {
        *self
            .film_stats
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn compose_film(
        &self,
        view: &ComposeView,
        draws: &[TileDraw<'_>],
        readable: bool,
        geometry: &FilmGeometry,
        renderer: &dyn FilmRenderer,
    ) -> Result<Arc<wgpu::Texture>, RenderError> {
        let started = Instant::now();
        let mut cache = self
            .film_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let cache = &mut *cache;
        // A draft first looks for the full-quality output: a slider after
        // the film leaves it as it was.
        let mut wanted: Vec<FilmGeometry> =
            full_quality(view, geometry, renderer).into_iter().collect();
        wanted.push(*geometry);
        let exact = wanted.iter().find_map(|wanted| {
            let input = FilmInput::new(view, draws, wanted);
            [cache.full.as_ref(), cache.draft.as_ref()]
                .into_iter()
                .flatten()
                .find(|output| output.input == input)
                .map(|output| (output, wanted.uniform(), *wanted))
        });
        // While the view moves, the full-quality output moved and scaled,
        // when it covers the view and is no coarser than a draft.
        let placed = || {
            let output = cache.full.as_ref()?;
            let uniform = output.placed(view, geometry)?;
            Some((output, uniform, output.geometry))
        };
        let found = exact.or_else(placed).map(|(output, uniform, shown)| {
            (
                output.path,
                output.uncovered,
                output.plane.clone(),
                uniform,
                shown,
            )
        });
        let reused = found.is_some();
        let mut before = Duration::ZERO;
        let mut film = Duration::ZERO;
        let (path, uncovered, plane, uniform, geometry) = match found {
            Some(found) => found,
            None => {
                let slot = if geometry.draft > 1 {
                    &mut cache.draft
                } else {
                    &mut cache.full
                };
                *slot = None;
                let pass = self.compose_pass(
                    &before_film_view(view, geometry),
                    draws,
                    false,
                    Some(FilmPass::Before),
                )?;
                let read = Instant::now();
                before = read - started;
                let on_gpu = match self.film_on_gpu(&pass, geometry, renderer) {
                    Ok(on_gpu) => on_gpu,
                    // A look that cannot render shows without its film.
                    Err(_) => return self.compose_pass(view, draws, readable, None),
                };
                let (plane, uncovered, path) = match on_gpu {
                    Some((plane, uncovered)) => (plane, uncovered, FilmPath::Gpu),
                    None => {
                        // Through the CPU: film-gpu in tiles of its own, or
                        // film-model.
                        let (rgb, uncovered) = self.read_film_input(&pass)?;
                        let (output, path) = match render_film(
                            renderer,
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
                drop(pass);
                film = read.elapsed();
                *slot = Some(FilmOutput {
                    input: FilmInput::new(view, draws, geometry),
                    look: FilmLook::new(view, geometry),
                    screen_to_stored: view.screen_to_stored.affine(),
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
    let tone = view.tone.prepare();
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
