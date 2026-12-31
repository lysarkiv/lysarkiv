mod brush_layers;
pub mod film;
mod histogram;
mod pass_timing;
mod reference;
mod texture_pool;
mod tiled;
mod unroll;

use std::fmt;
#[cfg(feature = "diagnostics")]
use std::time::{Duration, Instant};

use bytemuck::cast_slice;
use image_domain::{
    Dimensions, FrameIdentity, FrameRequest, ProcessVersion, ToneCurve, WorkingLinearRgb,
};
use wgpu::util::DeviceExt;

pub use histogram::{
    ClippingOverlay, HISTOGRAM_BINS, Histogram, SpotVisualise, apply_clipping_overlay,
    apply_spot_visualise, clipping_overlay_rgb8, histogram_reference, luminance_code,
};
pub use reference::{
    PixelAt, display_rgb, display_rgb_in, display_rgb8, final_pass_at_rgb8, final_pass_at_rgb8_in,
    final_pass_rgb8, final_pass_rgb8_in, linear_stage, linear_to_srgb, quantize, render_reference,
};
pub use texture_pool::{TextureKey, TexturePool, TexturePoolStats};
pub use tiled::{
    ClarityTexture, ComposeView, DrawPlacement, FRAME_POOL_BYTES, MAX_SUPERSAMPLES,
    PendingHistogram, ReferencePlane, SPATIAL_SCRATCH_POOL_BYTES, STAGE_RUNS_PER_SUBMIT,
    SpotContext, SpotPatchPlane, TILE_BYTES_PER_PIXEL, TILE_FORMAT, TILE_FORMAT_LABEL, TileDraw,
    TilePlane, TiledCompositor, compose_reference, compose_reference_parallel, pack_rgba16f,
    rgba16f_bytes, supersample_factor,
};

const SOURCE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
const OUTPUT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const PARAMETER_BYTES: usize = 144 + 4 * image_domain::COLOUR_UNIFORM_LEN;
const SOURCE_USAGE: wgpu::TextureUsages =
    wgpu::TextureUsages::COPY_DST.union(wgpu::TextureUsages::TEXTURE_BINDING);
pub const SOURCE_FORMAT_LABEL: &str = "RGBA32Float (16 bytes/pixel)";

macro_rules! check_scopes {
    ($device:expr, $validation:expr, $out_of_memory:expr) => {{
        $device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| RenderError::Poll(error.to_string()))?;
        if let Some(error) = pollster::block_on($validation.pop()) {
            Err(RenderError::Validation(error.to_string()))
        } else if let Some(error) = pollster::block_on($out_of_memory.pop()) {
            Err(RenderError::OutOfMemory(error.to_string()))
        } else {
            Ok(())
        }
    }};
}

pub struct UploadedSource {
    texture: wgpu::Texture,
    dimensions: Dimensions,
}

impl UploadedSource {
    pub const fn dimensions(&self) -> Dimensions {
        self.dimensions
    }
}

pub struct RenderedFrame {
    pub identity: FrameIdentity,
    pub dimensions: Dimensions,
    pub texture: wgpu::Texture,
}

#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceUploadStage {
    PackingRgba32Float,
    UploadingToDevice,
}

#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SourceUploadDiagnostics {
    pub rgba32f_packing: Duration,
    pub host_upload_through_device_completion: Duration,
    pub estimated_bytes: u64,
}

#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RenderDiagnostics {
    pub host_wall_clock_through_device_completion: Duration,
}

pub struct ViewportRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    bind_group_layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    maximum_texture_dimension_2d: u32,
}

