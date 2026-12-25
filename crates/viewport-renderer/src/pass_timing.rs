//! GPU timestamps around the spatial stage's passes (#152), for
//! `spatial_bench`. Off unless [`crate::TiledCompositor::enable_pass_timing`]
//! is called on a device with [`wgpu::Features::TIMESTAMP_QUERY`]; while
//! off, a pass asks for its timestamp writes with one relaxed atomic load.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError, mpsc};

/// Passes timed between two [`PassTimer::take`]s.
const CAPACITY: u32 = 2048;

pub(crate) struct PassTimer {
    enabled: AtomicBool,
    state: Mutex<Option<TimerState>>,
}

struct TimerState {
    query_set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    labels: Vec<&'static str>,
    period_ns: f32,
}

/// One timed pass: its query set and the index of its first timestamp.
pub(crate) struct PassStamp {
    query_set: wgpu::QuerySet,
    index: u32,
}

impl PassStamp {
    pub(crate) fn render(&self) -> wgpu::RenderPassTimestampWrites<'_> {
        wgpu::RenderPassTimestampWrites {
            query_set: &self.query_set,
            beginning_of_pass_write_index: Some(self.index),
            end_of_pass_write_index: Some(self.index + 1),
        }
    }

    pub(crate) fn compute(&self) -> wgpu::ComputePassTimestampWrites<'_> {
        wgpu::ComputePassTimestampWrites {
            query_set: &self.query_set,
            beginning_of_pass_write_index: Some(self.index),
            end_of_pass_write_index: Some(self.index + 1),
        }
    }
}

impl PassTimer {
    pub(crate) const fn new() -> Self {
        Self {
            enabled: AtomicBool::new(false),
            state: Mutex::new(None),
        }
    }

    pub(crate) fn enable(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return false;
        }
        let bytes = u64::from(2 * CAPACITY) * 8;
        let buffer = |label, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: bytes,
                usage,
                mapped_at_creation: false,
            })
        };
        *self.lock() = Some(TimerState {
            query_set: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("spatial pass timestamps"),
                ty: wgpu::QueryType::Timestamp,
                count: 2 * CAPACITY,
            }),
            resolve: buffer(
                "spatial pass timestamps resolve",
                wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            ),
            readback: buffer(
                "spatial pass timestamps readback",
                wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            ),
            labels: Vec::new(),
            period_ns: queue.get_timestamp_period(),
        });
        self.enabled.store(true, Ordering::Relaxed);
        true
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<TimerState>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Timestamp writes for a pass labelled `label`, while timing is on and
    /// there is room.
    pub(crate) fn stamp(&self, label: &'static str) -> Option<PassStamp> {
        if !self.enabled.load(Ordering::Relaxed) {
            return None;
        }
        let mut state = self.lock();
        let state = state.as_mut()?;
        let index = state.labels.len() as u32;
        if index >= CAPACITY {
            return None;
        }
        state.labels.push(label);
        Some(PassStamp {
            query_set: state.query_set.clone(),
            index: 2 * index,
        })
    }

    /// Resolves every pass timed since the last call, once `encoder`'s
    /// work (which must include them) has run: per label, the GPU
    /// milliseconds from the first of its passes beginning to the last
    /// ending, and the number of passes. Passes overlap on a tiled GPU,
    /// so the span of one label's passes is what they cost together; the
    /// sum of each pass's own begin-to-end time would count the overlap
    /// many times. The label `"all"` spans every timed pass.
    pub(crate) fn take(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mut encoder: wgpu::CommandEncoder,
    ) -> BTreeMap<&'static str, (f64, u32)> {
        let mut timings = BTreeMap::new();
        let mut guard = self.lock();
        let Some(state) = guard.as_mut() else {
            queue.submit([encoder.finish()]);
            return timings;
        };
        let count = state.labels.len() as u32;
        if count == 0 {
            queue.submit([encoder.finish()]);
            return timings;
        }
        encoder.resolve_query_set(&state.query_set, 0..2 * count, &state.resolve, 0);
        let bytes = u64::from(2 * count) * 8;
        encoder.copy_buffer_to_buffer(&state.resolve, 0, &state.readback, 0, bytes);
        queue.submit([encoder.finish()]);
        let slice = state.readback.slice(..bytes);
        let (sender, receiver) = mpsc::sync_channel(1);
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        if matches!(receiver.recv(), Ok(Ok(()))) {
            if let Ok(mapped) = slice.get_mapped_range() {
                let stamps: &[u64] = bytemuck::cast_slice(&mapped);
                let mut spans = BTreeMap::<&'static str, (u64, u64, u32)>::new();
                for (pass, label) in state.labels.iter().enumerate() {
                    let (begin, end) = (stamps[2 * pass], stamps[2 * pass + 1]);
                    for key in [*label, "all"] {
                        let span = spans.entry(key).or_insert((u64::MAX, 0, 0));
                        *span = (span.0.min(begin), span.1.max(end), span.2 + 1);
                    }
                }
                for (label, (begin, end, count)) in spans {
                    let ms = end.saturating_sub(begin) as f64 * f64::from(state.period_ns) * 1e-6;
                    timings.insert(label, (ms, count));
                }
            }
            state.readback.unmap();
        }
        state.labels.clear();
        timings
    }
}
