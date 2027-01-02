//! Per-presentation frame telemetry: a fixed-capacity ring of
//! [`FrameSnapshot`]s carrying input→present attribution.
//!
//! This extends [`FrameClock`](crate::frame_clock::FrameClock)'s existing
//! "frame timestamps" responsibility (see that type's own module doc's
//! ownership table) rather than adding a fourth owner: the clock already
//! knows the physical instant a produce decision was made, so it is the
//! natural place to also remember what that produce actually did and which
//! routed inputs it carried.
//!
//! # Zero allocation on the frame-production path
//!
//! `FrameHistory` (crate-private) stores its ring as an inline `[Option<FrameSnapshot>; N]`
//! array — allocated once, as part of the owning `FrameClock`'s own storage,
//! never per frame. [`InputEpochs`] is the same shape: a fixed-size inline
//! array plus a length, never a `Vec`. Recording a frame
//! ([`FrameClock::record_frame`](crate::frame_clock::FrameClock::record_frame))
//! and stamping an input epoch
//! ([`FrameClock::stamp_input_epoch`](crate::frame_clock::FrameClock::stamp_input_epoch))
//! are therefore both index-and-assign operations with no allocation of
//! their own — proven by a dedicated counting-allocator integration test
//! (`crates/flui-scheduler/tests/frame_telemetry_allocation.rs`), the same
//! pattern `flui-engine`'s raster-backpressure accounting uses to prove
//! the same claim about itself. Only the PULL side
//! ([`FrameClock::frames_since`](crate::frame_clock::FrameClock::frames_since))
//! allocates — a `Vec` built on the *consumer's* call, never on the frame
//! path.

use flui_foundation::{FrameEpoch, PresentationAddress};
use web_time::{Duration, Instant};

use crate::frame::{FrameId, FramePhase};

/// How many routed input events one produced frame can carry attribution
/// for, before `InputEpochs::push` (crate-private) starts overwriting its own oldest
/// entries.
///
/// This bounds the RAW dispatch stream, not a coalesced one:
/// [`crate::frame_clock::FrameClock::stamp_input_epoch`] is called from
/// `UiRuntime::handle_input_addressed`, at the TOP of that method, before
/// `GestureBinding::handle_pointer_event`/`flush_pending_moves` run —
/// coalescing of high-frequency pointer moves happens downstream, once per
/// frame, in `UiRuntime::render_frame_entered`. So between two produces this
/// buffer can genuinely see more than [`MAX_COALESCED_INPUT_EPOCHS`] *raw*
/// events (a 1 kHz mouse against a 60 Hz produce cadence is on the order of
/// 16 raw moves per frame — routine during any drag, not an edge case).
/// `InputEpochs::push` handles that by overwriting the OLDEST retained
/// epoch rather than rejecting the newest one: the arrival closest to the
/// produce that will actually carry its effect is the one a jank consumer
/// most needs attribution for (it is what the frame's layout/hit-test saw),
/// while the earliest arrivals in a long coalescing window are the least
/// representative of what the frame ended up doing.
/// [`InputEpochs::overflowed`] still reports the condition rather than
/// hiding it.
pub const MAX_COALESCED_INPUT_EPOCHS: usize = 8;

/// How many recent frames [`FrameClock::record_frame`](crate::frame_clock::FrameClock::record_frame)
/// retains before the oldest entry is overwritten. ~2 seconds of history at
/// 60 Hz — enough for a jank-diagnosis consumer to pull a recent window
/// without this ring's own footprint growing unbounded.
pub const FRAME_HISTORY_CAPACITY: usize = 120;

/// Identity for one routed input event, minted by
/// [`FrameClock::stamp_input_epoch`](crate::frame_clock::FrameClock::stamp_input_epoch)
/// at dispatch time.
///
/// Scoped to the presentation whose clock minted it — two different
/// presentations' `InputEpochId(0)` are not the same event. A consumer that
/// needs process-wide uniqueness pairs this with the [`FrameSnapshot`] it
/// was pulled alongside, whose own [`FrameSnapshot::address`] field
/// names that presentation explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InputEpochId(u64);

impl InputEpochId {
    /// The raw counter value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl core::fmt::Display for InputEpochId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Display::fmt(&self.0, f)
    }
}