impl ViewportRenderer {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> Result<Self, RenderError> {
        validate_source_format(&device)?;
        let out_of_memory_scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("RAW exposure viewport shader"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(include_str!("display.wgsl"), include_str!("viewport.wgsl")).into(),
            ),
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("RAW viewport source and parameters"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("RAW viewport pipeline layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("RAW viewport render pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fragment_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(OUTPUT_FORMAT.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("RAW viewport frame parameters"),
            contents: &[0; PARAMETER_BYTES],
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let maximum_texture_dimension_2d = device.limits().max_texture_dimension_2d;
        check_scopes!(&device, validation_scope, out_of_memory_scope)?;

        Ok(Self {
            device,
            queue,
            bind_group_layout,
            pipeline,
            uniform,
            maximum_texture_dimension_2d,
        })
    }

    pub const fn maximum_texture_dimension_2d(&self) -> u32 {
        self.maximum_texture_dimension_2d
    }

    pub fn upload_source(&self, image: &WorkingLinearRgb) -> Result<UploadedSource, RenderError> {
        let dimensions =
            fit_source_dimensions(image.dimensions(), self.maximum_texture_dimension_2d)?;
        self.validate_dimensions(dimensions)?;
        let packed = pack_source(image, dimensions)?;
        self.upload_packed(dimensions, &packed)
    }

    #[cfg(feature = "diagnostics")]
    pub fn upload_source_with_diagnostics(
        &self,
        image: &WorkingLinearRgb,
        mut stage_changed: impl FnMut(SourceUploadStage),
    ) -> Result<(UploadedSource, SourceUploadDiagnostics), RenderError> {
        let dimensions =
            fit_source_dimensions(image.dimensions(), self.maximum_texture_dimension_2d)?;
        self.validate_dimensions(dimensions)?;
        stage_changed(SourceUploadStage::PackingRgba32Float);
        let packing_started = Instant::now();
        let packed = pack_source(image, dimensions)?;
        let rgba32f_packing = packing_started.elapsed();

        stage_changed(SourceUploadStage::UploadingToDevice);
        let upload_started = Instant::now();
        let source = self.upload_packed(dimensions, &packed)?;
        let host_upload_through_device_completion = upload_started.elapsed();
        let estimated_bytes = estimated_source_bytes(dimensions)?;
        Ok((
            source,
            SourceUploadDiagnostics {
                rgba32f_packing,
                host_upload_through_device_completion,
                estimated_bytes,
            },
        ))
    }

    fn upload_packed(
        &self,
        dimensions: Dimensions,
        packed: &[[f32; 4]],
    ) -> Result<UploadedSource, RenderError> {
        let out_of_memory_scope = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation_scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let extent = extent(dimensions);
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("retained scene-linear RAW source"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SOURCE_FORMAT,
            usage: SOURCE_USAGE,
            view_formats: &[],
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            cast_slice(packed),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(dimensions.width() * 16),
                rows_per_image: Some(dimensions.height()),
            },
            extent,
        );
        self.queue.submit([]);
        check_scopes!(&self.device, validation_scope, out_of_memory_scope)?;

        Ok(UploadedSource {
            texture,
            dimensions,
        })
    }

    pub fn render(
        &self,
        source: &UploadedSource,
        request: FrameRequest,
    ) -> Result<RenderedFrame, RenderError> {
        if request.source_dimensions() != source.dimensions {
            return Err(RenderError::SourceDimensionsMismatch {
                uploaded: source.dimensions,
                requested: request.source_dimensions(),
            });
        }
        self.validate_dimensions(request.output_dimensions())?;
        let out_of_memory_scope = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation_scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        self.queue
            .write_buffer(&self.uniform, 0, &parameter_bytes(request));

        let texture = self.create_output(request.output_dimensions(), false);
        self.encode(source, request, &texture);
        check_scopes!(&self.device, validation_scope, out_of_memory_scope)?;
        Ok(RenderedFrame {
            identity: request.identity(),
            dimensions: request.output_dimensions(),
            texture,
        })
    }

    #[cfg(feature = "diagnostics")]
    pub fn render_with_diagnostics(
        &self,
        source: &UploadedSource,
        request: FrameRequest,
    ) -> Result<(RenderedFrame, RenderDiagnostics), RenderError> {
        let started = Instant::now();
        let frame = self.render(source, request)?;
        Ok((
            frame,
            RenderDiagnostics {
                host_wall_clock_through_device_completion: started.elapsed(),
            },
        ))
    }

    fn encode(&self, source: &UploadedSource, request: FrameRequest, output: &wgpu::Texture) {
        let source_view = source
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let output_view = output.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("RAW viewport frame resources"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&source_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.uniform.as_entire_binding(),
                },
            ],
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("RAW viewport frame commands"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("RAW exposure and display pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &output_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 14.0 / 255.0,
                            g: 15.0 / 255.0,
                            b: 13.0 / 255.0,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([encoder.finish()]);
        let _ = request;
    }

    fn create_output(&self, dimensions: Dimensions, copy_src: bool) -> wgpu::Texture {
        let mut usage =
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        if copy_src {
            usage |= wgpu::TextureUsages::COPY_SRC;
        }
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("immutable Slint viewport result"),
            size: extent(dimensions),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: OUTPUT_FORMAT,
            usage,
            view_formats: &[],
        })
    }

