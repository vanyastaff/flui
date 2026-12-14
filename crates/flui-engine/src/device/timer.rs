//! How long a slot's frame ran on the GPU (ADR-0388).
//!
//! A frame is bracketed by two empty compute passes that write a timestamp
//! at their start: the first before the frame's clear, the second after its
//! last pass. The pair is resolved and copied into a readback buffer the
//! encoder maps once it is submitted, and a later frame of the slot reads the
//! ticks back, converts them with the queue's timestamp period and publishes
//! the [`GpuFrameTime`] of the frame's epoch. Nothing waits for the GPU: a
//! frame that finds every entry of the ring still in flight goes untimed.
//!
//! Only `Features::TIMESTAMP_QUERY` is needed, not
//! `TIMESTAMP_QUERY_INSIDE_ENCODERS`, since the timestamps are pass
//! timestamps. On a tile-based GPU (Apple, Mali) the passes between the two
//! timestamps are not guaranteed to run between them in order, so the time
//! is approximate there.

use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

use flui_foundation::FrameEpoch;

use crate::executor::GpuFrameTime;

/// How many frames of one slot can be timed while the GPU has not answered
/// the earliest: past it a frame goes untimed.
pub(crate) const GPU_TIMER_RING: usize = 3;

/// The two timestamps of one frame, eight bytes each.
const TIMESTAMPS: u32 = 2;
/// Total timestamp slots in one timer's shared `QuerySet`. Keeping the ring in
/// one query set uses one `MTLCounterSampleBuffer` per slot on Metal, where a
/// process hits silent device loss past 32 counter sample buffers.
const RING_QUERIES: u32 = (GPU_TIMER_RING as u32) * TIMESTAMPS;
const RESOLVED_BYTES: wgpu::BufferAddress =
    TIMESTAMPS as wgpu::BufferAddress * wgpu::QUERY_SIZE as wgpu::BufferAddress;

/// What the readback's map callback reported, written from whichever thread
/// polls the device (wgpu's callbacks are `Send`).
const MAP_PENDING: u8 = 0;
const MAP_DONE: u8 = 1;
const MAP_FAILED: u8 = 2;
const MAP_DROPPED: u8 = 3;

/// Marks a mapping state with `dropped_state` if wgpu drops a `map_async` or
/// `map_buffer_on_submit` callback without invoking it (wgpu 30.0.x drops
/// callbacks during `Surface::configure` while leaving the buffer mapped).
pub(super) struct MapCallbackGuard {
    state: Arc<AtomicU8>,
    dropped_state: u8,
    settled: bool,
}

impl MapCallbackGuard {
    pub(super) fn new(state: Arc<AtomicU8>, dropped_state: u8) -> Self {
        Self {
            state,
            dropped_state,
            settled: false,
        }
    }

    pub(super) fn settle(mut self, state: u8) {
        self.settled = true;
        self.state.store(state, Ordering::Release);
    }
}

impl Drop for MapCallbackGuard {
    fn drop(&mut self) {
        if !self.settled {
            self.state.store(self.dropped_state, Ordering::Release);
        }
    }
}

fn query_base(index: usize) -> u32 {
    u32::try_from(index).expect("BUG: ring index fits in u32") * TIMESTAMPS
}

/// Where one entry of the ring stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Use {
    Free,
    /// Encoded into the frame of `epoch`, not submitted yet. An entry still
    /// here when the slot's next frame begins belonged to a frame that never
    /// reported its submission, and gets a new readback.
    Encoded(FrameEpoch),
    /// Submitted with the frame of `epoch`: its readback maps once the GPU
    /// finished the frame.
    Submitted(FrameEpoch),
}

struct Entry {
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    mapped: Arc<AtomicU8>,
    in_use: Use,
}

/// A timed frame's entry, from [`FrameGpuTimer::begin`] to
/// [`FrameGpuTimer::submitted`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TimedFrame(usize);