/// One routed input event's identity and arrival instant, stamped at
/// dispatch time and coalesced into whichever frame actually carries its
/// effect.
///
/// `#[non_exhaustive]`: a future field (event kind, device id) is additive.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct InputEpoch {
    /// This event's identity, scoped to the presentation that stamped it.
    pub id: InputEpochId,
    /// When this event was routed to its target presentation — read from
    /// the SAME clock ([`FrameClock::now`](crate::frame_clock::FrameClock::now))
    /// every other timestamp on this presentation's frames comes from, so a
    /// [`ClockSource::Manual`](crate::frame_clock::ClockSource::Manual) test
    /// gets a deterministic, replayable latency computation — never a
    /// wall-clock read racing against a scripted timeline.
    pub arrival: Instant,
}

/// A bounded, allocation-free collection of input epochs coalesced into one
/// produced frame.
///
/// `Copy`: every field is either `Copy` itself or a fixed-size array of
/// `Copy` elements — this type never allocates, by construction, not just by
/// convention.
#[derive(Debug, Clone, Copy)]
pub struct InputEpochs {
    epochs: [Option<InputEpoch>; MAX_COALESCED_INPUT_EPOCHS],
    len: u8,
    /// Ring write cursor: the slot the NEXT [`Self::push`] writes to. While
    /// `len < MAX_COALESCED_INPUT_EPOCHS` this also marks one-past the last
    /// occupied slot; once full, it marks the OLDEST occupied slot — the one
    /// about to be overwritten — which is also where [`Self::iter`] starts
    /// reading from.
    next: u8,
    overflowed: bool,
}

impl InputEpochs {
    const EMPTY: Self = Self {
        epochs: [None; MAX_COALESCED_INPUT_EPOCHS],
        len: 0,
        next: 0,
        overflowed: false,
    };

    /// Add `epoch`. Beyond [`MAX_COALESCED_INPUT_EPOCHS`], this overwrites
    /// the OLDEST retained epoch instead of rejecting the new one — see
    /// [`MAX_COALESCED_INPUT_EPOCHS`]'s own doc for why keeping the newest
    /// arrivals is the correct discard policy here, not just a convenient
    /// one. [`Self::overflowed`] still latches `true` so a consumer can
    /// tell this frame's coalescing window exceeded capacity at all.
    fn push(&mut self, epoch: InputEpoch) {
        let index = self.next as usize;
        if (self.len as usize) < MAX_COALESCED_INPUT_EPOCHS {
            self.len += 1;
        } else {
            self.overflowed = true;
        }
        self.epochs[index] = Some(epoch);
        self.next = ((index + 1) % MAX_COALESCED_INPUT_EPOCHS) as u8;
    }

    /// Partition surviving epochs into those stamped in `from..cut` and the rest, each oldest first.
    fn partition_range(self, from: u64, cut: u64) -> (Self, Self) {
        let mut before = Self::EMPTY;
        let mut after = Self::EMPTY;
        for epoch in self.iter() {
            if (from..cut).contains(&epoch.id.0) {
                before.push(*epoch);
            } else {
                after.push(*epoch);
            }
        }
        (before, after)
    }

    /// Every coalesced epoch, oldest arrival first. Once
    /// [`MAX_COALESCED_INPUT_EPOCHS`] has been exceeded and the ring has
    /// wrapped, "oldest" means the oldest SURVIVING epoch — see
    /// `Self::push`'s discard policy.
    #[must_use = "this returns the iterator rather than consuming it"]
    pub fn iter(&self) -> impl Iterator<Item = &InputEpoch> {
        let len = self.len as usize;
        let start = if len < MAX_COALESCED_INPUT_EPOCHS {
            0
        } else {
            self.next as usize
        };
        let epochs = &self.epochs;
        (0..len).filter_map(move |i| epochs[(start + i) % MAX_COALESCED_INPUT_EPOCHS].as_ref())
    }

    /// How many epochs are coalesced here.
    #[must_use]
    pub fn len(&self) -> usize {
        self.len as usize
    }

    /// Whether no epochs are coalesced here.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Whether at least one epoch was dropped for exceeding
    /// [`MAX_COALESCED_INPUT_EPOCHS`] before this frame was recorded.
    #[must_use]
    pub fn overflowed(&self) -> bool {
        self.overflowed
    }
}

impl Default for InputEpochs {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Where a produced frame ended up.
///
/// `#[non_exhaustive]`: additive — a future outcome (e.g. a distinguished
/// "withheld by first-frame deferral" case, once a caller wants to record
/// those too) does not break an existing match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PresentOutcome {
    /// The frame reached the screen.
    Presented,
    /// The submit failed (surface/device error) after the segment ran.
    Errored,
}