    fn validate_dimensions(&self, dimensions: Dimensions) -> Result<(), RenderError> {
        if dimensions.width() > self.maximum_texture_dimension_2d
            || dimensions.height() > self.maximum_texture_dimension_2d
        {
            return Err(RenderError::DimensionsExceedDevice {
                dimensions,
                maximum: self.maximum_texture_dimension_2d,
            });
        }
        Ok(())
    }

    #[cfg(test)]
    fn render_for_readback(
        &self,
        source: &UploadedSource,
        request: FrameRequest,
    ) -> Result<wgpu::Texture, RenderError> {
        if request.source_dimensions() != source.dimensions {
            return Err(RenderError::SourceDimensionsMismatch {
                uploaded: source.dimensions,
                requested: request.source_dimensions(),
            });
        }
        self.queue
            .write_buffer(&self.uniform, 0, &parameter_bytes(request));
        let output = self.create_output(request.output_dimensions(), true);
        self.encode(source, request, &output);
        Ok(output)
    }
}

fn fit_source_dimensions(source: Dimensions, maximum: u32) -> Result<Dimensions, RenderError> {
    if source.width() <= maximum && source.height() <= maximum {
        return Ok(source);
    }

    let (width, height) = if source.width() >= source.height() {
        (
            maximum,
            u32::try_from(
                u64::from(source.height()) * u64::from(maximum) / u64::from(source.width()),
            )
            .map_err(|_| RenderError::Domain(image_domain::DomainError::DimensionsTooLarge))?
            .max(1),
        )
    } else {
        (
            u32::try_from(
                u64::from(source.width()) * u64::from(maximum) / u64::from(source.height()),
            )
            .map_err(|_| RenderError::Domain(image_domain::DomainError::DimensionsTooLarge))?
            .max(1),
            maximum,
        )
    };
    Dimensions::new(width, height).map_err(RenderError::Domain)
}

fn pack_source(
    image: &WorkingLinearRgb,
    packed_dimensions: Dimensions,
) -> Result<Vec<[f32; 4]>, RenderError> {
    let pixel_count = packed_dimensions
        .pixel_count()
        .map_err(RenderError::Domain)?;
    let mut packed = Vec::new();
    packed
        .try_reserve_exact(pixel_count)
        .map_err(|_| RenderError::Allocation {
            bytes: pixel_count.saturating_mul(16),
        })?;
    let source = image.dimensions();
    if packed_dimensions == source {
        packed.extend(image.pixels().iter().copied().map(pack_pixel));
        return Ok(packed);
    }

    for target_y in 0..packed_dimensions.height() {
        let source_y = nearest_source_index(target_y, source.height(), packed_dimensions.height());
        for target_x in 0..packed_dimensions.width() {
            let source_x =
                nearest_source_index(target_x, source.width(), packed_dimensions.width());
            let pixel =
                image.pixels()[source_y as usize * source.width() as usize + source_x as usize];
            packed.push(pack_pixel(pixel));
        }
    }
    Ok(packed)
}

fn pack_pixel(pixel: [f32; 3]) -> [f32; 4] {
    [pixel[0], pixel[1], pixel[2], 1.0]
}

fn nearest_source_index(target: u32, source_length: u32, target_length: u32) -> u32 {
    let centered = (u64::from(target) * 2 + 1) * u64::from(source_length);
    let index = centered / (u64::from(target_length) * 2);
    index.min(u64::from(source_length - 1)) as u32
}

pub fn estimated_source_bytes(dimensions: Dimensions) -> Result<u64, RenderError> {
    let pixels = dimensions.pixel_count().map_err(RenderError::Domain)?;
    u64::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(16))
        .ok_or(RenderError::Allocation { bytes: usize::MAX })
}

#[cfg(test)]
mod metric_tests {
    use super::*;

    #[test]
    fn rgba32f_source_estimate_is_sixteen_bytes_per_pixel() {
        let dimensions = Dimensions::new(4000, 3000).expect("dimensions");
        assert_eq!(
            estimated_source_bytes(dimensions).expect("estimate"),
            192_000_000
        );
        assert_eq!(SOURCE_FORMAT_LABEL, "RGBA32Float (16 bytes/pixel)");
    }

