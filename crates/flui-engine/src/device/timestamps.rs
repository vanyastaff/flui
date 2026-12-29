//! One timestamp ring per slot (ADR-0459, ADR-0516): every GPU time the
//! engine publishes, the frame's own and its passes', is written, resolved and
//! read back through it.
//!
//! A frame claims an entry of the ring and lends its encoder the entry's
//! queries ([`PassStamps`]): each render pass of the frame takes a pair and
//! stamps its own begin and end. The frame's time runs from the earliest begin
//! to the latest end, so it holds where passes run side by side, as on a
//! tile-based GPU. The frame's encoder writes timestamps only:
//! [`GpuTimestamps::resolve_and_copy`] resolves them in a second command buffer
//! and copies them to the readback in a third, all three in the frame's one
//! submission. The second buffer starts after the frame's passes, where a
//! resolve reads the stamps on Metal (gfx-rs/wgpu#11237), and the copy is apart
//! from the resolve, which on Vulkan reads zeros otherwise
//! (gfx-rs/wgpu#6406). A later frame of the slot reads the entry back and
//! publishes a time only where every stamp it rests on was written: nothing
//! waits for the GPU, and a frame that finds every entry in flight goes
//! untimed.
//!
//! Only `Features::TIMESTAMP_QUERY` is needed: every stamp is a pass
//! timestamp. A device without it gets no ring, so it creates no query set
//! and times nothing.

use flui_foundation::ShortSort as _;
use std::sync::{
    Arc,
    atomic::{AtomicU8, AtomicU64, Ordering},
};

use flui_foundation::FrameEpoch;

use super::encoder::FrameEncoder;
use flui_foundation::GpuFrameTime;

/// How many frames of one slot can be timed while the GPU has not answered
/// the earliest: past it a frame goes untimed.
pub(crate) const RING: usize = 3;

/// How many passes of one frame carry stamps. A frame with more has no time,
/// since a pass without stamps may be the one that ends last, and the slot
/// says so once.
pub(crate) const PASS_PAIRS: usize = 128;

/// One entry's queries: a begin and an end for each pass.
const ENTRY_QUERIES: u32 = 2 * PASS_PAIRS as u32;
/// Every entry's queries in one query set: one `MTLCounterSampleBuffer` per
/// slot on Metal, where a process loses its device past 32 of them. wgpu
/// allows a set 4096 queries.
const RING_QUERIES: u32 = RING as u32 * ENTRY_QUERIES;
const QUERY_BYTES: wgpu::BufferAddress = wgpu::QUERY_SIZE as wgpu::BufferAddress;
/// One entry's resolve and readback buffers.
const ENTRY_BYTES: wgpu::BufferAddress = ENTRY_QUERIES as wgpu::BufferAddress * QUERY_BYTES;

/// What the readback's map callback reported, written from whichever thread
/// polls the device (wgpu's callbacks are `Send`).
const MAP_PENDING: u8 = 0;
const MAP_DONE: u8 = 1;
const MAP_FAILED: u8 = 2;
const MAP_DROPPED: u8 = 3;

/// Marks a mapping state with `dropped_state` if wgpu drops a
/// `map_buffer_on_submit` callback without invoking it (wgpu drops the
/// callbacks of a command buffer that is never submitted, and wgpu 30.0.x
/// dropped them during `Surface::configure` while leaving the buffer mapped).
struct MapCallbackGuard {
    state: Arc<AtomicU8>,
    dropped_state: u8,
    settled: bool,
}

impl MapCallbackGuard {
    fn new(state: Arc<AtomicU8>, dropped_state: u8) -> Self {
        Self {
            state,
            dropped_state,
            settled: false,
        }
    }