/// One presentation's produced-frame record: physical timing plus every
/// routed input this frame carried, the exported unit
/// [`FrameClock::frames_since`](crate::frame_clock::FrameClock::frames_since)
/// hands back as an owned value.
///
/// `#[non_exhaustive]`: a future field (e.g. a distinguished layout/paint
/// sub-span) is additive. `Copy` + plain data (`Send`): every field is a
/// primitive, an `Instant`, or [`InputEpochs`] — no interior mutability, no
/// shared ownership, so a pulled `Vec<FrameSnapshot>` is trivially safe to
/// hand to a different thread (a devtools exporter, for instance).
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct FrameSnapshot {
    /// Which UI runtime and presentation produced this frame. Each
    /// presentation has its own `FrameClock` and therefore its own
    /// `frame_id` sequence, so two presentations' `frame_id` values collide
    /// (both start counting from 1); a `PresentationId` alone collides too,
    /// across UI runtimes and their incarnations. The address's
    /// `ui_runtime_id` is generational, unique per UI runtime incarnation,
    /// so a consumer that pulls snapshots across windows (or exports them
    /// into one trace file, as `flui-devtools`' timeline does with the
    /// `frame_telemetry` event each snapshot is traced as) tells every
    /// frame's producer apart, and sees which UI runtime made a frame slow
    /// (ADR-0266 §3). [`InputEpochId`]'s own doc makes the
    /// same point about pairing an epoch id with its presentation.
    pub address: PresentationAddress,
    /// This presentation's own produce-count-derived frame identity (see
    /// [`FrameClock::record_frame`](crate::frame_clock::FrameClock::record_frame)'s
    /// doc for why it is derived from `produced_count()` rather than a
    /// second, redundant counter).
    pub frame_id: FrameId,
    /// The stamp the frame was handed to its sink under, unique within its UI
    /// runtime: what an answer that arrives after the frame was recorded names
    /// it by, as its GPU time does.
    pub epoch: FrameEpoch,
    /// The physical instant [`FrameClock::poll`](crate::frame_clock::FrameClock::poll)
    /// used to decide this frame should produce.
    pub clock_timestamp: Instant,
    /// When this presentation's build+layout+paint segment started.
    pub segment_start: Instant,
    /// When it finished.
    pub segment_end: Instant,
    /// When the raster backend RETURNED from consuming the scene — not when
    /// the scene was handed to it. On the production wgpu backend that call
    /// performs `present()`, so this instant is present-inclusive and is what
    /// makes [`Self::latencies`] and the produce-to-present histogram mean
    /// what their names say. How much of the span that accounts for varies by
    /// backend: under the default Fifo mode the call blocks until the next
    /// vsync on the Vulkan/Wayland path, whereas the native AppKit backend
    /// returns from it in ~42 µs (ADR-0353's per-backend facts) — there the
    /// span is nearly all produce, which is what the name already implies.
    /// Sampled once, after the call returns, for every outcome including the
    /// error arms.
    pub submit_at: Instant,
    /// What became of the submit.
    pub present_outcome: PresentOutcome,
    /// Every routed input event coalesced into this frame.
    pub input_epochs: InputEpochs,
    /// How long the segment's build, layout and paint took.
    pub phases: FramePhaseDurations,
    /// How long the frame ran on the GPU (ADR-0388). Usually filled once the
    /// GPU's answer arrives, a frame or more after the snapshot was recorded,
    /// by [`FrameClock::record_gpu_time`](crate::frame_clock::FrameClock::record_gpu_time);
    /// a queued frame whose answer came before its settlement is recorded with
    /// it. `None` until then, and for good where the device has no timestamp
    /// queries or the frame was not timed.
    pub gpu_time: Option<Duration>,
    /// When the display started showing the frame, as the platform reported it (ADR-0347),
    /// on this clock. The report usually arrives with a later frame's request, after the
    /// snapshot was recorded, and is filled by
    /// [`FrameClock::record_shown`](crate::frame_clock::FrameClock::record_shown). `None` until
    /// then, and for good on a host whose windows report no presentation
    /// (`WindowCapabilities::reports_presentation`) and for a frame the platform never showed.
    pub shown_at: Option<Instant>,
    /// What the frame's walk, recording, encoding and executor turn cost on
    /// the raster side, when the sink ran a raster backend that counts them.
    pub raster: Option<flui_foundation::RasterCounters>,
}