/// One slot's frame timer. Built for a device that has
/// `Features::TIMESTAMP_QUERY`, and dropped with the device or the slot.
pub(crate) struct FrameGpuTimer {
    /// The device the entries are on, where a reclaimed entry's new readback
    /// is created.
    device: wgpu::Device,
    /// Shared across all ring entries: entry `i` owns slots
    /// `i * TIMESTAMPS..(i + 1) * TIMESTAMPS`.
    queries: wgpu::QuerySet,
    entries: [Entry; GPU_TIMER_RING],
    /// Nanoseconds per timestamp tick (`Queue::get_timestamp_period`).
    period_ns: f64,
    /// Times read back and not taken yet, oldest first.
    ready: [Option<GpuFrameTime>; GPU_TIMER_RING],
}

impl FrameGpuTimer {
    /// A timer on `device`, or `None` when it cannot write timestamps or its
    /// queue reports no positive, finite tick period.
    pub(crate) fn try_new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return None;
        }
        let period_ns = f64::from(queue.get_timestamp_period());
        if !(period_ns.is_finite() && period_ns > 0.0) {
            return None;
        }
        let queries = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("FLUI Frame GPU Timestamps"),
            ty: wgpu::QueryType::Timestamp,
            count: RING_QUERIES,
        });
        let entry = || Entry {
            resolve: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("FLUI Frame GPU Timestamps Resolve"),
                size: RESOLVED_BYTES,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            readback: readback_buffer(device),
            mapped: Arc::new(AtomicU8::new(MAP_PENDING)),
            in_use: Use::Free,
        };
        Some(Self {
            device: device.clone(),
            queries,
            entries: [entry(), entry(), entry()],
            period_ns,
            ready: [None; GPU_TIMER_RING],
        })
    }

    /// Start timing the frame of `epoch`, first in `encoder`; `None` while
    /// every entry is in flight.
    pub(crate) fn begin(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        epoch: FrameEpoch,
    ) -> Option<TimedFrame> {
        for entry in &mut self.entries {
            if matches!(entry.in_use, Use::Encoded(_)) {
                // Its frame never reported a submission. Usually its encoder
                // was dropped with the mapping, but a panic after the queue
                // took it leaves the mapping live: a new readback and flag
                // leave whatever that mapping does to the old ones.
                entry.readback = readback_buffer(&self.device);
                entry.mapped = Arc::new(AtomicU8::new(MAP_PENDING));
                entry.in_use = Use::Free;
            }
        }
        let index = self
            .entries
            .iter()
            .position(|entry| entry.in_use == Use::Free)?;
        let entry = &mut self.entries[index];
        timestamp_pass(encoder, &self.queries, query_base(index));
        entry.in_use = Use::Encoded(epoch);
        Some(TimedFrame(index))
    }

    /// End the frame `timed` names, last in `encoder`: its second timestamp,
    /// the resolve, and the readback mapped once the encoder is submitted.
    pub(crate) fn end(&mut self, encoder: &mut wgpu::CommandEncoder, timed: TimedFrame) {
        let base = query_base(timed.0);
        let entry = &mut self.entries[timed.0];
        timestamp_pass(encoder, &self.queries, base + 1);
        encoder.resolve_query_set(&self.queries, base..(base + TIMESTAMPS), &entry.resolve, 0);
        encoder.copy_buffer_to_buffer(&entry.resolve, 0, &entry.readback, 0, RESOLVED_BYTES);
        entry.mapped.store(MAP_PENDING, Ordering::Release);
        let guard = MapCallbackGuard::new(Arc::clone(&entry.mapped), MAP_DROPPED);
        encoder.map_buffer_on_submit(&entry.readback, wgpu::MapMode::Read, .., move |result| {
            let state = if result.is_ok() { MAP_DONE } else { MAP_FAILED };
            guard.settle(state);
        });
    }

    /// The encoder holding `timed` was submitted.
    pub(crate) fn submitted(&mut self, timed: TimedFrame) {
        let entry = &mut self.entries[timed.0];
        if let Use::Encoded(epoch) = entry.in_use {
            entry.in_use = Use::Submitted(epoch);
        }
    }

    /// Read back every submitted frame the GPU has finished, into the times
    /// [`Self::take`] hands out. A readback that failed to map (the device
    /// was lost) frees its entry with no time.
    pub(crate) fn collect(&mut self) {
        for index in 0..GPU_TIMER_RING {
            let entry = &mut self.entries[index];
            let Use::Submitted(epoch) = entry.in_use else {
                continue;
            };
            let time = match entry.mapped.load(Ordering::Acquire) {
                MAP_DONE => {
                    let ticks = entry
                        .readback
                        .slice(..)
                        .get_mapped_range()
                        .ok()
                        .and_then(|bytes| ticks_between(&bytes));
                    entry.readback.unmap();
                    ticks.and_then(|ticks| duration_of(ticks, self.period_ns))
                }
                MAP_FAILED => None,
                MAP_DROPPED => {
                    // wgpu may leave the buffer mapped when it drops the
                    // callback, so replace the readback before reusing this
                    // ring entry.
                    entry.readback = readback_buffer(&self.device);
                    entry.mapped = Arc::new(AtomicU8::new(MAP_PENDING));
                    None
                }
                _ => continue,
            };
            entry.in_use = Use::Free;
            if let Some(gpu) = time {
                self.publish(GpuFrameTime::new(epoch, gpu));
            }
        }
    }

    /// The oldest time read back and not taken yet.
    pub(crate) fn take(&mut self) -> Option<GpuFrameTime> {
        let taken = self.ready[0].take();
        self.ready.rotate_left(1);
        taken
    }

    /// Queue `time` for [`Self::take`], oldest epoch first. A queue nobody
    /// took from drops its oldest time for the new one.
    fn publish(&mut self, time: GpuFrameTime) {
        if self.ready.iter().all(Option::is_some) {
            let _oldest = self.take();
        }
        if let Some(free) = self.ready.iter_mut().find(|ready| ready.is_none()) {
            *free = Some(time);
        }
        self.ready
            .sort_unstable_by_key(|ready| ready.map_or(u64::MAX, |time| time.epoch.get()));
    }
}

