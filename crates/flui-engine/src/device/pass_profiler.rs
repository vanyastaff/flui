//! Per-pass GPU timestamp profiler (`wgpu::RenderPassTimestampWrites`) for
//! `RenderGraph` 2D, filter, and 3D passes.
//!
//! Uses only `Features::TIMESTAMP_QUERY` (pass-boundary timestamps, supported
//! without `TIMESTAMP_QUERY_INSIDE_ENCODERS`). Disabled by default so ordinary
//! frames allocate zero query sets, encode zero `resolve_query_set` commands,
//! and issue zero `map_async` calls. Once enabled by a profiler caller, ring
//! slots are allocated lazily on the next frame; when the adapter lacks
//! timestamp queries, pass labels and structural execution order are recorded
//! with `duration_ns = None` so diagnostic callers inspect the scheduled DAG.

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
    enabled: bool,
    supports_timestamps: bool,
    period_ns: f64,
    hw: Option<TimestampQueries>,
    completed: Vec<PassTiming>,
    fallback_labels: Vec<&'static str>,
    map_async_calls: u64,
}

struct TimestampQueries {
    period_ns: f64,
    slots: [TimestampRingSlot; RING_DEPTH],
    next_slot: usize,
    active_slot: Option<usize>,
    active_count: usize,
    pending_bytes: u64,
}

