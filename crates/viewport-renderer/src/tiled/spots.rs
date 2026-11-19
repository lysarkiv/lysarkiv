//! Spot removal (#131) on the GPU: healing or cloning a spot on one level,
//! blending patches over planes, and the visualise-spots overlay. The CPU
//! twin is image-domain's `spots` module (and `apply_spot_visualise`).

use std::sync::Arc;

use bytemuck::{Pod, Zeroable, cast_slice};
use image_domain::{LevelSpot, PixelBounds, SpotMode};

use super::{TILE_FORMAT, TilePlane, TiledCompositor, begin_pass, render_pipeline_targets};
use crate::histogram::SpotVisualise;
use crate::texture_pool::TextureKey;
use crate::{OUTPUT_FORMAT, RenderError};

/// One part of an assembled plane: `(plane, from, to, size)`, see
/// [`TiledCompositor::assemble_plane`].
pub type PlanePart<'a> = (&'a TilePlane, (u32, u32), (u32, u32), (u32, u32));

/// The boundary differences' format: one texel per boundary sample.
const RING_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;

/// A plane covering level pixels from `origin`, read clamped to itself: a
/// spot's destination or source surroundings, cut to the level's frame (or
/// the whole level).
#[derive(Clone, Copy, Debug)]
pub struct SpotContext<'a> {
    pub plane: &'a TilePlane,
    pub origin: (i32, i32),
}

/// A healed or cloned spot on one level: RGB and opacity over its bounds.
#[derive(Debug)]
pub struct SpotPatchPlane {
    plane: TilePlane,
    bounds: PixelBounds,
}

impl SpotPatchPlane {
    pub const fn bounds(&self) -> PixelBounds {
        self.bounds
    }

    pub const fn plane(&self) -> &TilePlane {
        &self.plane
    }