    #[test]
    fn oversized_source_fits_within_the_device_limit_without_changing_aspect() {
        let source = Dimensions::new(8256, 6192).expect("dimensions");
        assert_eq!(
            fit_source_dimensions(source, 8192).expect("fit"),
            Dimensions::new(8192, 6144).expect("fitted dimensions")
        );
        assert_eq!(
            fit_source_dimensions(source, 16_384).expect("no fit"),
            source
        );
    }

    #[test]
    fn source_fit_uses_deterministic_centered_nearest_samples() {
        let source = Dimensions::new(4, 2).expect("source");
        let image = WorkingLinearRgb::new(
            source,
            (0..8).map(|value| [value as f32, 0.0, 0.0]).collect(),
        )
        .expect("image");
        let packed = pack_source(&image, Dimensions::new(2, 1).expect("target")).expect("pack");
        assert_eq!(packed.len(), 2);
        assert_eq!(packed[0][0], 5.0);
        assert_eq!(packed[1][0], 7.0);
    }

    #[test]
    fn source_fit_preserves_finite_out_of_range_values_exactly() {
        let source = Dimensions::new(4, 2).expect("source");
        let image = WorkingLinearRgb::new(
            source,
            vec![
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
                [2.0, -0.25, f32::MIN_POSITIVE],
                [3.0, 3.0, 3.0],
                [4.0, 4.0, 4.0],
                [-8.0, 64.0, 0.000_001],
                [6.0, 6.0, 6.0],
                [f32::MAX, -f32::MAX, 1.5],
            ],
        )
        .expect("image");

        let packed = pack_source(&image, Dimensions::new(2, 1).expect("target")).expect("pack");
        assert_eq!(
            packed,
            vec![
                [-8.0, 64.0, 0.000_001, 1.0],
                [f32::MAX, -f32::MAX, 1.5, 1.0]
            ]
        );
    }
}

fn validate_source_format(device: &wgpu::Device) -> Result<(), RenderError> {
    let validation_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("RGBA32F source format capability probe"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: SOURCE_FORMAT,
        usage: SOURCE_USAGE,
        view_formats: &[],
    });
    let _view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|error| RenderError::Poll(error.to_string()))?;
    if let Some(error) = pollster::block_on(validation_scope.pop()) {
        return Err(RenderError::UnsupportedSourceFormat {
            format: SOURCE_FORMAT,
            required_usage: SOURCE_USAGE,
            reason: error.to_string(),
        });
    }
    Ok(())
}

fn extent(dimensions: Dimensions) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width: dimensions.width(),
        height: dimensions.height(),
        depth_or_array_layers: 1,
    }
}

/// Evaluates the request's edits under its own process version.
///
/// The match is exhaustive and must stay wildcard-free: a new
/// [`ProcessVersion`] variant fails to compile here until its shader
/// semantics are chosen explicitly, so existing edits never silently pick up
/// a new process. Process 6's spatial stage runs before this pass, on the
/// source (see [`TiledCompositor::apply_spatial`]).
#[deny(clippy::wildcard_enum_match_arm)]
fn parameter_bytes(request: FrameRequest) -> [u8; PARAMETER_BYTES] {
    let edits = request.edits();
    let (exposure_scale, tone, tone_curve) = match edits.process {
        ProcessVersion::V1
        | ProcessVersion::V2
        | ProcessVersion::V3
        | ProcessVersion::V4
        | ProcessVersion::V5
        | ProcessVersion::V6
        | ProcessVersion::V7
        | ProcessVersion::V8
        | ProcessVersion::V9
        | ProcessVersion::V10
        | ProcessVersion::V11
        | ProcessVersion::V12
        | ProcessVersion::V13
        | ProcessVersion::V14
        | ProcessVersion::V15
        | ProcessVersion::V16
        | ProcessVersion::V17
        | ProcessVersion::V18
        | ProcessVersion::V19 => (
            edits.exposure.scale(),
            edits.tone,
            ToneCurve::for_process(edits.process),
        ),
    };
    let curve = tone_curve.map_or([0.0; 8], ToneCurve::uniform);
    let mut bytes = [0_u8; PARAMETER_BYTES];
    let mut values = [0_u32; PARAMETER_BYTES / 4];
    values[..5].copy_from_slice(&[
        request.output_dimensions().width(),
        request.output_dimensions().height(),
        request.source_dimensions().width(),
        request.source_dimensions().height(),
        exposure_scale.to_bits(),
    ]);
    for (slot, value) in values[8..].iter_mut().zip(
        curve
            .into_iter()
            .chain(tone.uniform())
            .chain(tone.black_white.uniform())
            .chain(tone.colour_uniform()),
    ) {
        *slot = value.to_bits();
    }
    for (chunk, value) in bytes.chunks_exact_mut(4).zip(values) {
        chunk.copy_from_slice(&value.to_ne_bytes());
    }
    bytes
}

