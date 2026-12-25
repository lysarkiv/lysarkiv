use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::mpsc;

use half::f16;
use wgpu::util::DeviceExt;

use super::cpu::{Algorithm, BAND_GAINS, Frame};

pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub name: String,
    layout: wgpu::BindGroupLayout,
    bilateral: wgpu::RenderPipeline,
    nlm: wgpu::RenderPipeline,
    prepare: wgpu::RenderPipeline,
    wavelet: wgpu::RenderPipeline,
    finish: wgpu::RenderPipeline,
    scratch: RefCell<HashMap<(u32, u32), [Plane; 4]>>,
}

pub struct Plane {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub width: u32,
    pub height: u32,
}

pub struct Timing<'a> {
    pub queries: &'a wgpu::QuerySet,
    pub count: Cell<u32>,
}

impl Timing<'_> {
    fn stamp(&self) -> wgpu::RenderPassTimestampWrites<'_> {
        let index = self.count.get();
        self.count.set(index + 2);
        wgpu::RenderPassTimestampWrites {
            query_set: self.queries,
            beginning_of_pass_write_index: Some(index),
            end_of_pass_write_index: Some(index + 1),
        }
    }
}

impl Gpu {
    pub fn new() -> Self {
        pollster::block_on(async {
            let instance =
                wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions::default())
                .await
                .expect("NR evaluation requires a GPU adapter");
            let name = format!("{:?}", adapter.get_info());
            let timing = wgpu::Features::TIMESTAMP_QUERY;
            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    label: Some("NR evaluation"),
                    required_features: adapter.features() & timing,
                    ..Default::default()
                })
                .await
                .expect("NR evaluation device");
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("NR evaluation inputs"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    texture_binding(1),
                    texture_binding(2),
                    texture_binding(3),
                ],
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("NR evaluation"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("NR candidates"),
                source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("candidates.wgsl"))),
            });
            let pipeline = |entry: &str, bands: bool| {
                let target = |format| {
                    Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })
                };
                let targets = if bands {
                    vec![target(wgpu::TextureFormat::Rgba32Float); 2]
                } else {
                    vec![target(wgpu::TextureFormat::Rgba16Float)]
                };
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(entry),
                    layout: Some(&pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("vertex_main"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some(entry),
                        compilation_options: Default::default(),
                        targets: &targets,
                    }),
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    multiview_mask: None,
                    cache: None,
                })
            };
            Self {
                bilateral: pipeline("bilateral", false),
                nlm: pipeline("nlm", false),
                prepare: pipeline("prepare", true),
                wavelet: pipeline("wavelet", true),
                finish: pipeline("finish", false),
                layout,
                device,
                queue,
                name,
                scratch: RefCell::new(HashMap::new()),
            }
        })
    }

    fn plane(&self, width: u32, height: u32, format: wgpu::TextureFormat) -> Plane {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("NR plane"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        Plane {
            texture,
            view,
            width,
            height,
        }
    }

    pub fn upload(&self, frame: &Frame) -> Plane {
        let plane = self.plane(
            frame.width as u32,
            frame.height as u32,
            wgpu::TextureFormat::Rgba16Float,
        );
        let packed = viewport_renderer::pack_rgba16f(&frame.rgb);
        self.queue.write_texture(
            plane.texture.as_image_copy(),
            bytemuck::cast_slice(&packed),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(plane.width * 8),
                rows_per_image: Some(plane.height),
            },
            plane.texture.size(),
        );
        plane
    }

    /// Same fullscreen-triangle, RGBA16F tile boundary as the real spatial
    /// stage. Wavelet intermediates use RGBA32F so shrinkage is not half-rounded.
    pub fn record(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        input: &Plane,
        algorithm: Algorithm,
        sigma: [f32; 3],
        strength: f32,
        timing: Option<&Timing<'_>>,
    ) -> Plane {
        let output = self.plane(input.width, input.height, wgpu::TextureFormat::Rgba16Float);
        if matches!(algorithm, Algorithm::Wavelet) {
            // Like the spatial stage's intermediate pool, reuse scratch in
            // queue order. Otherwise a 50 MP batch retains gigabytes of
            // temporaries and benchmarks allocation pressure, not the filter.
            let mut scratch = self.scratch.borrow_mut();
            let bands = scratch
                .entry((input.width, input.height))
                .or_insert_with(|| {
                    std::array::from_fn(|_| {
                        self.plane(input.width, input.height, wgpu::TextureFormat::Rgba32Float)
                    })
                });
            let mut current = 0;
            self.pass(
                encoder,
                &self.prepare,
                input,
                [&input.view; 2],
                &[&bands[current].view, &bands[current + 1].view],
                [sigma[0], sigma[1], sigma[2], strength, 0.0, 0.0, 0.0, 0.0],
                timing,
            );
            for (level, gain) in BAND_GAINS.into_iter().enumerate() {
                let next = 2 - current;
                self.pass(
                    encoder,
                    &self.wavelet,
                    input,
                    [&bands[current].view, &bands[current + 1].view],
                    &[&bands[next].view, &bands[next + 1].view],
                    [
                        sigma[0],
                        sigma[1],
                        sigma[2],
                        strength,
                        (1 << level) as f32,
                        gain,
                        0.0,
                        0.0,
                    ],
                    timing,
                );
                current = next;
            }
            self.pass(
                encoder,
                &self.finish,
                input,
                [&bands[current].view, &bands[current + 1].view],
                &[&output.view],
                [0.0; 8],
                timing,
            );
        } else {
            let pipeline = match algorithm {
                Algorithm::Bilateral => &self.bilateral,
                Algorithm::Nlm => &self.nlm,
                Algorithm::Wavelet => unreachable!(),
            };
            self.pass(
                encoder,
                pipeline,
                input,
                [&input.view; 2],
                &[&output.view],
                [sigma[0], sigma[1], sigma[2], strength, 0.0, 0.0, 0.0, 0.0],
                timing,
            );
        }
        output
    }

    #[allow(clippy::too_many_arguments)]
    fn pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::RenderPipeline,
        input: &Plane,
        bands: [&wgpu::TextureView; 2],
        targets: &[&wgpu::TextureView],
        params: [f32; 8],
        timing: Option<&Timing<'_>>,
    ) {
        let buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("NR params"),
                contents: bytemuck::cast_slice(&params),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("NR inputs"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&input.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(bands[0]),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(bands[1]),
                },
            ],
        });
        let attachments: Vec<_> = targets
            .iter()
            .map(|view| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })
            })
            .collect();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("NR candidate"),
            color_attachments: &attachments,
            timestamp_writes: timing.map(Timing::stamp),
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }

    pub fn wait(&self) {
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("NR GPU idle");
    }

    pub fn apply(
        &self,
        frame: &Frame,
        algorithm: Algorithm,
        sigma: [f32; 3],
        strength: f32,
    ) -> Frame {
        let input = self.upload(frame);
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let output = self.record(&mut encoder, &input, algorithm, sigma, strength, None);
        self.queue.submit([encoder.finish()]);
        self.read(&output)
    }

    pub fn read(&self, plane: &Plane) -> Frame {
        let stride = (plane.width * 8).div_ceil(256) * 256;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("NR readback"),
            size: u64::from(stride) * u64::from(plane.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            plane.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: Some(plane.height),
                },
            },
            plane.texture.size(),
        );
        self.queue.submit([encoder.finish()]);
        let (send, receive) = mpsc::sync_channel(1);
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                send.send(result).expect("NR map receiver")
            });
        self.wait();
        receive.recv().expect("NR map callback").expect("NR map");
        let bytes = buffer
            .slice(..)
            .get_mapped_range()
            .expect("NR mapped range");
        let rgb = bytes
            .chunks_exact(stride as usize)
            .flat_map(|row| {
                row[..plane.width as usize * 8].chunks_exact(8).map(|p| {
                    std::array::from_fn(|c| {
                        f16::from_bits(u16::from_le_bytes([p[c * 2], p[c * 2 + 1]])).to_f32()
                    })
                })
            })
            .collect();
        Frame {
            width: plane.width as usize,
            height: plane.height as usize,
            rgb,
        }
    }
}

fn texture_binding(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}