impl GpuPassProfiler {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let (supports_timestamps, period_ns) =
            if device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
                let period = f64::from(queue.get_timestamp_period());
                (period.is_finite() && period > 0.0, period)
            } else {
                (false, 0.0)
            };
        Self {
            enabled: false,
            supports_timestamps,
            period_ns,
            hw: None,
            completed: Vec::new(),
            fallback_labels: Vec::new(),
            map_async_calls: 0,
        }
    }

    /// Enables or disables per-pass timestamp queries and readbacks.
    pub(crate) fn set_enabled(&mut self, enabled: bool) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if !enabled {
            self.abort_frame();
        }
    }

    /// Whether per-pass GPU profiling is active.
    #[cfg(test)]
    pub(crate) const fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Total `map_async` readbacks armed over this profiler's lifetime.
    #[cfg(test)]
    pub(crate) const fn map_async_calls(&self) -> u64 {
        self.map_async_calls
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

    /// Opens pass profiling for a new frame encoder, lazily allocating query
    /// slots on first enabled use.
    pub(crate) fn begin_frame(&mut self, device: &wgpu::Device) {
        if self.hw.is_some() {
            self.collect_ready();
        }
        self.fallback_labels.clear();
        if !self.enabled {
            return;
        }
        if self.supports_timestamps && self.hw.is_none() {
            self.hw = Some(TimestampQueries {
                period_ns: self.period_ns,
                slots: [
                    TimestampRingSlot::new(device),
                    TimestampRingSlot::new(device),
                ],
                next_slot: 0,
                active_slot: None,
                active_count: 0,
                pending_bytes: 0,
            });
        }
        let Some(hw) = self.hw.as_mut() else {
            return;
        };
        if let Some(prev) = hw.active_slot.take()
            && hw.slots[prev].state.load(Ordering::Acquire) == MAP_IDLE
        {
            hw.slots[prev].labels.clear();
        }
        hw.active_count = 0;
        hw.pending_bytes = 0;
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
        if let Some(hw) = self.hw.as_mut() {
            if let Some(idx) = hw.active_slot.take() {
                hw.slots[idx].labels.clear();
            }
            hw.active_count = 0;
            hw.pending_bytes = 0;
        }
    }

    /// Returns `RenderPassTimestampWrites` for `label` when profiling is enabled.
    pub(crate) fn pass_writes(
        &mut self,
        label: &'static str,
    ) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        if !self.enabled {
            return None;
        }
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

    /// Encodes query resolution and staging copy into `encoder` before finishing it.
    ///
    /// Does not mark the readback slot `MAP_IN_FLIGHT` or request mapping yet:
    /// [`Self::submitted`] transitions the slot only after `Queue::submit`
    /// succeeds, so a failed `prepare` or `submit` reclaims the slot via
    /// [`Self::abort_frame`].
    pub(crate) fn resolve_before_submit(
        &mut self,
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) {
        if !self.enabled {
            return;
        }
        if let Some(hw) = self.hw.as_mut() {
            if let Some(slot_idx) = hw.active_slot {
                if hw.active_count > 0 {
                    let query_end = (hw.active_count * 2) as u32;
                    let byte_len = u64::from(query_end) * u64::from(wgpu::QUERY_SIZE);
                    hw.active_count = 0;
                    hw.pending_bytes = byte_len;
                    let slot = &hw.slots[slot_idx];
                    let raw = encoder.untallied();
                    raw.resolve_query_set(&slot.queries, 0..query_end, &slot.resolve, 0);
                    raw.copy_buffer_to_buffer(&slot.resolve, 0, &slot.readback, 0, byte_len);
                } else {
                    hw.active_slot = None;
                    hw.pending_bytes = 0;
                }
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

    /// Arms asynchronous readback mapping once the resolved command buffer has
    /// been accepted by `Queue::submit`.
    pub(crate) fn submitted(&mut self) {
        if !self.enabled {
            return;
        }
        let Some(hw) = self.hw.as_mut() else {
            return;
        };
        let Some(slot_idx) = hw.active_slot.take() else {
            return;
        };
        let byte_len = std::mem::take(&mut hw.pending_bytes);
        if byte_len == 0 {
            return;
        }
        self.map_async_calls = self.map_async_calls.saturating_add(1);
        let slot = &hw.slots[slot_idx];
        slot.state.store(MAP_IN_FLIGHT, Ordering::Release);
        let flag = Arc::clone(&slot.state);
        slot.readback
            .slice(..byte_len)
            .map_async(wgpu::MapMode::Read, move |res| {
                flag.store(
                    if res.is_ok() { MAP_READY } else { MAP_FAILED },
                    Ordering::Release,
                );
            });
    }

    /// Drains the latest resolved [`PassTiming`] records.
    pub(crate) fn take_timings(&mut self) -> Vec<PassTiming> {
        self.collect_ready();
        std::mem::take(&mut self.completed)
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;

    #[test]
    fn disabled_profiler_allocates_no_queries_and_issues_zero_map_async_calls() {
        let (device, queue) = crate::tests::support::test_device_and_queue("Pass Profiler Idle");
        let mut profiler = GpuPassProfiler::new(&device, &queue);
        assert!(!profiler.is_enabled());
        assert!(profiler.hw.is_none());

        for _ in 0..3 {
            let mut encoder = crate::frame::encoder::FrameEncoder::new(&device, None);
            profiler.begin_frame(&device);
            assert!(profiler.pass_writes("idle-pass").is_none());
            profiler.resolve_before_submit(&mut encoder);
            let _ = queue.submit([encoder.finish()]);
            profiler.submitted();
        }

        assert!(
            profiler.hw.is_none(),
            "disabled profiler allocates no QuerySet"
        );
        assert_eq!(profiler.map_async_calls(), 0);
        assert_eq!(profiler.take_timings().as_slice(), &[]);
    }

    #[test]
    fn aborted_resolved_frames_do_not_leak_ring_slots() {
        let (device, queue) = crate::tests::support::test_device_and_queue("Pass Profiler Test");
        let mut profiler = GpuPassProfiler::new(&device, &queue);
        profiler.set_enabled(true);

        for _ in 0..4 {
            let mut encoder = crate::frame::encoder::FrameEncoder::new(&device, None);
            profiler.begin_frame(&device);
            let _writes = profiler.pass_writes("test-pass");
            profiler.resolve_before_submit(&mut encoder);
            drop(encoder);
            profiler.abort_frame();
        }

        // After 4 aborted submissions on a 2-slot ring, the 5th frame still
        // acquires an idle slot (when hardware timestamps exist) or records its
        // fallback label.
        profiler.begin_frame(&device);
        let has_writes = profiler.pass_writes("fifth-frame-pass").is_some();
        if profiler.hw.is_some() {
            assert!(
                has_writes,
                "ring slots remained MAP_IDLE across aborted submissions"
            );
        } else {
            assert_eq!(profiler.fallback_labels, vec!["fifth-frame-pass"]);
        }
        profiler.abort_frame();
    }
}
