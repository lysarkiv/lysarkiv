//! An exact-size pool of GPU textures with a byte cap (#25).
//!
//! Every Develop frame is composed into a viewport-sized texture. Creating a
//! fresh one per slider tick costs about 1.3 ms of GPU time at 2560x1600 and
//! 3.7 ms at 5120x2880 on an M2 (allocation and first use), more than the
//! compose pass itself. The pool hands out textures of an exact size, format
//! and usage, and takes one back once the last holder outside the pool has
//! dropped it: a texture is free when the pool holds the only reference.
//! Reuse is safe on the GPU because every pass that sampled the texture was
//! submitted to the same queue before the pass that overwrites it.
//!
//! The pool keeps at most its budget of bytes, counting textures in use.
//! When a new texture would exceed it, free textures are dropped least
//! recently used first; if that is not enough, the texture is created
//! outside the pool and freed when its holder drops it, as without a pool.

use std::sync::{Arc, Mutex, PoisonError};

use crate::RenderError;

/// What makes two textures interchangeable.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TextureKey {
    pub width: u32,
    pub height: u32,
    pub format: wgpu::TextureFormat,
    pub usage: wgpu::TextureUsages,
}

impl TextureKey {
    /// Bytes of one texture with this key (single mip level and sample).
    pub fn bytes(&self) -> u64 {
        let texel = u64::from(self.format.block_copy_size(None).unwrap_or(4));
        u64::from(self.width) * u64::from(self.height) * texel
    }
}

/// What the pool holds and how it has been used, for diagnostics.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TexturePoolStats {
    /// Bytes of every pooled texture, in use or free.
    pub bytes: u64,
    pub budget: u64,
    pub high_water: u64,
    pub textures: usize,
    /// Pooled textures held outside the pool.
    pub in_use: usize,
    /// Textures created for the pool.
    pub allocations: u64,
    /// Requests served by a free pooled texture.
    pub reuses: u64,
    /// Requests that did not fit the budget and were created unpooled.
    pub unpooled: u64,
    /// Free textures dropped to make room.
    pub evictions: u64,
}

struct Entry {
    key: TextureKey,
    texture: Arc<wgpu::Texture>,
    last_used: u64,
}

impl Entry {
    /// Only the pool holds it. Clones are made under the pool's lock and
    /// holders only ever drop theirs, so a free entry stays free until the
    /// pool hands it out again.
    fn is_free(&self) -> bool {
        Arc::strong_count(&self.texture) == 1
    }
}

struct State {
    entries: Vec<Entry>,
    clock: u64,
    stats: TexturePoolStats,
}

pub struct TexturePool {
    state: Mutex<State>,
}

impl TexturePool {
    pub fn new(budget: u64) -> Self {
        Self {
            state: Mutex::new(State {
                entries: Vec::new(),
                clock: 0,
                stats: TexturePoolStats {
                    budget,
                    ..TexturePoolStats::default()
                },
            }),
        }
    }

    /// A texture for `key`: a free pooled one, else a new one (pooled if
    /// it fits the budget). Its contents are undefined; the caller must
    /// overwrite every texel it later reads (a render pass that clears).
    pub fn acquire(
        &self,
        device: &wgpu::Device,
        key: TextureKey,
        label: &str,
    ) -> Result<Arc<wgpu::Texture>, RenderError> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.clock += 1;
        let clock = state.clock;
        if let Some(entry) = state
            .entries
            .iter_mut()
            .find(|entry| entry.key == key && entry.is_free())
        {
            entry.last_used = clock;
            let texture = Arc::clone(&entry.texture);
            state.stats.reuses += 1;
            state.refresh();
            return Ok(texture);
        }
        let bytes = key.bytes();
        state.evict_for(bytes);
        let texture = Arc::new(create(device, key, label)?);
        if state.stats.bytes + bytes <= state.stats.budget {
            state.entries.push(Entry {
                key,
                texture: Arc::clone(&texture),
                last_used: clock,
            });
            state.stats.allocations += 1;
        } else {
            state.stats.unpooled += 1;
        }
        state.refresh();
        Ok(texture)
    }

    /// Drops every free texture.
    pub fn trim(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let before = state.entries.len();
        state.entries.retain(|entry| !entry.is_free());
        state.stats.evictions += (before - state.entries.len()) as u64;
        state.refresh();
    }

    pub fn stats(&self) -> TexturePoolStats {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.refresh();
        state.stats
    }
}

impl State {
    /// Drops free textures, least recently used first, until `bytes` more
    /// fit the budget or none is free.
    fn evict_for(&mut self, bytes: u64) {
        self.refresh();
        while self.stats.bytes + bytes > self.stats.budget {
            let Some(index) = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| entry.is_free())
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(index, _)| index)
            else {
                return;
            };
            let entry = self.entries.swap_remove(index);
            self.stats.bytes -= entry.key.bytes();
            self.stats.evictions += 1;
        }
    }

    fn refresh(&mut self) {
        self.stats.bytes = self.entries.iter().map(|entry| entry.key.bytes()).sum();
        self.stats.high_water = self.stats.high_water.max(self.stats.bytes);
        self.stats.textures = self.entries.len();
        self.stats.in_use = self.entries.iter().filter(|entry| !entry.is_free()).count();
    }
}

fn create(
    device: &wgpu::Device,
    key: TextureKey,
    label: &str,
) -> Result<wgpu::Texture, RenderError> {
    let out_of_memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: key.width,
            height: key.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: key.format,
        usage: key.usage,
        view_formats: &[],
    });
    match pollster::block_on(out_of_memory.pop()) {
        Some(error) => Err(RenderError::OutOfMemory(error.to_string())),
        None => Ok(texture),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_count_bytes_per_format() {
        let key = |format| TextureKey {
            width: 100,
            height: 10,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        };
        assert_eq!(key(wgpu::TextureFormat::Rgba8Unorm).bytes(), 4_000);
        assert_eq!(key(wgpu::TextureFormat::Rgba16Float).bytes(), 8_000);
        assert_eq!(key(wgpu::TextureFormat::Rgba32Float).bytes(), 16_000);
    }
}