    fn settle(mut self, state: u8) {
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
    u32::try_from(index).expect("BUG: ring index fits in u32") * ENTRY_QUERIES
}

/// The ticks from `begin` to `end`, or `None` when the pair is no time: a
/// stamp left 0 (never written, or a counter that reads zeros), or an `end`
/// not after `begin` (a counter that wrapped or reset between them, or a
/// host whose stamps are quantized coarser than the work, which reads
/// `end == begin`). A pass of such a pair has no time of its own; the
/// frame's rests on its earliest begin and latest end.
pub(crate) fn kept_pair(begin: u64, end: u64) -> Option<u64> {
    if begin == 0 || end == 0 {
        return None;
    }
    end.checked_sub(begin).filter(|&ticks| ticks > 0)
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

/// The little-endian timestamp at query `index` of a resolved entry; `None`
/// past its end.
fn stamp(resolved: &[u8], index: usize) -> Option<u64> {
    let at = index.checked_mul(8)?;
    let word: [u8; 8] = resolved.get(at..at.checked_add(8)?)?.try_into().ok()?;
    Some(u64::from_le_bytes(word))
}

/// The stamp at `index` of a resolved entry when the GPU wrote it for this
/// frame. 0 is a query never written, `u64::MAX` is Metal's
/// `MTLCounterErrorValue`, and the value `previous` holds is the one an
/// earlier frame left: Metal resets no query, so one its driver skips keeps
/// what it had.
fn written(resolved: &[u8], previous: &[u64], index: usize) -> Option<u64> {
    let value = stamp(resolved, index)?;
    (value != 0 && value != u64::MAX && previous.get(index) != Some(&value)).then_some(value)
}

/// What each query of an entry held when it was last read back, as far as
/// anyone read it: the values a frame's own stamps are told from.
struct LastStamps {
    values: Box<[u64]>,
    /// The queries whose values are known, counted from the first.
    known: usize,
}

impl LastStamps {
    /// The queries of a new set, which hold nothing.
    fn unwritten() -> Self {
        Self {
            values: vec![0; ENTRY_QUERIES as usize].into_boxed_slice(),
            known: ENTRY_QUERIES as usize,
        }
    }

    /// A frame wrote queries nobody read: an old stamp now looks like a new
    /// one.
    fn forget(&mut self) {
        self.known = 0;
    }

    /// Keeps what the first `queries` queries hold now.
    fn keep(&mut self, resolved: &[u8], queries: usize) {
        for (at, value) in self.values.iter_mut().enumerate().take(queries) {
            *value = stamp(resolved, at).unwrap_or(0);
        }
        self.known = self.known.max(queries);
    }
}

/// What one encoded or submitted frame of an entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamped {
    epoch: FrameEpoch,
    /// The arm generation the frame was encoded under: its pass scopes are
    /// read back only while the ring is still under it.
    generation: u64,
    /// The passes of the frame that carry stamps, at most [`PASS_PAIRS`].
    passes: u32,
    /// The frame had more passes than [`PASS_PAIRS`], so it has no time.
    overflowed: bool,
    /// The frame's stamps and its readback were handed to a submission, which
    /// the queue may have taken even where the frame then unwound.
    offered: bool,
    /// The order the frames were submitted in, which is the order they are
    /// read back in.
    sequence: u64,
    /// The frame's error window recorded a GPU fault, so the frame was never
    /// committed or shown and its stamps publish nothing once mapped.
    faulted: bool,
    /// When the queue took the frame: the CPU side of a Tracy calibration.
    #[cfg(all(feature = "tracy", not(target_arch = "wasm32")))]
    submitted_at: Option<web_time::Instant>,
}

/// Where one entry of the ring stands; the ring is its one owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Use {
    Free,
    /// Encoded into a frame not submitted yet. An entry still here when the
    /// slot's next frame begins belonged to a frame that never reported its
    /// submission, and gets a new readback.
    Encoded(Stamped),
    /// Submitted with its frame: its readback maps once the GPU finished.
    Submitted(Stamped),
}

struct Entry {
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    mapped: Arc<AtomicU8>,
    in_use: Use,
    drawn: Arc<Drawn>,
    last: LastStamps,
    /// The label of each pass of the frame, empty for a pass nobody named.
    #[cfg(any(
        feature = "testing",
        all(feature = "tracy", not(target_arch = "wasm32"))
    ))]
    labels: Vec<&'static str>,
}