/// A readback the resolved timestamps are copied into and mapped from.
fn readback_buffer(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("FLUI Frame GPU Timestamps Readback"),
        size: RESOLVED_BYTES,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// An empty compute pass that writes timestamp `index` of `queries` at its
/// start: a pass timestamp, which needs no `TIMESTAMP_QUERY_INSIDE_ENCODERS`.
fn timestamp_pass(encoder: &mut wgpu::CommandEncoder, queries: &wgpu::QuerySet, index: u32) {
    let _pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
        label: Some("FLUI Frame GPU Timestamp"),
        timestamp_writes: Some(wgpu::ComputePassTimestampWrites {
            query_set: queries,
            beginning_of_pass_write_index: Some(index),
            end_of_pass_write_index: None,
        }),
    });
}

/// The ticks from the first to the second of the two little-endian
/// timestamps in `resolved`; `None` unless the second is later (a counter
/// that wrapped or was reset between the passes, or two stamps that were
/// never written and resolved as zero).
fn ticks_between(resolved: &[u8]) -> Option<u64> {
    let tick = |at: usize| -> Option<u64> {
        let word: [u8; 8] = resolved.get(at..at + 8)?.try_into().ok()?;
        Some(u64::from_le_bytes(word))
    };
    tick(8)?.checked_sub(tick(0)?).filter(|&ticks| ticks > 0)
}

