//! The brush masks' rasters on the GPU (#198, step 5): one
//! `texture_2d_array` whose layers hold the rasters the last frames used,
//! each tagged with its [`RasterKey`]. A frame or a spatial run asks for its
//! masks' keys and gets each one's layer; a key not on the GPU takes an
//! empty layer or the one used longest ago (never one the same request
//! uses) and is uploaded there. Uploads and the copies when the array
//! grows are recorded into the compositor's pending encoder, so they reach
//! the GPU in order with the runs recorded before and after them.
//!
//! While a stroke is painted, each tick's raster is a new key: it replaces
//! the previous tick's layer, one upload of the raster per tick.

use image_domain::{MAX_MASKS, RasterKey};

/// The most layers the array grows to: every mask of a frame, the overlay,
/// and as many again kept for the next frames.
const MAX_LAYERS: u32 = 2 * MAX_MASKS as u32 + 2;

/// Rows of a buffer copied to a texture are aligned to this many bytes.
const ROW_ALIGNMENT: u32 = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;

pub(crate) struct BrushLayers {
    size: (u32, u32),
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    /// Each layer's raster and the request that last used it.
    slots: Vec<Option<(RasterKey, u64)>>,
    requests: u64,
    uploads: u64,
}

impl BrushLayers {
    fn new(device: &wgpu::Device, size: (u32, u32), layers: u32) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("brush mask rasters"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: layers,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = array_view(&texture);
        Self {
            size,
            texture,
            view,
            slots: vec![None; layers as usize],
            requests: 0,
            uploads: 0,
        }
    }

    /// Bytes the array holds on the GPU.
    pub(crate) fn bytes(&self) -> u64 {
        u64::from(self.size.0) * u64::from(self.size.1) * self.slots.len() as u64
    }

    pub(crate) const fn uploads(&self) -> u64 {
        self.uploads
    }
}

/// The view a frame without brush masks binds: one transparent texel.
pub(crate) fn placeholder(device: &wgpu::Device) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("no brush mask rasters"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    array_view(&texture)
}

fn array_view(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("brush mask rasters"),
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..wgpu::TextureViewDescriptor::default()
    })
}

/// The view holding `keys`' rasters and each key's layer, with what
/// changed recorded into `encoder`. `layers` is the compositor's array,
/// replaced when it is too small or of another size.
pub(crate) fn request(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    layers: &mut Option<BrushLayers>,
    keys: &[RasterKey],
) -> (wgpu::TextureView, Vec<u32>) {
    let mut distinct: Vec<RasterKey> = Vec::with_capacity(keys.len());
    for key in keys {
        if !distinct.contains(key) {
            distinct.push(*key);
        }
    }
    let size = distinct.iter().fold((1, 1), |size: (u32, u32), key| {
        (size.0.max(key.size.0), size.1.max(key.size.1))
    });
    let needed = u32::try_from(distinct.len()).unwrap_or(u32::MAX);
    let array = match layers.take() {
        Some(array) if array.size == size && array.slots.len() >= needed as usize => array,
        old => {
            let count = needed.next_power_of_two().min(MAX_LAYERS).max(needed);
            let mut array = BrushLayers::new(device, size, count);
            // Growing keeps what is uploaded.
            if let Some(old) = old.filter(|old| old.size == size) {
                for (index, slot) in old.slots.iter().enumerate() {
                    if slot.is_some() {
                        copy_layer(encoder, &old.texture, &array.texture, index as u32, size);
                        array.slots[index] = *slot;
                    }
                }
                array.requests = old.requests;
                array.uploads = old.uploads;
            }
            array
        }
    };
    let array = layers.insert(array);
    array.requests += 1;
    let request = array.requests;
    let mut placed: Vec<(RasterKey, u32)> = Vec::with_capacity(distinct.len());
    for key in &distinct {
        let index = match array
            .slots
            .iter()
            .position(|slot| slot.is_some_and(|(known, _)| known == *key))
        {
            Some(index) => index,
            None => {
                let index = array
                    .slots
                    .iter()
                    .position(Option::is_none)
                    .or_else(|| {
                        array
                            .slots
                            .iter()
                            .enumerate()
                            .filter(|(_, slot)| slot.is_some_and(|(_, used)| used != request))
                            .min_by_key(|(_, slot)| slot.map_or(0, |(_, used)| used))
                            .map(|(index, _)| index)
                    })
                    .expect("the array holds every key of a request");
                upload(device, encoder, &array.texture, index as u32, key);
                array.uploads += 1;
                index
            }
        };
        array.slots[index] = Some((*key, request));
        placed.push((*key, index as u32));
    }
    let indices = keys
        .iter()
        .map(|key| {
            placed
                .iter()
                .find(|(known, _)| known == key)
                .map_or(0, |(_, index)| *index)
        })
        .collect();
    (array.view.clone(), indices)
}

fn copy_layer(
    encoder: &mut wgpu::CommandEncoder,
    from: &wgpu::Texture,
    to: &wgpu::Texture,
    layer: u32,
    size: (u32, u32),
) {
    let at = |texture| wgpu::TexelCopyTextureInfo {
        texture,
        mip_level: 0,
        origin: wgpu::Origin3d {
            x: 0,
            y: 0,
            z: layer,
        },
        aspect: wgpu::TextureAspect::All,
    };
    encoder.copy_texture_to_texture(
        at(from),
        at(to),
        wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
    );
}

fn upload(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    texture: &wgpu::Texture,
    layer: u32,
    key: &RasterKey,
) {
    use wgpu::util::DeviceExt;
    let raster = key.raster();
    let (width, height) = (raster.width, raster.height);
    let row = width.div_ceil(ROW_ALIGNMENT) * ROW_ALIGNMENT;
    let texels = if row == width {
        raster.texels.clone()
    } else {
        let mut padded = vec![0_u8; row as usize * height as usize];
        for (to, from) in padded
            .chunks_exact_mut(row as usize)
            .zip(raster.texels.chunks_exact(width as usize))
        {
            to[..width as usize].copy_from_slice(from);
        }
        padded
    };
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("brush mask raster upload"),
        contents: &texels,
        usage: wgpu::BufferUsages::COPY_SRC,
    });
    encoder.copy_buffer_to_texture(
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(height),
            },
        },
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: 0,
                y: 0,
                z: layer,
            },
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}
