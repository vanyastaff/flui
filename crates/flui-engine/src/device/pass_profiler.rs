//! Per-pass GPU timestamp profiler (`wgpu::RenderPassTimestampWrites`) for
//! `RenderGraph` 2D, filter, and 3D passes.
//!
//! Uses only `Features::TIMESTAMP_QUERY` (pass-boundary timestamps, supported
//! without `TIMESTAMP_QUERY_INSIDE_ENCODERS`). When the adapter lacks timestamp
//! queries, pass labels and structural execution order are still recorded with
//! `duration_ns = None` so diagnostic callers inspect the exact scheduled DAG.

use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

/// Maximum `RenderGraph` passes timed per frame (`32` passes = `64` timestamp slots).
pub(crate) const MAX_PROFILED_PASSES: usize = 32;
const QUERY_SLOTS: u32 = (MAX_PROFILED_PASSES * 2) as u32;
const RESOLVE_BYTES: wgpu::BufferAddress =
    QUERY_SLOTS as wgpu::BufferAddress * wgpu::QUERY_SIZE as wgpu::BufferAddress;

const MAP_IDLE: u8 = 0;
const MAP_IN_FLIGHT: u8 = 1;
const MAP_READY: u8 = 2;
const MAP_FAILED: u8 = 3;

const RING_DEPTH: usize = 2;

/// Timing record for a single scheduled `RenderGraph` pass.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct PassTiming {
    /// Static pass label from `RenderGraph`.
    pub label: &'static str,
    /// Measured GPU execution duration in nanoseconds when `TIMESTAMP_QUERY`
    /// resolved, or `None` when the adapter does not expose timestamp queries.
    pub duration_ns: Option<f64>,
}

struct TimestampRingSlot {
    queries: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    state: Arc<AtomicU8>,
    labels: Vec<&'static str>,
}

impl TimestampRingSlot {
    fn new(device: &wgpu::Device) -> Self {
        let queries = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("FLUI Pass Profiler QuerySet"),
            ty: wgpu::QueryType::Timestamp,
            count: QUERY_SLOTS,
        });
        let resolve = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("FLUI Pass Profiler Resolve"),
            size: RESOLVE_BYTES,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("FLUI Pass Profiler Readback"),
            size: RESOLVE_BYTES,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Self {
            queries,
            resolve,
            readback,
            state: Arc::new(AtomicU8::new(MAP_IDLE)),
            labels: Vec::with_capacity(MAX_PROFILED_PASSES),
        }
    }
}

/// Double-buffered per-pass GPU profiler owned by `GpuResources`.
pub(crate) struct GpuPassProfiler {
    hw: Option<HwPassTimestamps>,
    completed: Vec<PassTiming>,
    fallback_labels: Vec<&'static str>,
}

struct HwPassTimestamps {
    period_ns: f64,
    slots: [TimestampRingSlot; RING_DEPTH],
    next_slot: usize,
    active_slot: Option<usize>,
    active_count: usize,
}