#[derive(Debug)]
pub enum RenderError {
    Domain(image_domain::DomainError),
    Allocation {
        bytes: usize,
    },
    DimensionsExceedDevice {
        dimensions: Dimensions,
        maximum: u32,
    },
    SourceDimensionsMismatch {
        uploaded: Dimensions,
        requested: Dimensions,
    },
    UnsupportedSourceFormat {
        format: wgpu::TextureFormat,
        required_usage: wgpu::TextureUsages,
        reason: String,
    },
    Poll(String),
    FilmPending,
    Validation(String),
    OutOfMemory(String),
}

impl fmt::Display for RenderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Domain(error) => write!(formatter, "invalid image domain: {error}"),
            Self::Allocation { bytes } => {
                write!(formatter, "could not allocate {bytes} source upload bytes")
            }
            Self::DimensionsExceedDevice {
                dimensions,
                maximum,
            } => write!(
                formatter,
                "image dimensions {}x{} exceed the device's {maximum}-pixel 2D texture limit",
                dimensions.width(),
                dimensions.height()
            ),
            Self::SourceDimensionsMismatch {
                uploaded,
                requested,
            } => write!(
                formatter,
                "render source {}x{} does not match uploaded source {}x{}",
                requested.width(),
                requested.height(),
                uploaded.width(),
                uploaded.height()
            ),
            Self::UnsupportedSourceFormat {
                format,
                required_usage,
                reason,
            } => write!(
                formatter,
                "GPU does not support required {format:?} source texture usages {required_usage:?}: {reason}"
            ),
            Self::Poll(error) => write!(formatter, "GPU wait failed: {error}"),
            Self::FilmPending => {
                write!(formatter, "the interactive film window is still rendering")
            }
            Self::Validation(error) => write!(formatter, "GPU validation failed: {error}"),
            Self::OutOfMemory(error) => write!(formatter, "GPU allocation failed: {error}"),
        }
    }
}

impl std::error::Error for RenderError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Domain(error) => Some(error),
            _ => None,
        }
    }
}

#[cfg(test)]
mod gpu_tests {
    use std::sync::mpsc;

    use image_domain::{
        EditParameters, EditRevision, ExposureEv, FrameIdentity, ImageId, Sequence, ToneAdjustments,
    };

    use super::*;