/// `ticks` of `period_ns` nanoseconds each, or `None` when the product is not
/// a time (a period of zero or one that is not finite, a value past
/// `Duration::MAX`).
fn duration_of(ticks: u64, period_ns: f64) -> Option<std::time::Duration> {
    #[expect(
        clippy::cast_precision_loss,
        reason = "a frame's ticks are far below 2^53, where f64 is exact; past it the rounding is one part in 2^53"
    )]
    let nanos = ticks as f64 * period_ns;
    if !(nanos.is_finite() && period_ns > 0.0) {
        return None;
    }
    std::time::Duration::try_from_secs_f64(nanos / 1e9).ok()
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    };

    use super::{
        MAP_DONE, MAP_DROPPED, MAP_FAILED, MAP_PENDING, MapCallbackGuard, duration_of,
        ticks_between,
    };

    #[test]
    fn map_callback_guard_marks_dropped_only_when_unsettled() {
        let state = Arc::new(AtomicU8::new(MAP_PENDING));
        let guard = MapCallbackGuard::new(Arc::clone(&state), MAP_DROPPED);
        drop(guard);
        assert_eq!(state.load(Ordering::Acquire), MAP_DROPPED);

        let settled_done = Arc::new(AtomicU8::new(MAP_PENDING));
        MapCallbackGuard::new(Arc::clone(&settled_done), MAP_DROPPED).settle(MAP_DONE);
        assert_eq!(settled_done.load(Ordering::Acquire), MAP_DONE);

        let settled_failed = Arc::new(AtomicU8::new(MAP_PENDING));
        MapCallbackGuard::new(Arc::clone(&settled_failed), MAP_DROPPED).settle(MAP_FAILED);
        assert_eq!(settled_failed.load(Ordering::Acquire), MAP_FAILED);
    }

    #[test]
    fn ticks_convert_through_the_queues_period() {
        assert_eq!(
            duration_of(1_000, 1.0),
            Some(std::time::Duration::from_micros(1))
        );
        assert_eq!(
            duration_of(500, 40.0),
            Some(std::time::Duration::from_micros(20)),
            "a 40 ns tick, as some mobile GPUs report"
        );
        assert_eq!(duration_of(10, 0.0), None, "no period, no time");
        assert_eq!(duration_of(10, f64::NAN), None);
    }

    #[test]
    fn the_ticks_are_the_second_stamp_less_the_first() {
        let resolved = |first: u64, second: u64| {
            let mut bytes = [0_u8; 16];
            bytes[..8].copy_from_slice(&first.to_le_bytes());
            bytes[8..].copy_from_slice(&second.to_le_bytes());
            bytes
        };
        assert_eq!(ticks_between(&resolved(1_000, 1_250)), Some(250));
        assert_eq!(
            ticks_between(&resolved(0x0102, 0x0304)),
            Some(0x0202),
            "little-endian, the first stamp at offset 0"
        );
        assert_eq!(ticks_between(&resolved(7, 7)), None, "no time passed");
        assert_eq!(ticks_between(&resolved(0, 0)), None, "stamps never written");
        assert_eq!(ticks_between(&resolved(9, 3)), None, "a wrapped counter");
        assert_eq!(ticks_between(&[0; 12]), None, "a short readback");
    }
}

#[cfg(test)]
mod frame_tests {
    use flui_foundation::geometry::Rect;
    use flui_layer::{DamageRegion, FullReason, Scene, SceneBuilder};
    use flui_painting::{Canvas, paint::Paint, styling::Color};

    use super::GPU_TIMER_RING;