impl GpuPassProfiler {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let hw = if device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            let period_ns = f64::from(queue.get_timestamp_period());
            if period_ns.is_finite() && period_ns > 0.0 {
                Some(HwPassTimestamps {
                    period_ns,
                    slots: [
                        TimestampRingSlot::new(device),
                        TimestampRingSlot::new(device),
                    ],
                    next_slot: 0,
                    active_slot: None,
                    active_count: 0,
                })
            } else {
                None
            }
        } else {
            None
        };
        Self {
            hw,
            completed: Vec::new(),
            fallback_labels: Vec::new(),
        }
    }

    /// Harvests any completed hardware timestamp readbacks across both ring slots.
    pub(crate) fn collect_ready(&mut self) {
        let Some(hw) = self.hw.as_mut() else {
            return;
        };
        for slot in &mut hw.slots {
            match slot.state.load(Ordering::Acquire) {
                MAP_READY => {
                    let count = slot.labels.len();
                    if count > 0
                        && let Ok(mapped) = slot
                            .readback
                            .slice(..(count * 16) as u64)
                            .get_mapped_range()
                    {
                        self.completed.clear();
                        for (idx, &label) in slot.labels.iter().enumerate() {
                            let base = idx * 16;
                            let start_tick = u64::from_le_bytes([
                                mapped[base],
                                mapped[base + 1],
                                mapped[base + 2],
                                mapped[base + 3],
                                mapped[base + 4],
                                mapped[base + 5],
                                mapped[base + 6],
                                mapped[base + 7],
                            ]);
                            let end_tick = u64::from_le_bytes([
                                mapped[base + 8],
                                mapped[base + 9],
                                mapped[base + 10],
                                mapped[base + 11],
                                mapped[base + 12],
                                mapped[base + 13],
                                mapped[base + 14],
                                mapped[base + 15],
                            ]);
                            let delta = end_tick.saturating_sub(start_tick);
                            self.completed.push(PassTiming {
                                label,
                                duration_ns: Some((delta as f64) * hw.period_ns),
                            });
                        }
                        drop(mapped);
                    }
                    slot.readback.unmap();
                    slot.labels.clear();
                    slot.state.store(MAP_IDLE, Ordering::Release);
                }
                MAP_FAILED => {
                    slot.labels.clear();
                    slot.state.store(MAP_IDLE, Ordering::Release);
                }
                _ => {}
            }
        }
    }

    /// Opens pass profiling for a new frame encoder, acquiring an idle ring slot when available.
    pub(crate) fn begin_frame(&mut self) {
        self.collect_ready();
        self.fallback_labels.clear();
        let Some(hw) = self.hw.as_mut() else {
            return;
        };
        hw.active_slot = None;
        hw.active_count = 0;
        for offset in 0..RING_DEPTH {
            let idx = (hw.next_slot + offset) % RING_DEPTH;
            if hw.slots[idx].state.load(Ordering::Acquire) == MAP_IDLE {
                hw.slots[idx].labels.clear();
                hw.active_slot = Some(idx);
                hw.next_slot = (idx + 1) % RING_DEPTH;
                break;
            }
        }
    }

    /// Discards any in-progress frame batch when an encoder is dropped without submission.
    pub(crate) fn abort_frame(&mut self) {
        self.fallback_labels.clear();
        if let Some(hw) = self.hw.as_mut()
            && let Some(idx) = hw.active_slot.take()
        {
            hw.slots[idx].labels.clear();
            hw.active_count = 0;
        }
    }

    /// Returns `RenderPassTimestampWrites` for `label` when hardware queries are active.
    pub(crate) fn pass_writes(
        &mut self,
        label: &'static str,
    ) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        let Some(hw) = self.hw.as_mut() else {
            if self.fallback_labels.len() < MAX_PROFILED_PASSES {
                self.fallback_labels.push(label);
            }
            return None;
        };
        let slot_idx = hw.active_slot?;
        if hw.active_count >= MAX_PROFILED_PASSES {
            return None;
        }
        let begin_idx = (hw.active_count * 2) as u32;
        let end_idx = begin_idx + 1;
        let slot = &mut hw.slots[slot_idx];
        slot.labels.push(label);
        hw.active_count += 1;
        Some(wgpu::RenderPassTimestampWrites {
            query_set: &slot.queries,
            beginning_of_pass_write_index: Some(begin_idx),
            end_of_pass_write_index: Some(end_idx),
        })
    }

    /// Encodes query resolution and arms `map_buffer_on_submit` immediately before
    /// `encoder` is submitted to the GPU queue.
    pub(crate) fn resolve_before_submit(
        &mut self,
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) {
        if let Some(hw) = self.hw.as_mut() {
            if let Some(slot_idx) = hw.active_slot.take()
                && hw.active_count > 0
            {
                let query_end = (hw.active_count * 2) as u32;
                let byte_len = u64::from(query_end) * u64::from(wgpu::QUERY_SIZE);
                hw.active_count = 0;
                let slot = &hw.slots[slot_idx];
                let raw = encoder.untallied();
                raw.resolve_query_set(&slot.queries, 0..query_end, &slot.resolve, 0);
                raw.copy_buffer_to_buffer(&slot.resolve, 0, &slot.readback, 0, byte_len);
                slot.state.store(MAP_IN_FLIGHT, Ordering::Release);
                let flag = Arc::clone(&slot.state);
                raw.map_buffer_on_submit(
                    &slot.readback,
                    wgpu::MapMode::Read,
                    ..byte_len,
                    move |res| {
                        flag.store(
                            if res.is_ok() { MAP_READY } else { MAP_FAILED },
                            Ordering::Release,
                        );
                    },
                );
            }
            return;
        }
        if !self.fallback_labels.is_empty() {
            self.completed.clear();
            self.completed
                .extend(self.fallback_labels.drain(..).map(|label| PassTiming {
                    label,
                    duration_ns: None,
                }));
        }
    }

    /// Drains the latest resolved [`PassTiming`] records.
    pub(crate) fn take_timings(&mut self) -> Vec<PassTiming> {
        self.collect_ready();
        std::mem::take(&mut self.completed)
    }
}