    pub const fn bytes(&self) -> u64 {
        self.plane.bytes()
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SpotUniform {
    centre: [f32; 2],
    source: [f32; 2],
    radius: f32,
    feather: f32,
    opacity: f32,
    mode: u32,
    dest_origin: [i32; 2],
    dest_size: [i32; 2],
    source_origin: [i32; 2],
    source_size: [i32; 2],
    patch_origin: [i32; 2],
    ring_count: u32,
    padding: u32,
}

/// The spot passes' pipelines.
pub(super) struct SpotPipelines {
    layout: wgpu::BindGroupLayout,
    ring: wgpu::RenderPipeline,
    patch: wgpu::RenderPipeline,
    blend: wgpu::RenderPipeline,
    visualise: wgpu::RenderPipeline,
    /// Bound as the ring by the ring pass and a clone, which never read it.
    no_ring: wgpu::TextureView,
}

impl SpotPipelines {
    pub(super) fn new(
        device: &wgpu::Device,
        uniform_layout: &wgpu::BindGroupLayout,
        plane_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("spot contexts and ring"),
            entries: &[texture(0), texture(1), texture(2)],
        });
        let target = |format: wgpu::TextureFormat| Some(wgpu::ColorTargetState::from(format));
        let source = include_str!("../spots.wgsl");
        let ring = render_pipeline_targets(
            device,
            "spot ring",
            source,
            "ring_main",
            &[Some(uniform_layout), Some(&layout)],
            &[target(RING_FORMAT)],
        );
        let patch = render_pipeline_targets(
            device,
            "spot patch",
            source,
            "patch_main",
            &[Some(uniform_layout), Some(&layout)],
            &[target(TILE_FORMAT)],
        );
        let blend = render_pipeline_targets(
            device,
            "spot blend",
            include_str!("../spot_blend.wgsl"),
            "fragment_main",
            &[Some(uniform_layout), Some(plane_layout)],
            &[Some(wgpu::ColorTargetState {
                format: TILE_FORMAT,
                blend: Some(wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::SrcAlpha,
                        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::Zero,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                }),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        );
        let visualise = render_pipeline_targets(
            device,
            "visualise spots",
            include_str!("../spot_visualise.wgsl"),
            "fragment_main",
            &[Some(uniform_layout), Some(plane_layout)],
            &[target(OUTPUT_FORMAT)],
        );
        let no_ring = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("no spot ring"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: RING_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            layout,
            ring,
            patch,
            blend,
            visualise,
            no_ring,
        }
    }
}

fn view(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

impl TiledCompositor {
    /// Heals or clones `spot` on its level, reading the destination's
    /// surroundings from `dest` and the source's from `source` (both before
    /// any spot), into a patch over [`LevelSpot::patch_bounds`]; `None`
    /// when the spot has no pixels. Recorded like a stage run.
    pub fn spot_patch(
        &self,
        spot: &LevelSpot,
        dest: SpotContext<'_>,
        source: SpotContext<'_>,
    ) -> Option<SpotPatchPlane> {
        let bounds = spot.patch_bounds();
        if bounds.is_empty() {
            return None;
        }
        let heal = spot.mode == SpotMode::Heal;
        let ring_count = if heal { spot.ring_samples() } else { 0 };
        let size = |plane: &TilePlane| [plane.width() as i32, plane.height() as i32];
        let uniform = SpotUniform {
            centre: [spot.centre.0, spot.centre.1],
            source: [spot.source.0, spot.source.1],
            radius: spot.radius,
            feather: spot.feather,
            opacity: spot.opacity,
            mode: spot.mode.code(),
            dest_origin: [dest.origin.0, dest.origin.1],
            dest_size: size(dest.plane),
            source_origin: [source.origin.0, source.origin.1],
            source_size: size(source.plane),
            patch_origin: [bounds.x0, bounds.y0],
            ring_count,
            padding: 0,
        };
        let parameters = self.parameters("spot", cast_slice(&[uniform]));
        let (dest_view, source_view) = (view(&dest.plane.texture), view(&source.plane.texture));
        let group = |ring: &wgpu::TextureView| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("spot contexts"),
                layout: &self.spots.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&dest_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&source_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(ring),
                    },
                ],
            })
        };
        let ring = heal.then(|| {
            view(&self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("spot ring"),
                size: wgpu::Extent3d {
                    width: ring_count,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: RING_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            }))
        });
        let texture = self.create_plane_texture(bounds.width(), bounds.height(), true);
        let target = view(&texture);
        {
            let mut pending = self.pending();
            let encoder = self.encoder(&mut pending);
            if let Some(ring) = &ring {
                let inputs = group(&self.spots.no_ring);
                let mut pass = begin_pass(encoder, ring, wgpu::Color::TRANSPARENT);
                pass.set_pipeline(&self.spots.ring);
                pass.set_bind_group(0, &parameters, &[]);
                pass.set_bind_group(1, &inputs, &[]);
                pass.draw(0..3, 0..1);
            }
            {
                let inputs = group(ring.as_ref().unwrap_or(&self.spots.no_ring));
                let mut pass = begin_pass(encoder, &target, wgpu::Color::TRANSPARENT);
                pass.set_pipeline(&self.spots.patch);
                pass.set_bind_group(0, &parameters, &[]);
                pass.set_bind_group(1, &inputs, &[]);
                pass.draw(0..3, 0..1);
            }
            self.recorded_run(&mut pending);
        }
        Some(SpotPatchPlane {
            plane: self.plane_from(texture, bounds.width(), bounds.height()),
            bounds,
        })
    }

    /// A copy of `input`, whose texel `(0, 0)` is level pixel `origin`, with
    /// `patches` blended over it in order. Recorded like a stage run.
    pub fn apply_spots(
        &self,
        input: &TilePlane,
        origin: (i32, i32),
        patches: &[&SpotPatchPlane],
    ) -> TilePlane {
        let (width, height) = (input.width, input.height);
        let texture = self.create_plane_texture(width, height, true);
        let extent = PixelBounds {
            x0: origin.0,
            y0: origin.1,
            x1: origin.0 + width as i32,
            y1: origin.1 + height as i32,
        };
        let draws: Vec<_> = patches
            .iter()
            .filter_map(|patch| {
                let overlap = patch.bounds.intersect(&extent);
                if overlap.is_empty() {
                    return None;
                }
                let offset = [patch.bounds.x0 - origin.0, patch.bounds.y0 - origin.1, 0, 0];
                Some((
                    self.parameters("spot blend offset", cast_slice(&offset)),
                    patch,
                    overlap,
                ))
            })
            .collect();
        {
            let mut pending = self.pending();
            let encoder = self.encoder(&mut pending);
            encoder.copy_texture_to_texture(
                input.texture.as_image_copy(),
                texture.as_image_copy(),
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            if !draws.is_empty() {
                let target = view(&texture);
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("spot blend"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &target,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.spots.blend);
                for (parameters, patch, overlap) in &draws {
                    pass.set_scissor_rect(
                        (overlap.x0 - origin.0) as u32,
                        (overlap.y0 - origin.1) as u32,
                        overlap.width(),
                        overlap.height(),
                    );
                    pass.set_bind_group(0, parameters, &[]);
                    pass.set_bind_group(1, &patch.plane.bind_group, &[]);
                    pass.draw(0..3, 0..1);
                }
            }
            self.recorded_run(&mut pending);
        }
        self.plane_from(texture, width, height)
    }

    /// A `width` × `height` plane assembled from parts of others: each
    /// `(plane, from, to, size)` copies `size` texels at `from` in `plane`
    /// to `to`. A spot's surroundings on a tiled level are assembled from
    /// the tiles' cores. Texels no part covers are undefined.
    pub fn assemble_plane(&self, width: u32, height: u32, parts: &[PlanePart<'_>]) -> TilePlane {
        let texture = self.create_plane_texture(width, height, false);
        {
            let mut pending = self.pending();
            let encoder = self.encoder(&mut pending);
            for (plane, from, to, size) in parts {
                if size.0 == 0 || size.1 == 0 {
                    continue;
                }
                encoder.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &plane.texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: from.0,
                            y: from.1,
                            z: 0,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: to.0,
                            y: to.1,
                            z: 0,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::Extent3d {
                        width: size.0,
                        height: size.1,
                        depth_or_array_layers: 1,
                    },
                );
            }
            self.recorded_run(&mut pending);
        }
        self.plane_from(texture, width, height)
    }

    /// The composed `frame` as visualise spots shows it (#131), into a
    /// frame from the pool.
    pub fn spot_visualise(
        &self,
        frame: &wgpu::Texture,
        visualise: SpotVisualise,
        readable: bool,
    ) -> Result<Arc<wgpu::Texture>, RenderError> {
        let parameters = self.parameters("visualise spots gain", cast_slice(&visualise.uniform()));
        let frame_view = view(frame);
        let input = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("visualise spots frame"),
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
            "Develop viewport frame visualising spots",
        )?;
        let target = view(&output);
        let mut pending = self.pending();
        {
            let mut pass = begin_pass(self.encoder(&mut pending), &target, wgpu::Color::BLACK);
            pass.set_pipeline(&self.spots.visualise);
            pass.set_bind_group(0, &parameters, &[]);
            pass.set_bind_group(1, &input, &[]);
            pass.draw(0..3, 0..1);
        }
        self.submit(&mut pending);
        Ok(output)
    }
}
