//! Per-pass GPU timestamp profiler (`wgpu::RenderPassTimestampWrites`) for
//! `RenderGraph` 2D, filter, and 3D passes.
//!
//! Uses only `Features::TIMESTAMP_QUERY` (pass-boundary timestamps, supported
//! without `TIMESTAMP_QUERY_INSIDE_ENCODERS`). Disabled by default so ordinary
//! frames allocate zero query sets, encode zero `resolve_query_set` commands,
//! and issue zero `map_async` calls. Once `HeadlessRenderer::set_pass_profiling`
//! arms it, the query ring is allocated on the next frame; when the adapter
//! lacks timestamp queries, pass labels and structural execution order are
//! recorded with `duration_ns = None` so diagnostic callers inspect the
//! scheduled DAG. Disarming drops every record not yet taken, so a later arm
//! never hands back an earlier session's timings.

use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

use super::timer::MapCallbackGuard;

/// Maximum `RenderGraph` passes timed per frame (`32` passes = `64` timestamp slots).
pub(crate) const MAX_PROFILED_PASSES: usize = 32;
const QUERY_SLOTS: u32 = (MAX_PROFILED_PASSES * 2) as u32;
const RESOLVE_BYTES: wgpu::BufferAddress =
    QUERY_SLOTS as wgpu::BufferAddress * wgpu::QUERY_SIZE as wgpu::BufferAddress;

const MAP_IDLE: u8 = 0;
const MAP_IN_FLIGHT: u8 = 1;
const MAP_READY: u8 = 2;
const MAP_FAILED: u8 = 3;
const MAP_DROPPED: u8 = 4;

const RING_DEPTH: usize = 2;
/// Total timestamp slots in the profiler's shared `QuerySet`. Keeping both
/// ring slots in one query set uses one `MTLCounterSampleBuffer` on Metal.
const RING_QUERIES: u32 = (RING_DEPTH as u32) * QUERY_SLOTS;

fn slot_query_base(slot_idx: usize) -> u32 {
    u32::try_from(slot_idx).expect("BUG: ring slot index fits in u32") * QUERY_SLOTS
}

fn readback_buffer(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("FLUI Pass Profiler Readback"),
        size: RESOLVE_BYTES,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    })
}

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
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    state: Arc<AtomicU8>,
    labels: Vec<&'static str>,
    /// The submission this slot's readback belongs to, from
    /// `TimestampQueries::submissions`: the ring harvests in this order, so the
    /// newest frame's records are the ones left when both slots are ready.
    submission: u64,
}

impl TimestampRingSlot {
    fn new(device: &wgpu::Device) -> Self {
        let resolve = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("FLUI Pass Profiler Resolve"),
            size: RESOLVE_BYTES,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = readback_buffer(device);
        Self {
            resolve,
            readback,
            state: Arc::new(AtomicU8::new(MAP_IDLE)),
            labels: Vec::with_capacity(MAX_PROFILED_PASSES),
            submission: 0,
        }
    }
}

/// Double-buffered per-pass GPU profiler owned by `GpuResources`.
pub(crate) struct GpuPassProfiler {
    /// The adapter's timestamp tick in nanoseconds; `None` when it exposes no
    /// timestamp queries or reports a period that is not finite and positive.
    period_ns: Option<f64>,
    state: ProfilerState,
    completed: Vec<PassTiming>,
    fallback_labels: Vec<&'static str>,
    /// Total `map_async` readbacks armed over this profiler's lifetime.
    #[cfg(all(test, feature = "testing"))]
    map_async_calls: u64,
}

/// Whether passes are profiled, and with which queries.
enum ProfilerState {
    /// No pass is profiled: no query set exists, nothing is resolved or
    /// mapped.
    Off,
    /// Passes are profiled. The ring is allocated on the first frame that
    /// begins with timestamp support; until then, and always without that
    /// support, a frame records its pass labels with no duration.
    On(Option<Box<TimestampQueries>>),
}

struct TimestampQueries {
    device: wgpu::Device,
    /// Shared across both ring slots: slot `i` owns query indices
    /// `i * QUERY_SLOTS..(i + 1) * QUERY_SLOTS`.
    queries: wgpu::QuerySet,
    period_ns: f64,
    slots: [TimestampRingSlot; RING_DEPTH],
    next_slot: usize,
    active_slot: Option<usize>,
    active_count: usize,
    pending_bytes: u64,
    /// Readbacks armed by this ring, the last one's number.
    submissions: u64,
}

