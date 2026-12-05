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

/// Timing record for a single scheduled `RenderGraph` pass.
#[derive(Clone, Copy, Debug, PartialEq)]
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

/// Ring-buffered per-pass GPU profiler owned by `GpuResources`.
pub(crate) struct GpuPassProfiler {
    hw: Option<HwPassTimestamps>,
    completed: Vec<PassTiming>,
    fallback_labels: Vec<&'static str>,
}

struct HwPassTimestamps {
    period_ns: f64,
    slot: TimestampRingSlot,
    active_count: usize,
    encoding: bool,
}

impl GpuPassProfiler {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let hw = if device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            let period_ns = f64::from(queue.get_timestamp_period());
            if period_ns.is_finite() && period_ns > 0.0 {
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
                Some(HwPassTimestamps {
                    period_ns,
                    slot: TimestampRingSlot {
                        queries,
                        resolve,
                        readback,
                        state: Arc::new(AtomicU8::new(MAP_IDLE)),
                        labels: Vec::with_capacity(MAX_PROFILED_PASSES),
                    },
                    active_count: 0,
                    encoding: false,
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

    /// Harvests any completed hardware timestamp readback before recording a new pass batch.
    pub(crate) fn collect_ready(&mut self) {
        let Some(hw) = self.hw.as_mut() else {
            return;
        };
        match hw.slot.state.load(Ordering::Acquire) {
            MAP_READY => {
                let count = hw.slot.labels.len();
                if count > 0
                    && let Ok(mapped) = hw
                        .slot
                        .readback
                        .slice(..(count * 16) as u64)
                        .get_mapped_range()
                {
                    self.completed.clear();
                    for (idx, &label) in hw.slot.labels.iter().enumerate() {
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
                hw.slot.readback.unmap();
                hw.slot.labels.clear();
                hw.slot.state.store(MAP_IDLE, Ordering::Release);
            }
            MAP_FAILED => {
                hw.slot.labels.clear();
                hw.slot.state.store(MAP_IDLE, Ordering::Release);
            }
            _ => {}
        }
    }

    /// Begins timing a batch of passes if the hardware query slot is idle.
    pub(crate) fn begin_batch(&mut self) {
        self.collect_ready();
        self.fallback_labels.clear();
        if let Some(hw) = self.hw.as_mut()
            && hw.slot.state.load(Ordering::Acquire) == MAP_IDLE
        {
            hw.slot.labels.clear();
            hw.active_count = 0;
            hw.encoding = true;
        }
    }

    /// Returns `RenderPassTimestampWrites` for `label` when hardware queries are active.
    pub(crate) fn pass_writes(
        &mut self,
        label: &'static str,
    ) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        self.fallback_labels.push(label);
        let hw = self.hw.as_mut()?;
        if !hw.encoding || hw.active_count >= MAX_PROFILED_PASSES {
            return None;
        }
        let begin_idx = (hw.active_count * 2) as u32;
        let end_idx = begin_idx + 1;
        hw.slot.labels.push(label);
        hw.active_count += 1;
        Some(wgpu::RenderPassTimestampWrites {
            query_set: &hw.slot.queries,
            beginning_of_pass_write_index: Some(begin_idx),
            end_of_pass_write_index: Some(end_idx),
        })
    }

    /// Resolves recorded pass timestamps into the mappable readback buffer.
    pub(crate) fn resolve_into(&mut self, encoder: &mut crate::frame::encoder::FrameEncoder) {
        if let Some(hw) = self.hw.as_mut()
            && hw.encoding
        {
            hw.encoding = false;
            if hw.active_count > 0 {
                let query_end = (hw.active_count * 2) as u32;
                let byte_len = u64::from(query_end) * u64::from(wgpu::QUERY_SIZE);
                let raw = encoder.untallied();
                raw.resolve_query_set(&hw.slot.queries, 0..query_end, &hw.slot.resolve, 0);
                raw.copy_buffer_to_buffer(&hw.slot.resolve, 0, &hw.slot.readback, 0, byte_len);
                hw.slot.state.store(MAP_IN_FLIGHT, Ordering::Release);
                let flag = Arc::clone(&hw.slot.state);
                raw.map_buffer_on_submit(
                    &hw.slot.readback,
                    wgpu::MapMode::Read,
                    ..byte_len,
                    move |res| {
                        flag.store(
                            if res.is_ok() { MAP_READY } else { MAP_FAILED },
                            Ordering::Release,
                        );
                    },
                );
                return;
            }
        }
        if !self.fallback_labels.is_empty() && self.hw.is_none() {
            self.completed = self
                .fallback_labels
                .drain(..)
                .map(|label| PassTiming {
                    label,
                    duration_ns: None,
                })
                .collect();
        }
    }

    /// Drains the latest resolved [`PassTiming`] records.
    pub(crate) fn take_timings(&mut self) -> Vec<PassTiming> {
        self.collect_ready();
        std::mem::take(&mut self.completed)
    }
}