    fn square() -> Scene {
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 8.0, 8.0),
            &Paint::fill(Color::rgb(255, 0, 0)),
        );
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        builder.build()
    }

    /// The window path's frame protocol times its frames: each frame is read
    /// back by a later one under its own epoch. A frame that fails or panics
    /// before its submission is not timed and gives its entry back, so the
    /// frames after it are timed again, however many fail first.
    ///
    /// Red-check: keep an entry `Encoded` at `begin` instead of freeing it
    /// and, after a ring's worth of failed frames, no frame is timed again.
    #[test]
    fn frames_that_never_submit_give_their_entries_back() {
        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        let mut capture = renderer.retained_capture((16, 16)).expect("capture");
        let scene = square();
        let mut times = Vec::new();
        let mut draw = |capture: &mut crate::headless::RetainedCapture| {
            while let Some(time) = capture.take_gpu_time() {
                times.push(time.epoch.get());
            }
            capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
            let drawn = capture.render_scene(&scene);
            capture
                .read_rgba()
                .expect("the GPU finishes the frame before the next one");
            drawn
        };
        // Epochs 1 and 2 draw, the next RING + 1 fail before their
        // submission and one more panics there, then two draw.
        draw(&mut capture).expect("frame 1 draws");
        draw(&mut capture).expect("frame 2 draws");
        for _ in 0..=GPU_TIMER_RING {
            capture.fail_next_frame_after_record();
            assert!(draw(&mut capture).is_err(), "the injected failure fails");
        }
        capture.panic_after_next_record();
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0287: the test holds the raster frame's own panic"
        )]
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| draw(&mut capture)));
        assert!(unwound.is_err(), "the injected panic unwinds the frame");
        draw(&mut capture).expect("the next frame draws");
        draw(&mut capture).expect("and the one after");
        while let Some(time) = capture.take_gpu_time() {
            times.push(time.epoch.get());
        }
        let failed = u64::try_from(GPU_TIMER_RING).expect("a small ring") + 2;
        if capture.has_frame_timer() {
            assert_eq!(
                times,
                [1, 2, 3 + failed],
                "the drawn frames are timed, the failed and the unwound are not, and the last \
                 is read back by none yet"
            );
        } else {
            assert!(
                times.is_empty(),
                "a device without timestamps times nothing"
            );
        }
    }

    /// A `map_buffer_on_submit` callback dropped without running (as wgpu
    /// 30.0.x does during `Surface::configure`) must not wedge the timer ring
    /// or reuse the potentially-still-mapped readback buffer.
    #[cfg(feature = "testing")]
    #[test]
    fn dropped_map_callbacks_reclaim_ring_entries_with_fresh_readbacks() {
        use std::sync::{Arc, atomic::Ordering};

        use flui_foundation::FrameEpoch;

        use super::{FrameGpuTimer, MAP_DROPPED, MAP_PENDING, MapCallbackGuard, Use};

        let Some((device, queue)) =
            crate::tests::support::try_timestamp_device_and_queue("Frame Timer Dropped Map")
        else {
            return;
        };
        let mut timer = FrameGpuTimer::try_new(&device, &queue).expect("timestamp timer");
        let old_flags: Vec<_> = timer
            .entries
            .iter()
            .map(|entry| Arc::clone(&entry.mapped))
            .collect();

        for (index, entry) in timer.entries.iter_mut().enumerate() {
            entry.mapped.store(MAP_PENDING, Ordering::Release);
            entry.in_use = Use::Submitted(FrameEpoch::from_raw((index as u64) + 1));
            let guard = MapCallbackGuard::new(Arc::clone(&entry.mapped), MAP_DROPPED);
            drop(guard);
        }

        timer.collect();
        for (entry, old_flag) in timer.entries.iter().zip(&old_flags) {
            assert_eq!(
                entry.in_use,
                Use::Free,
                "dropped callback must free its ring entry"
            );
            assert!(
                !Arc::ptr_eq(&entry.mapped, old_flag),
                "reclaimed entry must allocate a fresh readback and flag"
            );
            assert_eq!(entry.mapped.load(Ordering::Acquire), MAP_PENDING);
        }

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Frame Timer Recovery Check"),
        });
        let epoch = FrameEpoch::from_raw(99);
        let timed = timer
            .begin(&mut encoder, epoch)
            .expect("timer ring is usable after dropped callbacks");
        timer.end(&mut encoder, timed);
        let _ = queue.submit(std::iter::once(encoder.finish()));
        timer.submitted(timed);
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        timer.collect();
        assert_eq!(timer.entries[timed.0].in_use, Use::Free);
    }
}