impl Entry {
    fn new(device: &wgpu::Device) -> Self {
        Self {
            resolve: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("FLUI GPU Timestamps Resolve"),
                size: ENTRY_BYTES,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            readback: readback_buffer(device),
            mapped: Arc::new(AtomicU8::new(MAP_PENDING)),
            in_use: Use::Free,
            drawn: Arc::default(),
            last: LastStamps::unwritten(),
            #[cfg(any(
                feature = "testing",
                all(feature = "tracy", not(target_arch = "wasm32"))
            ))]
            labels: Vec::with_capacity(PASS_PAIRS),
        }
    }

    /// Frees the entry with a readback no mapping can still reach: the old
    /// one may be mapped or about to be, by a callback wgpu kept or dropped.
    /// A pass of the frame still being recorded marks the old [`Drawn`].
    fn reclaim(&mut self, device: &wgpu::Device) {
        self.readback = readback_buffer(device);
        self.mapped = Arc::new(AtomicU8::new(MAP_PENDING));
        self.drawn = Arc::default();
        self.in_use = Use::Free;
    }
}

/// A frame's claim on an entry, from [`GpuTimestamps::begin`] to
/// [`GpuTimestamps::submitted`] or [`GpuTimestamps::abandon`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TimedFrame(usize);

/// Which passes of a frame issued a draw, by pair. A pass sets its bit as it
/// ends, on whichever thread recorded it.
#[derive(Debug, Default)]
struct Drawn([AtomicU64; PASS_PAIRS.div_ceil(64)]);

impl Drawn {
    fn mark(&self, pair: usize) {
        if let Some(word) = self.0.get(pair / 64) {
            word.fetch_or(1 << (pair % 64), Ordering::Relaxed);
        }
    }

    fn has(&self, pair: usize) -> bool {
        self.0
            .get(pair / 64)
            .is_some_and(|word| word.load(Ordering::Relaxed) & (1 << (pair % 64)) != 0)
    }

    fn clear(&self) {
        for word in &self.0 {
            word.store(0, Ordering::Relaxed);
        }
    }
}

/// The stamps of one frame's passes, lent to the frame's encoder until its
/// last pass: each pass takes the next pair of the entry's queries.
#[derive(Debug)]
pub(crate) struct PassStamps {
    queries: wgpu::QuerySet,
    /// The query of the first pass's begin.
    first: u32,
    used: u32,
    overflowed: bool,
    drawn: Arc<Drawn>,
    #[cfg(any(
        feature = "testing",
        all(feature = "tracy", not(target_arch = "wasm32"))
    ))]
    labels: Vec<&'static str>,
}

impl PassStamps {
    /// The stamp of the next pass, named `label` for the reader of pass
    /// scopes when it is not empty. `None` past [`PASS_PAIRS`], which leaves
    /// the whole frame without a time.
    pub(crate) fn next(&mut self, label: &'static str) -> Option<PassStamp> {
        let pair = usize::try_from(self.used).expect("BUG: a pass count fits in usize");
        if pair >= PASS_PAIRS {
            self.overflowed = true;
            return None;
        }
        #[cfg(any(
            feature = "testing",
            all(feature = "tracy", not(target_arch = "wasm32"))
        ))]
        self.labels.push(label);
        #[cfg(not(any(
            feature = "testing",
            all(feature = "tracy", not(target_arch = "wasm32"))
        )))]
        let _ = label;
        let begin = self.first + 2 * self.used;
        self.used += 1;
        Some(PassStamp {
            queries: self.queries.clone(),
            begin,
            pair,
            drawn: Arc::clone(&self.drawn),
        })
    }
}

/// One pass's pair of queries, taken on the frame's thread in the frame's
/// order; the pass itself may be recorded on another.
#[derive(Debug, Clone)]
pub(crate) struct PassStamp {
    queries: wgpu::QuerySet,
    begin: u32,
    pair: usize,
    drawn: Arc<Drawn>,
}

impl PassStamp {
    pub(crate) fn writes(&self) -> wgpu::RenderPassTimestampWrites<'_> {
        wgpu::RenderPassTimestampWrites {
            query_set: &self.queries,
            beginning_of_pass_write_index: Some(self.begin),
            end_of_pass_write_index: Some(self.begin + 1),
        }
    }

    /// The pass issued a draw, so the GPU owes both of its stamps.
    pub(crate) fn mark_drawn(&self) {
        self.drawn.mark(self.pair);
    }
}

/// One pass's GPU time read back from a frame (the `testing` kit's reader of
/// pass scopes).
#[cfg(feature = "testing")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PassTime {
    /// The pass's label.
    pub label: &'static str,
    /// How long the pass ran on the GPU.
    pub gpu: std::time::Duration,
}