    #[test]
    fn gpu_preserves_highlight_headroom_and_matches_cpu_reference() {
        let Some((device, queue)) = headless_device() else {
            eprintln!("skipping GPU agreement: no compatible adapter");
            return;
        };
        let renderer = ViewportRenderer::new(device, queue).expect("renderer");
        let dimensions = Dimensions::new(2, 1).expect("dimensions");
        let image =
            WorkingLinearRgb::new(dimensions, vec![[-0.25, 4.0, 0.001], [2.0, 0.125, -1.0]])
                .expect("image");
        let source = renderer.upload_source(&image).expect("upload");
        let cases = [
            (1, -3.0, ProcessVersion::V3),
            (2, 3.0, ProcessVersion::V3),
            (3, -3.0, ProcessVersion::V4),
            (4, 0.0, ProcessVersion::V4),
            (5, 3.0, ProcessVersion::V4),
            (6, 0.0, ProcessVersion::V3),
            (7, 0.0, ProcessVersion::V5),
            (8, -3.0, ProcessVersion::V5),
            (9, 0.0, ProcessVersion::V4),
            (10, 1.0, ProcessVersion::V6),
        ];
        for (sequence, stops, process) in cases {
            let exposure = ExposureEv::new(stops).expect("exposure");
            let mut edits = EditParameters::with_process(process, exposure);
            if sequence >= 6 {
                // The tone controls (#56) under every kind of process.
                edits = edits.with_tone(ToneAdjustments {
                    contrast: 30.0,
                    highlights: -80.0,
                    shadows: 60.0,
                    whites: 25.0,
                    blacks: -20.0,
                    vibrance: 50.0,
                    saturation: -10.0,
                    ..ToneAdjustments::IDENTITY
                });
            }
            if sequence >= 9 {
                // Black & white (#130) before the tone controls.
                edits = edits.with_tone(ToneAdjustments {
                    black_white: image_domain::BlackWhiteFilter::Red.black_white(),
                    ..edits.tone
                });
            }
            let request = FrameRequest::new(
                FrameIdentity::new(
                    ImageId::new(1),
                    EditRevision::new(sequence),
                    Sequence::new(sequence),
                ),
                dimensions,
                dimensions,
                edits,
            )
            .expect("request");
            let texture = renderer
                .render_for_readback(&source, request)
                .expect("render");
            let actual = readback(&renderer.device, &renderer.queue, &texture, dimensions);
            let expected = render_reference(&image, dimensions, edits);
            assert_eq!(actual.len(), expected.len());
            if sequence == 1 {
                assert!(
                    actual[1].abs_diff(188) <= 1,
                    "4.0 scene-linear green at -3 EV should remain recoverable, received {}",
                    actual[1]
                );
            }
            for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
                let tolerance = if index % 4 == 3 { 0 } else { 1 };
                assert!(
                    actual.abs_diff(expected) <= tolerance,
                    "{process} {stops:+} EV channel {index}: expected {expected}, received {actual}"
                );
            }
        }

        fn headless_device() -> Option<(wgpu::Device, wgpu::Queue)> {
            pollster::block_on(async {
                let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
                descriptor.backends = wgpu::Backends::PRIMARY | wgpu::Backends::GL;
                let instance = wgpu::Instance::new(descriptor);
                let adapter = instance
                    .request_adapter(&wgpu::RequestAdapterOptions {
                        power_preference: wgpu::PowerPreference::HighPerformance,
                        force_fallback_adapter: false,
                        compatible_surface: None,
                        apply_limit_buckets: false,
                    })
                    .await
                    .ok()?;
                adapter
                    .request_device(&wgpu::DeviceDescriptor {
                        label: Some("viewport renderer agreement test"),
                        required_features: wgpu::Features::empty(),
                        required_limits: wgpu::Limits::default(),
                        experimental_features: wgpu::ExperimentalFeatures::disabled(),
                        memory_hints: wgpu::MemoryHints::MemoryUsage,
                        trace: wgpu::Trace::Off,
                    })
                    .await
                    .ok()
            })
        }

        fn readback(
            device: &wgpu::Device,
            queue: &wgpu::Queue,
            texture: &wgpu::Texture,
            dimensions: Dimensions,
        ) -> Vec<u8> {
            let unpadded_bytes_per_row = dimensions.width() * 4;
            let padded_bytes_per_row = unpadded_bytes_per_row
                .div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
                * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("viewport agreement readback"),
                size: u64::from(padded_bytes_per_row) * u64::from(dimensions.height()),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("viewport agreement readback commands"),
            });
            encoder.copy_texture_to_buffer(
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
                        bytes_per_row: Some(padded_bytes_per_row),
                        rows_per_image: Some(dimensions.height()),
                    },
                },
                extent(dimensions),
            );
            queue.submit([encoder.finish()]);
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("GPU wait");
            let slice = buffer.slice(..);
            let (sender, receiver) = mpsc::sync_channel(1);
            slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("map wait");
            receiver.recv().expect("map callback").expect("map");
            let mapped = slice.get_mapped_range().expect("mapped range");
            let mut bytes = Vec::with_capacity(
                dimensions
                    .pixel_count()
                    .expect("pixel count")
                    .saturating_mul(4),
            );
            for row in mapped
                .chunks_exact(padded_bytes_per_row as usize)
                .take(dimensions.height() as usize)
            {
                bytes.extend_from_slice(&row[..unpadded_bytes_per_row as usize]);
            }
            drop(mapped);
            buffer.unmap();
            bytes
        }
    }
}