/// How long one presentation's segment spent building, laying out and
/// painting (paint includes freezing the scene).
///
/// The fourth stage, [`FramePhase::Composite`] — submitting, rasterizing and
/// presenting — is the span from the segment's end to
/// [`FrameSnapshot::submit_at`], so [`FrameSnapshot::phase_duration`] derives
/// it rather than storing it twice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct FramePhaseDurations {
    /// Rebuilding dirty views.
    pub build: Duration,
    /// Laying out the render tree.
    pub layout: Duration,
    /// Painting and freezing the scene.
    pub paint: Duration,
}

impl FramePhaseDurations {
    /// The durations of a segment's build, layout and paint.
    #[must_use]
    pub const fn new(build: Duration, layout: Duration, paint: Duration) -> Self {
        Self {
            build,
            layout,
            paint,
        }
    }
}

impl FrameSnapshot {
    /// Wall-clock span this frame's build+layout+paint segment occupied.
    #[must_use]
    pub fn segment_span(&self) -> Duration {
        self.segment_end
            .saturating_duration_since(self.segment_start)
    }

    /// How long this frame spent in `phase`; zero for [`FramePhase::Idle`].
    #[must_use]
    pub fn phase_duration(&self, phase: FramePhase) -> Duration {
        match phase {
            FramePhase::Idle => Duration::ZERO,
            FramePhase::Build => self.phases.build,
            FramePhase::Layout => self.phases.layout,
            FramePhase::Paint => self.phases.paint,
            FramePhase::Composite => self.submit_at.saturating_duration_since(self.segment_end),
        }
    }

    /// The phase that took longest, when the frame's work — its segment plus
    /// its submit — took longer than `budget`; `None` for a frame on time.
    #[must_use]
    pub fn over_budget_phase(&self, budget: Duration) -> Option<FramePhase> {
        let work = self.submit_at.saturating_duration_since(self.segment_start);
        if work <= budget {
            return None;
        }
        [
            FramePhase::Build,
            FramePhase::Layout,
            FramePhase::Paint,
            FramePhase::Composite,
        ]
        .into_iter()
        .max_by_key(|phase| self.phase_duration(*phase))
    }

    /// (submit − arrival) latency for every coalesced input, paired with
    /// that input's own id. An input that arrived earlier has a strictly
    /// larger latency than one that arrived later, for the same submit —
    /// this is what lets a consumer attribute jank to a SPECIFIC input
    /// rather than only see a distribution.
    #[must_use = "this returns the iterator rather than consuming it"]
    pub fn latencies(&self) -> impl Iterator<Item = (InputEpochId, Duration)> + '_ {
        self.input_epochs.iter().map(move |epoch| {
            (
                epoch.id,
                self.submit_at.saturating_duration_since(epoch.arrival),
            )
        })
    }

    /// (shown − arrival) latency for every coalesced input, paired with that
    /// input's own id: the time from routing the input to the display showing
    /// the frame that carried it. Empty until the platform reported the frame
    /// shown ([`Self::shown_at`]).
    #[must_use = "this returns the iterator rather than consuming it"]
    pub fn shown_latencies(&self) -> impl Iterator<Item = (InputEpochId, Duration)> + '_ {
        self.shown_at.into_iter().flat_map(move |shown| {
            self.input_epochs
                .iter()
                .map(move |epoch| (epoch.id, shown.saturating_duration_since(epoch.arrival)))
        })
    }
}

/// The fixed-capacity ring [`FrameSnapshot`]s land in. Not `pub`: reached
/// only through [`FrameClock`](crate::frame_clock::FrameClock)'s own
/// `record_frame`/`frames_since` methods, which own the write cursor and the
/// pending-input-epoch buffer that feeds it.
#[derive(Debug)]
pub(crate) struct FrameHistory {
    // A boxed slice, not `[Option<FrameSnapshot>; FRAME_HISTORY_CAPACITY]`:
    // `FrameSnapshot`'s own size (dominated by `InputEpochs`'s inline
    // array) makes a bare stack-sized array literal exceed clippy's
    // `large_stack_arrays` threshold. `vec![None; N].into_boxed_slice()`
    // builds it on the heap directly (one allocation, at construction —
    // never on the frame-production path `record` runs on) rather than
    // materializing the whole array as a stack temporary first.
    slots: Box<[Option<FrameSnapshot>]>,
    next: usize,
    // Answers about frames whose snapshot is not recorded yet: a queued frame is recorded when
    // its settlement is drained, and the raster thread can hand back its GPU time first
    // (ADR-0388 §10), as the platform can report it shown first (ADR-0347).
    early_gpu_times: EarlyAnswers<Duration>,
    early_shown: EarlyAnswers<Instant>,
}