impl TimestampQueries {
    fn new(device: &wgpu::Device, period_ns: f64) -> Self {
        let queries = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("FLUI Pass Profiler QuerySet"),
            ty: wgpu::QueryType::Timestamp,
            count: RING_QUERIES,
        });
        Self {
            device: device.clone(),
            queries,
            period_ns,
            slots: [
                TimestampRingSlot::new(device),
                TimestampRingSlot::new(device),
            ],
            next_slot: 0,
            active_slot: None,
            active_count: 0,
            pending_bytes: 0,
            submissions: 0,
        }
    }

    /// Harvests every ring slot whose readback completed into `completed`,
    /// oldest submission first so the newest frame's records are what
    /// `completed` holds, and frees the slots whose readback finished or
    /// failed.
    fn collect_ready(&mut self, completed: &mut Vec<PassTiming>) {
        let mut order: [usize; RING_DEPTH] = std::array::from_fn(|idx| idx);
        order.sort_unstable_by_key(|&idx| self.slots[idx].submission);
        for idx in order {
            let slot = &mut self.slots[idx];
            match slot.state.load(Ordering::Acquire) {
                MAP_READY => {
                    let count = slot.labels.len();
                    if count > 0
                        && let Ok(mapped) = slot
                            .readback
                            .slice(..(count * 16) as u64)
                            .get_mapped_range()
                    {
                        completed.clear();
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
                            completed.push(PassTiming {
                                label,
                                duration_ns: Some((delta as f64) * self.period_ns),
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
                MAP_DROPPED => {
                    // wgpu may leave the buffer mapped when it drops the
                    // callback, so replace the readback before reusing this
                    // ring slot.
                    slot.readback = readback_buffer(&self.device);
                    slot.state = Arc::new(AtomicU8::new(MAP_IDLE));
                    slot.labels.clear();
                }
                _ => {}
            }
        }
    }

    /// Releases the slot the frame in flight wrote into.
    fn abort_frame(&mut self) {
        if let Some(idx) = self.active_slot.take() {
            self.slots[idx].labels.clear();
        }
        self.active_count = 0;
        self.pending_bytes = 0;
    }
}

impl GpuPassProfiler {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let period_ns = device
            .features()
            .contains(wgpu::Features::TIMESTAMP_QUERY)
            .then(|| f64::from(queue.get_timestamp_period()))
            .filter(|period| period.is_finite() && *period > 0.0);
        Self {
            period_ns,
            state: ProfilerState::Off,
            completed: Vec::new(),
            fallback_labels: Vec::new(),
            #[cfg(all(test, feature = "testing"))]
            map_async_calls: 0,
        }
    }

    /// Enables or disables per-pass timestamp queries and readbacks. Turning
    /// it off aborts the frame in flight, lets the query ring go with the
    /// readbacks still in it, and drops the records not yet taken: a record
    /// belongs to the arm it was measured under.
    pub(crate) fn set_enabled(&mut self, enabled: bool) {
        if matches!(self.state, ProfilerState::On(_)) == enabled {
            return;
        }
        if enabled {
            self.state = ProfilerState::On(None);
        } else {
            self.abort_frame();
            self.completed.clear();
            self.state = ProfilerState::Off;
        }
    }

    /// Whether per-pass GPU profiling is active.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) const fn is_enabled(&self) -> bool {
        matches!(self.state, ProfilerState::On(_))
    }

    /// Whether the timestamp query ring is allocated.
    #[cfg(all(test, feature = "testing"))]
    const fn holds_queries(&self) -> bool {
        matches!(self.state, ProfilerState::On(Some(_)))
    }

    /// Total `map_async` readbacks armed over this profiler's lifetime.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) const fn map_async_calls(&self) -> u64 {
        self.map_async_calls
    }

    /// Harvests any completed hardware timestamp readbacks across both ring slots.
    pub(crate) fn collect_ready(&mut self) {
        if let ProfilerState::On(Some(hw)) = &mut self.state {
            hw.collect_ready(&mut self.completed);
        }
    }

    /// Opens pass profiling for a new frame encoder, lazily allocating query
    /// slots on first enabled use.
    pub(crate) fn begin_frame(&mut self, device: &wgpu::Device) {
        self.fallback_labels.clear();
        let ProfilerState::On(queries) = &mut self.state else {
            return;
        };
        if queries.is_none()
            && let Some(period_ns) = self.period_ns
        {
            *queries = Some(Box::new(TimestampQueries::new(device, period_ns)));
        }
        let Some(hw) = queries else {
            return;
        };
        hw.collect_ready(&mut self.completed);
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
        if let ProfilerState::On(Some(hw)) = &mut self.state {
            hw.abort_frame();
        }
    }

    /// Returns `RenderPassTimestampWrites` for `label` when profiling is enabled.
    pub(crate) fn pass_writes(
        &mut self,
        label: &'static str,
    ) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        match &mut self.state {
            ProfilerState::Off => None,
            ProfilerState::On(None) => {
                if self.fallback_labels.len() < MAX_PROFILED_PASSES {
                    self.fallback_labels.push(label);
                }
                None
            }
            ProfilerState::On(Some(hw)) => {
                let slot_idx = hw.active_slot?;
                if hw.active_count >= MAX_PROFILED_PASSES {
                    return None;
                }
                let begin_idx = slot_query_base(slot_idx) + (hw.active_count * 2) as u32;
                let end_idx = begin_idx + 1;
                let slot = &mut hw.slots[slot_idx];
                slot.labels.push(label);
                hw.active_count += 1;
                Some(wgpu::RenderPassTimestampWrites {
                    query_set: &hw.queries,
                    beginning_of_pass_write_index: Some(begin_idx),
                    end_of_pass_write_index: Some(end_idx),
                })
            }
        }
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
        match &mut self.state {
            ProfilerState::Off => {}
            ProfilerState::On(Some(hw)) => {
                let Some(slot_idx) = hw.active_slot else {
                    return;
                };
                if hw.active_count > 0 {
                    let base = slot_query_base(slot_idx);
                    let query_end = (hw.active_count * 2) as u32;
                    let byte_len = u64::from(query_end) * u64::from(wgpu::QUERY_SIZE);
                    hw.active_count = 0;
                    hw.pending_bytes = byte_len;
                    let slot = &hw.slots[slot_idx];
                    let raw = encoder.untallied();
                    raw.resolve_query_set(&hw.queries, base..(base + query_end), &slot.resolve, 0);
                    raw.copy_buffer_to_buffer(&slot.resolve, 0, &slot.readback, 0, byte_len);
                } else {
                    hw.active_slot = None;
                    hw.pending_bytes = 0;
                }
            }
            ProfilerState::On(None) => {
                if !self.fallback_labels.is_empty() {
                    self.completed.clear();
                    self.completed
                        .extend(self.fallback_labels.drain(..).map(|label| PassTiming {
                            label,
                            duration_ns: None,
                        }));
                }
            }
        }
    }

    /// Arms asynchronous readback mapping once the resolved command buffer has
    /// been accepted by `Queue::submit`.
    pub(crate) fn submitted(&mut self) {
        let ProfilerState::On(Some(hw)) = &mut self.state else {
            return;
        };
        let Some(slot_idx) = hw.active_slot.take() else {
            return;
        };
        let byte_len = std::mem::take(&mut hw.pending_bytes);
        if byte_len == 0 {
            return;
        }
        #[cfg(all(test, feature = "testing"))]
        {
            self.map_async_calls = self.map_async_calls.saturating_add(1);
        }
        hw.submissions = hw.submissions.saturating_add(1);
        let slot = &mut hw.slots[slot_idx];
        slot.submission = hw.submissions;
        slot.state.store(MAP_IN_FLIGHT, Ordering::Release);
        let guard = MapCallbackGuard::new(Arc::clone(&slot.state), MAP_DROPPED);
        slot.readback
            .slice(..byte_len)
            .map_async(wgpu::MapMode::Read, move |res| {
                guard.settle(if res.is_ok() { MAP_READY } else { MAP_FAILED });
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
        assert!(!profiler.holds_queries());

        for _ in 0..3 {
            let mut encoder = crate::frame::encoder::FrameEncoder::new(&device, None);
            profiler.begin_frame(&device);
            assert!(profiler.pass_writes("idle-pass").is_none());
            profiler.resolve_before_submit(&mut encoder);
            let _ = queue.submit(encoder.finish());
            profiler.submitted();
        }

        assert!(
            !profiler.holds_queries(),
            "disabled profiler allocates no QuerySet"
        );
        assert_eq!(profiler.map_async_calls(), 0);
        assert_eq!(profiler.take_timings().as_slice(), &[]);
    }

    /// The ring harvests its slots oldest submission first, so the newest
    /// frame's records are the ones left, and a disarm drops the records not
    /// taken. Runs on a device with timestamp queries, where the ring is
    /// built; without them it is skipped (`try_timestamp_device_and_queue`).
    ///
    /// Red-check: harvest the slots in index order (drop the sort in
    /// `TimestampQueries::collect_ready`, or the `slot.submission` stamp in
    /// `submitted`) and the harvest hands back "second".
    #[test]
    fn the_newest_frame_wins_a_ring_harvest_and_a_disarm_drops_untaken_records() {
        let Some((device, queue)) =
            crate::tests::support::try_timestamp_device_and_queue("Pass Profiler Order")
        else {
            return;
        };
        let (_target, view) = crate::tests::support::create_target(
            &device,
            "Pass Profiler Order target",
            4,
            4,
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let mut profiler = GpuPassProfiler::new(&device, &queue);
        profiler.set_enabled(true);
        let frame = |profiler: &mut GpuPassProfiler, label: &'static str| {
            let mut encoder = crate::frame::encoder::FrameEncoder::new(&device, None);
            profiler.begin_frame(&device);
            {
                let writes = profiler.pass_writes(label);
                assert!(writes.is_some(), "{label}: the ring times the pass");
                let _pass = encoder
                    .untallied()
                    .begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some(label),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &view,
                            resolve_target: None,
                            depth_slice: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: writes,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
            }
            profiler.resolve_before_submit(&mut encoder);
            let _ = queue.submit(encoder.finish());
            profiler.submitted();
        };
        let wait = || {
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
        };

        // "first" reads back in slot 0; "second" takes slot 1 and "third"
        // slot 0 again, so a harvest that finds both ready walks the newer
        // frame first by index.
        frame(&mut profiler, "first");
        assert!(
            profiler.holds_queries(),
            "a device with timestamp queries builds the ring"
        );
        wait();
        frame(&mut profiler, "second");
        frame(&mut profiler, "third");
        wait();
        let labels: Vec<&'static str> = profiler
            .take_timings()
            .iter()
            .map(|timing| timing.label)
            .collect();
        assert_eq!(labels, ["third"]);

        frame(&mut profiler, "fourth");
        wait();
        profiler.collect_ready();
        assert!(
            !profiler.completed.is_empty(),
            "an armed frame leaves records"
        );
        profiler.set_enabled(false);
        profiler.set_enabled(true);
        assert_eq!(
            profiler.take_timings().as_slice(),
            &[],
            "a re-arm hands back none of the earlier arm's records"
        );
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
        if profiler.holds_queries() {
            assert!(
                has_writes,
                "ring slots remained MAP_IDLE across aborted submissions"
            );
        } else {
            assert_eq!(profiler.fallback_labels, vec!["fifth-frame-pass"]);
        }
        profiler.abort_frame();
    }

    /// A `map_async` callback dropped without running (as wgpu 30.0.x does
    /// during `Surface::configure`) must not wedge the pass profiler's ring
    /// or reuse the potentially-still-mapped readback buffer.
    #[test]
    fn dropped_map_callbacks_reclaim_ring_slots_with_fresh_readbacks() {
        let Some((device, queue)) =
            crate::tests::support::try_timestamp_device_and_queue("Pass Profiler Dropped Map")
        else {
            return;
        };
        let mut profiler = GpuPassProfiler::new(&device, &queue);
        profiler.set_enabled(true);
        profiler.begin_frame(&device);
        profiler.abort_frame();

        let old_flags = match &mut profiler.state {
            ProfilerState::On(Some(hw)) => {
                let flags: Vec<_> = hw.slots.iter().map(|s| Arc::clone(&s.state)).collect();
                for slot in &mut hw.slots {
                    slot.labels.push("wedged-pass");
                    slot.state.store(MAP_IN_FLIGHT, Ordering::Release);
                    let guard = MapCallbackGuard::new(Arc::clone(&slot.state), MAP_DROPPED);
                    drop(guard);
                }
                flags
            }
            _ => panic!("expected hardware timestamp ring on timestamp-capable device"),
        };

        profiler.collect_ready();
        match &profiler.state {
            ProfilerState::On(Some(hw)) => {
                for (slot, old_flag) in hw.slots.iter().zip(&old_flags) {
                    assert_eq!(slot.state.load(Ordering::Acquire), MAP_IDLE);
                    assert_eq!(slot.labels, [] as [&str; 0]);
                    assert!(
                        !Arc::ptr_eq(&slot.state, old_flag),
                        "reclaimed slot must allocate a fresh readback and flag"
                    );
                }
            }
            _ => panic!("expected hardware timestamp ring"),
        }

        profiler.begin_frame(&device);
        assert!(
            profiler.pass_writes("recovered-pass").is_some(),
            "profiler acquires a slot again after dropped map callbacks"
        );
        profiler.abort_frame();
    }
}