/// The pass times of the last frame read back under the current arm.
#[cfg(feature = "testing")]
struct PassTimes {
    epoch: Option<FrameEpoch>,
    times: Vec<PassTime>,
}

/// Where [`GpuTimestamps::end`] put the frame's resolve and copy, by command
/// buffer index of the frame's submission.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Placement {
    /// The frame's last command buffer, which holds its last stamp.
    pub(crate) frame: usize,
    pub(crate) resolve: usize,
    pub(crate) copy: usize,
    /// How many passes of the frame carry a pair.
    pub(crate) passes: u32,
}

/// One slot's timestamp ring, built for a device that has
/// `Features::TIMESTAMP_QUERY` and dropped with the device or the slot.
pub(crate) struct GpuTimestamps {
    /// The device the entries are on, where a reclaimed entry's new readback
    /// is created.
    device: wgpu::Device,
    /// Shared across all entries: entry `i` owns queries
    /// `i * ENTRY_QUERIES..(i + 1) * ENTRY_QUERIES`.
    queries: wgpu::QuerySet,
    entries: [Entry; RING],
    /// Nanoseconds per timestamp tick (`Queue::get_timestamp_period`).
    period_ns: f64,
    /// Times read back and not taken yet, oldest first.
    ready: [Option<GpuFrameTime>; RING],
    /// The sequence the next submitted frame takes.
    sequence: u64,
    /// Bumped by every arm and disarm of the pass scopes.
    generation: u64,
    /// Whether a readback delivers the passes that have a name.
    armed: bool,
    /// Whether the `testing` kit armed the pass scopes.
    #[cfg(feature = "testing")]
    armed_by_kit: bool,
    /// Whether the slot already said that a frame had more passes than
    /// [`PASS_PAIRS`].
    overflow_reported: bool,
    #[cfg(feature = "testing")]
    passes: PassTimes,
    #[cfg(all(feature = "tracy", not(target_arch = "wasm32")))]
    zones: super::tracy::SlotZones,
    #[cfg(test)]
    placement: Option<Placement>,
}