/// How many answers [`FrameHistory`] holds, of each kind, for frames not recorded yet. An answer
/// waits only for its own frame's settlement, which the owner drains at its next wake, and a slot
/// has at most three frames in flight (ADR-0388 §4); an answer whose frame never records also
/// takes an entry, so four leaves one to spare, and a burst of such answers can push out a real
/// one.
const EARLY_ANSWERS: usize = 4;

/// Answers of one kind about frames not recorded yet, keyed by the frame's epoch. Fixed and
/// inline, the oldest overwritten: an answer whose frame never records (a frame replaced while
/// queued, one not shown) stays until four later holds push it out, which is harmless, since no
/// later snapshot shares its epoch.
#[derive(Debug, Clone, Copy)]
struct EarlyAnswers<T> {
    held: [Option<(FrameEpoch, T)>; EARLY_ANSWERS],
    next: usize,
}

impl<T: Copy> EarlyAnswers<T> {
    const EMPTY: Self = Self {
        held: [None; EARLY_ANSWERS],
        next: 0,
    };

    /// Holds `answer` for the frame `epoch` names, unless one is held for it already: a
    /// second answer for a frame still waiting keeps the first, as a recorded frame does.
    fn hold(&mut self, epoch: FrameEpoch, answer: T) {
        if self
            .held
            .iter()
            .any(|early| early.is_some_and(|(held, _)| held == epoch))
        {
            return;
        }
        self.held[self.next] = Some((epoch, answer));
        self.next = (self.next + 1) % EARLY_ANSWERS;
    }

    /// The answer held for the frame `epoch` names, taken out.
    fn take(&mut self, epoch: FrameEpoch) -> Option<T> {
        self.held
            .iter_mut()
            .find(|early| early.is_some_and(|(held, _)| held == epoch))
            .and_then(Option::take)
            .map(|(_, answer)| answer)
    }
}

impl Default for FrameHistory {
    fn default() -> Self {
        Self {
            slots: vec![None; FRAME_HISTORY_CAPACITY].into_boxed_slice(),
            next: 0,
            early_gpu_times: EarlyAnswers::EMPTY,
            early_shown: EarlyAnswers::EMPTY,
        }
    }
}

impl FrameHistory {
    /// Overwrite the oldest slot with `snapshot` — an index-and-assign, no
    /// allocation, no shift of the other slots — after giving it the GPU time
    /// and the shown time that arrived for its epoch before it did, if any
    /// did. Takes `&mut FrameSnapshot` (copying the ~hundred-byte value once,
    /// into the slot) rather than by value, per clippy's
    /// `large_types_passed_by_value`.
    pub(crate) fn record(&mut self, snapshot: &mut FrameSnapshot) {
        // No answer is held for an unstamped epoch, so an unstamped frame finds nothing.
        if let Some(gpu) = self.early_gpu_times.take(snapshot.epoch) {
            snapshot.gpu_time = Some(gpu);
        }
        if let Some(shown) = self.early_shown.take(snapshot.epoch) {
            snapshot.shown_at = Some(shown);
        }
        let capacity = self.slots.len();
        self.slots[self.next] = Some(*snapshot);
        self.next = (self.next + 1) % capacity;
    }

    /// The most recently recorded snapshot in the ring, without allocating.
    pub(crate) fn latest(&self) -> Option<FrameSnapshot> {
        let capacity = self.slots.len();
        if capacity == 0 {
            return None;
        }
        let last = (self.next + capacity - 1) % capacity;
        self.slots[last]
    }

    /// The retained snapshot stamped `epoch`; `None` for an unstamped frame
    /// ([`FrameEpoch::ZERO`]) and one the ring does not hold.
    fn stamped(&mut self, epoch: FrameEpoch) -> Option<&mut FrameSnapshot> {
        if epoch == FrameEpoch::ZERO {
            return None;
        }
        // GPU-time and shown reports arrive for frames 1-3 slots behind `next`,
        // so walking backwards hits in O(1) hot cache lines instead of sweeping
        // the entire ~36 KiB ring from index 0.
        let capacity = self.slots.len();
        for offset in 1..=capacity {
            let idx = (self.next + capacity - offset) % capacity;
            if let Some(snapshot) = &self.slots[idx]
                && snapshot.epoch == epoch
            {
                return self.slots[idx].as_mut();
            }
        }
        None
    }