impl GpuTimestamps {
    /// A ring on `device`, or `None` when it cannot write timestamps or its
    /// queue reports no positive, finite tick period.
    pub(crate) fn try_new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Box<Self>> {
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return None;
        }
        let period_ns = f64::from(queue.get_timestamp_period());
        if !(period_ns.is_finite() && period_ns > 0.0) {
            return None;
        }
        let queries = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("FLUI GPU Timestamps"),
            ty: wgpu::QueryType::Timestamp,
            count: RING_QUERIES,
        });
        Some(Box::new(Self {
            device: device.clone(),
            queries,
            entries: [Entry::new(device), Entry::new(device), Entry::new(device)],
            period_ns,
            ready: [None; RING],
            sequence: 0,
            generation: 0,
            armed: false,
            #[cfg(feature = "testing")]
            armed_by_kit: false,
            overflow_reported: false,
            #[cfg(feature = "testing")]
            passes: PassTimes {
                epoch: None,
                times: Vec::with_capacity(PASS_PAIRS),
            },
            #[cfg(all(feature = "tracy", not(target_arch = "wasm32")))]
            zones: super::tracy::SlotZones::new(device, period_ns),
            #[cfg(test)]
            placement: None,
        }))
    }

    /// Arms or disarms the pass scopes from the next frame on: the
    /// `testing` kit's reader. Arming and disarming each start a generation,
    /// so a frame encoded under another arm delivers no pass scopes.
    ///
    /// Only the `testing` kit and the `tracy` feature read pass scopes, so in
    /// a build with neither nothing arms them, and this function and the
    /// readers of pass scopes are compiled out: built without the gate, the
    /// default build's `clippy --all-targets -D warnings` refuses them as
    /// dead code. Check the default build, `--features testing` and
    /// `--features tracy` after a change here.
    #[cfg(feature = "testing")]
    pub(crate) fn arm_pass_scopes(&mut self, armed: bool) {
        self.armed_by_kit = armed;
        self.rearm();
    }

    /// Whether the next frame's named passes are read, starting a generation when
    /// that changed since the last frame and dropping any pass times collected
    /// under the previous arm.
    fn rearm(&mut self) {
        #[cfg(feature = "testing")]
        let by_kit = self.armed_by_kit;
        #[cfg(not(feature = "testing"))]
        let by_kit = false;
        #[cfg(all(feature = "tracy", not(target_arch = "wasm32")))]
        let by_viewer = super::tracy::SlotZones::viewer_connected();
        #[cfg(not(all(feature = "tracy", not(target_arch = "wasm32"))))]
        let by_viewer = false;
        let armed = by_kit || by_viewer;
        if armed != self.armed {
            self.armed = armed;
            self.generation = self.generation.wrapping_add(1);
            #[cfg(feature = "testing")]
            {
                self.passes.epoch = None;
                self.passes.times.clear();
            }
        }
    }

    /// Claims an entry for the frame of `epoch`: an entry a frame left
    /// encoded is reclaimed first. `None` while every entry is in flight.
    fn claim(&mut self, epoch: FrameEpoch) -> Option<usize> {
        for entry in &mut self.entries {
            if matches!(entry.in_use, Use::Encoded(_)) {
                // Its frame never reported a submission. Usually its encoder
                // was dropped with the mapping, but a panic after the queue
                // took it leaves the mapping live: a new readback and flag
                // leave whatever that mapping does to the old ones.
                if matches!(entry.in_use, Use::Encoded(stamped) if stamped.offered) {
                    entry.last.forget();
                }
                entry.reclaim(&self.device);
            }
        }
        let index = self
            .entries
            .iter()
            .position(|entry| entry.in_use == Use::Free)?;
        self.entries[index].in_use = Use::Encoded(Stamped {
            epoch,
            generation: self.generation,
            passes: 0,
            overflowed: false,
            offered: false,
            sequence: 0,
            faulted: false,
            #[cfg(all(feature = "tracy", not(target_arch = "wasm32")))]
            submitted_at: None,
        });
        Some(index)
    }

    /// Starts timing the frame of `epoch`: every render pass `encoder` begins
    /// from here to [`Self::close_frame`] stamps its begin and its end.
    /// `None` while every entry is in flight.
    pub(crate) fn begin(
        &mut self,
        encoder: &mut FrameEncoder,
        epoch: FrameEpoch,
    ) -> Option<TimedFrame> {
        self.rearm();
        let index = self.claim(epoch)?;
        let entry = &mut self.entries[index];
        entry.drawn.clear();
        #[cfg(any(
            feature = "testing",
            all(feature = "tracy", not(target_arch = "wasm32"))
        ))]
        let labels = {
            let mut labels = std::mem::take(&mut entry.labels);
            labels.clear();
            labels.reserve(PASS_PAIRS);
            labels
        };
        encoder.stamp_passes(PassStamps {
            queries: self.queries.clone(),
            first: query_base(index),
            used: 0,
            overflowed: false,
            drawn: Arc::clone(&entry.drawn),
            #[cfg(any(
                feature = "testing",
                all(feature = "tracy", not(target_arch = "wasm32"))
            ))]
            labels,
        });
        Some(TimedFrame(index))
    }

    /// Ends the stamps of the frame `timed` names, before any untallied
    /// post-composition overlay pass begins (ADR-0459 §4). `None` when the
    /// frame began no pass: it has no time, and its entry is free again.
    pub(crate) fn close_frame(
        &mut self,
        encoder: &mut FrameEncoder,
        timed: TimedFrame,
    ) -> Option<TimedFrame> {
        let stamps = encoder.take_stamps();
        let entry = &mut self.entries[timed.0];
        let Some(stamps) = stamps else {
            entry.in_use = Use::Free;
            return None;
        };
        #[cfg(any(
            feature = "testing",
            all(feature = "tracy", not(target_arch = "wasm32"))
        ))]
        {
            entry.labels = stamps.labels;
        }
        if stamps.used == 0 {
            entry.in_use = Use::Free;
            return None;
        }
        if let Use::Encoded(stamped) = &mut entry.in_use {
            stamped.passes = stamps.used;
            stamped.overflowed = stamps.overflowed;
        }
        if stamps.overflowed && !self.overflow_reported {
            self.overflow_reported = true;
            tracing::warn!(
                target: "flui.gpu",
                limit = PASS_PAIRS,
                "a frame has more passes than the slot's timestamp ring stamps; such a frame has no GPU time"
            );
        }
        Some(timed)
    }

    /// Appends the resolve command buffer and the readback copy command buffer
    /// for `timed` after the frame's command buffer has finished its passes.
    pub(crate) fn resolve_and_copy(&mut self, encoder: &mut FrameEncoder, timed: TimedFrame) {
        let index = timed.0;
        let base = query_base(index);
        let entry = &mut self.entries[index];
        let Use::Encoded(stamped) = &mut entry.in_use else {
            unreachable!("BUG: a closed frame's entry stays encoded until its submission");
        };
        stamped.offered = true;
        let passes = stamped.passes;
        let count = 2 * passes;
        // Not in the frame's own buffer (gfx-rs/wgpu#11237).
        let resolve = encoder.split();
        #[cfg(test)]
        let frame = resolve - 1;
        encoder
            .untallied()
            .resolve_query_set(&self.queries, base..base + count, &entry.resolve, 0);
        // Not in the resolve's buffer (gfx-rs/wgpu#6406).
        let copy = encoder.split();
        encoder.untallied().copy_buffer_to_buffer(
            &entry.resolve,
            0,
            &entry.readback,
            0,
            u64::from(count) * QUERY_BYTES,
        );
        entry.mapped.store(MAP_PENDING, Ordering::Release);
        let guard = MapCallbackGuard::new(Arc::clone(&entry.mapped), MAP_DROPPED);
        encoder.untallied().map_buffer_on_submit(
            &entry.readback,
            wgpu::MapMode::Read,
            ..,
            move |result| {
                guard.settle(if result.is_ok() { MAP_DONE } else { MAP_FAILED });
            },
        );
        #[cfg(test)]
        {
            self.placement = Some(Placement {
                frame,
                resolve,
                copy,
                passes,
            });
        }
        #[cfg(not(test))]
        let _ = (resolve, copy);
    }

    /// Ends the frame `timed` names in `encoder`: its stamps, then the
    /// resolve in a command buffer of its own and the copy to the readback,
    /// mapped once submitted, in another.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn end(&mut self, encoder: &mut FrameEncoder, timed: TimedFrame) {
        let timed = self
            .close_frame(encoder, timed)
            .expect("the frame began a pass");
        self.resolve_and_copy(encoder, timed);
    }

    /// The queue admitted the submission holding `timed`: the one point its
    /// entry becomes submitted.
    pub(crate) fn submitted(&mut self, timed: TimedFrame) {
        let sequence = self.sequence;
        let entry = &mut self.entries[timed.0];
        if let Use::Encoded(mut stamped) = entry.in_use {
            stamped.sequence = sequence;
            #[cfg(all(feature = "tracy", not(target_arch = "wasm32")))]
            {
                stamped.submitted_at = Some(web_time::Instant::now());
            }
            entry.in_use = Use::Submitted(stamped);
            self.sequence = sequence.wrapping_add(1);
        }
    }

    /// Marks an already-submitted `timed` entry as belonging to a frame whose
    /// error window faulted: the entry stays in flight until its readback maps
    /// so no later frame aliases its queries or resolve buffer, and publishes
    /// nothing when harvested.
    pub(crate) fn fault_submitted(&mut self, timed: TimedFrame) {
        if let Use::Submitted(stamped) = &mut self.entries[timed.0].in_use {
            stamped.faulted = true;
        }
    }

    /// The submission holding `timed` was refused or never made: its entry is
    /// free again, with a readback no mapping of the refused work reaches.
    pub(crate) fn abandon(&mut self, timed: TimedFrame) {
        let entry = &mut self.entries[timed.0];
        if matches!(entry.in_use, Use::Encoded(_)) {
            entry.reclaim(&self.device);
        }
    }

    /// The submitted entry submitted first.
    fn oldest_submitted(&self) -> Option<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| match entry.in_use {
                Use::Submitted(stamped) => Some((stamped.sequence, index)),
                Use::Free | Use::Encoded(_) => None,
            })
            .min()
            .map(|(_, index)| index)
    }

    /// Reads back every submitted frame the GPU has finished, oldest first,
    /// stopping at the first still in flight so every reader sees frames in
    /// the order they were submitted. A readback that failed to map (the
    /// device was lost) frees its entry with no time.
    pub(crate) fn collect(&mut self) {
        while let Some(index) = self.oldest_submitted() {
            let entry = &mut self.entries[index];
            let Use::Submitted(stamped) = entry.in_use else {
                unreachable!("BUG: oldest_submitted answers a submitted entry");
            };
            match entry.mapped.load(Ordering::Acquire) {
                MAP_DONE => {
                    // Copied out, so the readback unmaps before anything is
                    // published: a reader runs no code while it is mapped.
                    let mut resolved = [0_u8; ENTRY_BYTES as usize];
                    let copied =
                        entry
                            .readback
                            .slice(..)
                            .get_mapped_range()
                            .ok()
                            .and_then(|bytes| {
                                resolved.get_mut(..bytes.len())?.copy_from_slice(&bytes);
                                Some(())
                            });
                    entry.readback.unmap();
                    entry.in_use = Use::Free;
                    if copied.is_some() {
                        self.read(index, stamped, &resolved);
                    } else {
                        self.entries[index].last.forget();
                    }
                }
                MAP_FAILED => {
                    entry.last.forget();
                    entry.in_use = Use::Free;
                }
                // wgpu may leave the buffer mapped when it drops the
                // callback, so the entry takes a new readback.
                MAP_DROPPED => {
                    entry.last.forget();
                    entry.reclaim(&self.device);
                }
                _ => return,
            }
        }
    }

    /// Takes a readback of the entry `index`: publishes what `stamped`'s
    /// frame has to tell, and keeps the values it read for the entry's next
    /// frames to tell their stamps from. A frame that wrote a query whose
    /// last value is not known publishes nothing.
    fn read(&mut self, index: usize, stamped: Stamped, resolved: &[u8]) {
        let queries = 2 * stamped.passes as usize;
        let last = &mut self.entries[index].last;
        if !stamped.faulted && queries <= last.known {
            let values = std::mem::take(&mut last.values);
            self.publish_stamps(index, stamped, resolved, &values);
            self.entries[index].last.values = values;
        }
        self.entries[index].last.keep(resolved, queries);
    }

    /// The earliest begin and the latest end of `stamped`'s passes, or `None`
    /// when a stamp the time rests on is missing. Every pass writes its
    /// begin; only one that drew nothing may lack its end (on an Apple M1 a
    /// pass that only clears does). A frame timed without the stamp of a pass
    /// that drew could come out short.
    fn span(
        &self,
        index: usize,
        stamped: Stamped,
        resolved: &[u8],
        previous: &[u64],
    ) -> Option<(u64, u64)> {
        if stamped.overflowed {
            return None;
        }
        let (mut first, mut last) = (u64::MAX, 0);
        for pair in 0..stamped.passes as usize {
            let begin = written(resolved, previous, 2 * pair)?;
            first = first.min(begin);
            match written(resolved, previous, 2 * pair + 1) {
                Some(end) if end >= begin => last = last.max(end),
                None if !self.entries[index].drawn.has(pair) => {}
                _ => return None,
            }
        }
        kept_pair(first, last).map(|_| (first, last))
    }

    /// Publishes what the resolved stamps of `stamped`'s frame hold: its GPU
    /// time, and the times of its named passes when it was encoded under the
    /// current arm.
    fn publish_stamps(
        &mut self,
        index: usize,
        stamped: Stamped,
        resolved: &[u8],
        previous: &[u64],
    ) {
        let frame = self.span(index, stamped, resolved, previous);
        if let Some((begin, end)) = frame
            && let Some(gpu) = duration_of(end - begin, self.period_ns)
        {
            self.publish(GpuFrameTime::new(stamped.epoch, gpu));
        }
        #[cfg(any(
            feature = "testing",
            all(feature = "tracy", not(target_arch = "wasm32"))
        ))]
        {
            let scopes_current = self.armed && stamped.generation == self.generation;
            let passes = if scopes_current { stamped.passes } else { 0 };
            let named = self.entries[index]
                .labels
                .iter()
                .take(passes as usize)
                .enumerate()
                .filter(|(_, label)| !label.is_empty())
                .filter_map(|(pair, &label)| {
                    let begin = written(resolved, previous, 2 * pair)?;
                    let end = written(resolved, previous, 2 * pair + 1)?;
                    Some((label, begin, end))
                });
            #[cfg(feature = "testing")]
            if scopes_current {
                self.passes.epoch = Some(stamped.epoch);
                self.passes.times.clear();
                let mut ordered = [("", 0_u64, 0_u64); PASS_PAIRS];
                let mut count = 0_usize;
                for (label, begin, end) in named.clone() {
                    if let Some(ticks) = kept_pair(begin, end) {
                        ordered[count] = (label, begin, ticks);
                        count += 1;
                    }
                }
                ordered[..count].sort_short_by_key(|&(_, begin, _)| begin);
                for &(label, _, ticks) in &ordered[..count] {
                    if let Some(gpu) = duration_of(ticks, self.period_ns) {
                        self.passes.times.push(PassTime { label, gpu });
                    }
                }
            }
            #[cfg(all(feature = "tracy", not(target_arch = "wasm32")))]
            if let Some((begin, end)) = frame {
                self.zones.frame(
                    super::tracy::FrameStamps {
                        begin,
                        end,
                        submitted_at: stamped.submitted_at,
                    },
                    named,
                );
            }
        }
    }

    /// Warms the ring's own bookkeeping of a frame read back with `passes`
    /// passes, their scopes `armed` or not, and hands `measure` a
    /// step that runs it once more: the arm check, the readback of a mapped
    /// entry's stamps, the publication of the frame's time and its take. The
    /// encoding and the mapping are wgpu's, and the step leaves them out.
    #[cfg(feature = "testing")]
    pub(crate) fn measure_warm_readback<R>(
        &mut self,
        armed: bool,
        passes: u32,
        measure: impl FnOnce(&mut dyn FnMut()) -> R,
    ) -> R {
        self.arm_pass_scopes(armed);
        let mut resolved = [0_u8; ENTRY_BYTES as usize];
        let labels = &mut self.entries[0].labels;
        labels.clear();
        labels.resize(passes as usize, "measured pass");
        let mut epoch = FrameEpoch::ZERO;
        let mut step = || {
            self.rearm();
            epoch = epoch.next();
            // Later in each frame, as the GPU's clock is.
            let frame = 1_000_000 * epoch.get();
            for pair in 0..passes as usize {
                let begin = frame + 1_000 * pair as u64;
                resolved[pair * 16..pair * 16 + 8].copy_from_slice(&begin.to_le_bytes());
                resolved[pair * 16 + 8..pair * 16 + 16]
                    .copy_from_slice(&(begin + 500).to_le_bytes());
            }
            let stamped = Stamped {
                epoch,
                generation: self.generation,
                passes,
                overflowed: false,
                offered: true,
                sequence: self.sequence,
                faulted: false,
                #[cfg(all(feature = "tracy", not(target_arch = "wasm32")))]
                submitted_at: None,
            };
            self.read(0, stamped, &resolved);
            assert_eq!(
                self.take().map(|time| time.epoch),
                Some(epoch),
                "the step reads the frame back"
            );
        };
        step();
        step();
        measure(&mut step)
    }

    /// The oldest time read back and not taken yet.
    pub(crate) fn take(&mut self) -> Option<GpuFrameTime> {
        let taken = self.ready[0].take();
        self.ready.rotate_left(1);
        taken
    }

    /// The pass times of the last frame read back under the current arm, and
    /// its epoch; taken, so a second call answers none.
    #[cfg(feature = "testing")]
    pub(crate) fn take_pass_times(&mut self) -> (Option<FrameEpoch>, Vec<PassTime>) {
        self.rearm();
        if !self.armed {
            self.passes.epoch = None;
            self.passes.times.clear();
            return (None, Vec::new());
        }
        let epoch = self.passes.epoch.take();
        // A copy, so that the ring keeps the room for the next frame.
        let times = self.passes.times.clone();
        self.passes.times.clear();
        (epoch, times)
    }

    /// Where the last frame's resolve and copy went.
    #[cfg(test)]
    pub(crate) fn placement(&self) -> Option<Placement> {
        self.placement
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
            .sort_short_by_key(|ready| ready.map_or(u64::MAX, |time| time.epoch.get()));
    }
}

/// A readback the resolved timestamps are copied into and mapped from.
fn readback_buffer(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("FLUI GPU Timestamps Readback"),
        size: ENTRY_BYTES,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[cfg(test)]
#[path = "timestamps_tests.rs"]
mod tests;