    /// Set the GPU time of the retained snapshot stamped `epoch`, unless it
    /// has one, and return the snapshot as it now stands. A time for an epoch
    /// no retained snapshot has is held for the snapshot [`Self::record`]
    /// records next under it, and `None` is returned; so is `None` for an
    /// unstamped frame ([`FrameEpoch::ZERO`]).
    pub(crate) fn record_gpu_time(
        &mut self,
        epoch: FrameEpoch,
        gpu: Duration,
    ) -> Option<FrameSnapshot> {
        if epoch == FrameEpoch::ZERO {
            return None;
        }
        let Some(snapshot) = self.stamped(epoch) else {
            self.early_gpu_times.hold(epoch, gpu);
            return None;
        };
        if snapshot.gpu_time.is_some() {
            return None;
        }
        snapshot.gpu_time = Some(gpu);
        Some(*snapshot)
    }

    /// Set when the retained snapshot stamped `epoch` was shown, unless it has
    /// a time, and return the snapshot as it now stands; held, and `None`
    /// returned, as [`Self::record_gpu_time`] holds a time.
    pub(crate) fn record_shown(&mut self, epoch: FrameEpoch, at: Instant) -> Option<FrameSnapshot> {
        if epoch == FrameEpoch::ZERO {
            return None;
        }
        let Some(snapshot) = self.stamped(epoch) else {
            self.early_shown.hold(epoch, at);
            return None;
        };
        if snapshot.shown_at.is_some() {
            return None;
        }
        snapshot.shown_at = Some(at);
        Some(*snapshot)
    }

    /// Every retained snapshot recorded after the one `since` names (or every retained
    /// snapshot, if `since` is `None`), in the order they were recorded. A frame a sink settled
    /// later is recorded after frames submitted behind it, so its id can be lower than theirs:
    /// the cursor is the order of recording, not the order of ids, so a consumer that saw the
    /// later frame still receives the earlier one. A cursor whose snapshot the ring no longer
    /// holds returns every retained snapshot with a greater id, in recording order. Allocates a
    /// `Vec` — this is the consumer-side pull, never the frame-production path.
    pub(crate) fn since(&self, since: Option<FrameId>) -> Vec<FrameSnapshot> {
        let capacity = self.slots.len();
        let mut recorded: Vec<FrameSnapshot> = (0..capacity)
            .filter_map(|offset| self.slots[(self.next + offset) % capacity].as_ref())
            .copied()
            .collect();
        let Some(since_id) = since else {
            return recorded;
        };
        match recorded
            .iter()
            .position(|snapshot| snapshot.frame_id == since_id)
        {
            Some(cursor) => {
                recorded.drain(..=cursor);
            }
            // The cursor's snapshot left the ring: what is newer by id, still in recording
            // order, so a pull from the last one returned resumes after it and repeats none.
            None => recorded.retain(|snapshot| snapshot.frame_id > since_id),
        }
        recorded
    }
}

/// What one frame's telemetry covers, taken when the frame is handed to its sink
/// ([`FrameClock::telemetry_cut`](crate::frame_clock::FrameClock::telemetry_cut)): the produce
/// that made it, which names its [`FrameId`], and the input epochs stamped before it. A frame
/// recorded later, once its sink settles it, keeps that id and leaves the epochs stamped since
/// pending for a later frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameTelemetryCut {
    pub(crate) produced: u64,
    pub(crate) first_epoch: u64,
    pub(crate) next_epoch: u64,
}

impl FrameTelemetryCut {
    /// This cut without the input epochs `earlier` covers: those belong to the frame `earlier`
    /// was taken for, which reports them when it is recorded. A frame recorded while an earlier
    /// one still waits for its sink's answer takes only the inputs stamped between the two. A cut
    /// taken for this frame or a later one leaves it as it is.
    #[must_use]
    pub fn after(self, earlier: Self) -> Self {
        if earlier.produced >= self.produced {
            return self;
        }
        Self {
            first_epoch: self.first_epoch.max(earlier.next_epoch),
            ..self
        }
    }
}

/// Mints [`InputEpochId`]s and buffers pending [`InputEpoch`]s until the
/// [`FrameClock::record_frame`](crate::frame_clock::FrameClock::record_frame) of a frame cut after
/// them drains them — the presentation-side coalescing half of input→present
/// attribution. Not `pub`: reached only through `FrameClock`.
#[derive(Debug, Default)]
pub(crate) struct PendingInputEpochs {
    next_id: u64,
    pending: InputEpochs,
    /// Disjoint inclusive `(lo, hi)` ranges of epoch IDs evicted by ring wrap and not yet drained.
    dropped: Vec<(u64, u64)>,
}

impl PendingInputEpochs {
    pub(crate) fn stamp(&mut self, arrival: Instant) -> InputEpochId {
        let id = InputEpochId(self.next_id);
        self.next_id += 1;
        if self.pending.len() == MAX_COALESCED_INPUT_EPOCHS
            && let Some(evicted) = self.pending.iter().next()
        {
            let evicted_id = evicted.id.0;
            if let Some((_, hi)) = self.dropped.last_mut()
                && hi.saturating_add(1) >= evicted_id
            {
                *hi = (*hi).max(evicted_id);
            } else {
                self.dropped.push((evicted_id, evicted_id));
            }
        }
        self.pending.push(InputEpoch { id, arrival });
        id
    }

    /// The id the next stamped epoch takes: a frame cut here covers every epoch stamped before.
    pub(crate) fn cut(&self) -> u64 {
        self.next_id
    }

    fn has_dropped_in(&self, from: u64, cut: u64) -> bool {
        from < cut && self.dropped.iter().any(|&(lo, hi)| lo < cut && hi >= from)
    }

    fn take_dropped_in(&mut self, from: u64, cut: u64) -> bool {
        if from >= cut || self.dropped.is_empty() {
            return false;
        }
        let mut hit = false;
        let mut i = 0;
        while i < self.dropped.len() {
            let (lo, hi) = self.dropped[i];
            if hi < from || lo >= cut {
                i += 1;
            } else {
                hit = true;
                match (lo < from, hi >= cut) {
                    (false, false) => {
                        self.dropped.remove(i);
                    }
                    (true, false) => {
                        self.dropped[i] = (lo, from - 1);
                        i += 1;
                    }
                    (false, true) => {
                        self.dropped[i] = (cut, hi);
                        i += 1;
                    }
                    (true, true) => {
                        self.dropped[i] = (lo, from - 1);
                        self.dropped.insert(i + 1, (cut, hi));
                        i += 2;
                    }
                }
            }
        }
        hit
    }

    /// Take every pending epoch `cut` covers (stamped before it, and not before the cut of an
    /// earlier frame it was taken [`after`](FrameTelemetryCut::after)), leaving the rest
    /// pending — called when a frame cut at `cut` is recorded, so an epoch that arrives after
    /// the frame was submitted (or while a segment ran that was not submitted: deferred, no
    /// damage) stays pending for whichever later frame does carry its effect, rather than being
    /// attributed to a frame that could not contain it.
    pub(crate) fn drain(&mut self, cut: FrameTelemetryCut) -> InputEpochs {
        let (mut before, mut after) = self
            .pending
            .partition_range(cut.first_epoch, cut.next_epoch);
        before.overflowed = self.take_dropped_in(cut.first_epoch, cut.next_epoch);
        after.overflowed = !self.dropped.is_empty();
        self.pending = after;
        before
    }

    /// Read every pending epoch `cut` covers WITHOUT draining it — for a submit
    /// attempt that failed on a path its own caller has already armed a retry for (e.g.
    /// `flui_engine::Error::SurfaceLost`). Draining here would leave the eventual retry's own real
    /// [`Self::drain`] with nothing to attribute to the inputs that arrived before the
    /// failed attempt, so the frame that eventually reaches the screen would carry no
    /// attribution for them at all.
    pub(crate) fn peek(&self, cut: FrameTelemetryCut) -> InputEpochs {
        let mut before = self
            .pending
            .partition_range(cut.first_epoch, cut.next_epoch)
            .0;
        before.overflowed = self.has_dropped_in(cut.first_epoch, cut.next_epoch);
        before
    }
}

#[cfg(test)]
mod overflow_split_tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn pending_input_epochs_preserves_overflow_across_nonzero_and_fully_evicted_cuts() {
        let t0 = Instant::now();
        let mut pending = PendingInputEpochs::default();

        // Frame 1 takes epochs 0..2 cleanly so `first_epoch` for Frame 2 is non-zero (2).
        let _ = pending.stamp(t0);
        let _ = pending.stamp(t0 + Duration::from_millis(1));
        let f1 = pending.drain(FrameTelemetryCut {
            produced: 1,
            first_epoch: 0,
            next_epoch: pending.cut(),
        });
        assert_eq!(f1.len(), 2);
        assert!(!f1.overflowed());

        // Frame 2 overflows with MAX_COALESCED_INPUT_EPOCHS + 4 inputs starting at id 2.
        let f2_start = pending.cut();
        for step in 0..(MAX_COALESCED_INPUT_EPOCHS + 4) {
            let _ = pending.stamp(t0 + Duration::from_millis(2 + step as u64));
        }
        let f2_end = pending.cut();
        let f2 = pending.drain(FrameTelemetryCut {
            produced: 2,
            first_epoch: f2_start,
            next_epoch: f2_end,
        });
        assert!(
            f2.overflowed(),
            "overflow on a non-zero first_epoch cut must stay with that frame"
        );

        // Frame 3 stamps a single input and must not inherit a stale overflow flag.
        let _ = pending.stamp(t0 + Duration::from_millis(100));
        let f3 = pending.drain(FrameTelemetryCut {
            produced: 3,
            first_epoch: f2_end,
            next_epoch: pending.cut(),
        });
        assert_eq!(f3.len(), 1);
        assert!(
            !f3.overflowed(),
            "draining Frame 2's overflow must not poison subsequent frames"
        );

        // Pipelined eviction: Frame A cuts 4 inputs (0..4), then 16 inputs (4..20) arrive for
        // Frame B before Frame A settles, evicting all 4 of Frame A's inputs while keeping all 16
        // of Frame B's inputs intact.
        let mut pipelined = PendingInputEpochs::default();
        for step in 0..4 {
            let _ = pipelined.stamp(t0 + Duration::from_millis(step));
        }
        let cut_a = FrameTelemetryCut {
            produced: 1,
            first_epoch: 0,
            next_epoch: pipelined.cut(),
        };
        for step in 0..MAX_COALESCED_INPUT_EPOCHS {
            let _ = pipelined.stamp(t0 + Duration::from_millis(10 + step as u64));
        }
        let cut_b = FrameTelemetryCut {
            produced: 2,
            first_epoch: 0,
            next_epoch: pipelined.cut(),
        }
        .after(cut_a);

        let drained_a = pipelined.drain(cut_a);
        assert_eq!(drained_a.len(), 0);
        assert!(
            drained_a.overflowed(),
            "Frame A lost all 4 of its inputs to ring eviction and must report overflowed"
        );
        let drained_b = pipelined.drain(cut_b);
        assert_eq!(drained_b.len(), MAX_COALESCED_INPUT_EPOCHS);
        assert!(
            !drained_b.overflowed(),
            "Frame B retained all 16 of its inputs and must not be marked overflowed"
        );

        // Out-of-order middle-hole drain: 28 inputs (0..28) evict 0..12; draining middle 4..10,
        // then prefix 0..4, then suffix 10..28 must report overflow on all three and leave zero
        // residue for a subsequent clean frame!
        let mut ooo = PendingInputEpochs::default();
        for step in 0..28_u64 {
            let _ = ooo.stamp(t0 + Duration::from_millis(step));
        }
        assert!(
            ooo.drain(FrameTelemetryCut {
                produced: 2,
                first_epoch: 4,
                next_epoch: 10
            })
            .overflowed()
        );
        assert!(
            ooo.drain(FrameTelemetryCut {
                produced: 1,
                first_epoch: 0,
                next_epoch: 4
            })
            .overflowed()
        );
        assert!(
            ooo.drain(FrameTelemetryCut {
                produced: 3,
                first_epoch: 10,
                next_epoch: 28
            })
            .overflowed()
        );
        let _ = ooo.stamp(t0 + Duration::from_millis(50));
        let clean_after_ooo = ooo.drain(FrameTelemetryCut {
            produced: 4,
            first_epoch: 0,
            next_epoch: ooo.cut(),
        });
        assert_eq!(clean_after_ooo.len(), 1);
        assert!(
            !clean_after_ooo.overflowed(),
            "draining all split sub-intervals out of order must leave no residual overflow"
        );
    }
}
