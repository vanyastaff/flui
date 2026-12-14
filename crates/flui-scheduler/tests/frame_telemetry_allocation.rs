//! Allocation gate for the frame-telemetry seam
//! (`crate::frame_telemetry`, `FrameClock::stamp_input_epoch`/
//! `record_frame`): the hot input-stamp -> produce -> record path must not
//! allocate per frame, even with telemetry enabled on every pump.
//!
//! A dedicated integration-test binary (never the crate's `--lib` unit
//! tests, and never a criterion bench) specifically so installing a
//! the counting `#[global_allocator]` here cannot affect any other test binary
//! in this workspace — each `tests/*.rs` file compiles to its own process,
//! and `#[global_allocator]` is process-wide.
//!
//! # One test, not two, and why
//!
//! This file's global allocator counters are process-wide, and this file
//! has exactly ONE `#[test]` below for exactly that reason: an EARLIER
//! version of this file split the positive claim (the frame path allocates
//! nothing) and its negative control (`frames_since` DOES allocate, so the
//! positive claim is not simply vacuous) into two separate tests. Under
//! `cargo nextest run` (this workspace's standard runner, one process per
//! test) that was fine; under bare `cargo test` (in-process thread pool by
//! default) the two tests could run concurrently on separate threads, and
//! the negative control's own real allocation could land inside the
//! positive test's measured window, intermittently reporting a false
//! allocation. A test binary that is only correct under ONE runner is a
//! trap for anyone who reaches for `cargo test` locally instead of
//! `nextest` — folding both claims into one test removes the possibility
//! of cross-test interference structurally (nothing else in this binary
//! can run concurrently with itself), so the binary is correct under
//! either runner, not just the one this workspace standardizes on.

use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_foundation::{FrameEpoch, PresentationAddress, PresentationId, UiRuntimeId};
use flui_scheduler::{
    ClockSource, DemandKind, FrameClock, FramePhaseDurations, FrameTimes, PollDecision,
    PresentOutcome,
};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// Both halves of this harness's claim, pinned in ONE test so they can
/// never interleave across threads regardless of runner (see this file's
/// own module doc's "One test, not two, and why"):
///
/// 1. **The measured claim:** after warmup, every further
///    stamp-input -> poll(Produce) -> record_frame cycle allocates exactly
///    zero bytes — even though telemetry (input-epoch stamping and the
///    fixed-capacity history ring) runs on every one of them.
/// 2. **The negative control the claim above depends on:** `frames_since`
///    (the consumer PULL side, never claimed to be zero-allocation — see
///    `crate::frame_telemetry`'s own module doc) DOES allocate. Without
///    this, a broken counting allocator (or a no-op-by-accident harness)
///    would make claim 1 vacuous. Run AFTER claim 1's own loop, on the
///    SAME clock, so nothing about it can retroactively taint the
///    already-completed measurement above.
#[test]
fn frame_path_allocates_nothing_while_frames_since_pull_side_does() {
    let clock = FrameClock::with_source(ClockSource::Platform);

    // Warmup: settles this process's first-allocation costs (e.g. any
    // one-time lazy static / TLS init in `web_time` or `std`) that are not
    // part of the per-frame path.
    clock.mark_demand(DemandKind::Dirty);
    let now = clock.now();
    assert_eq!(
        clock.poll(now, flui_scheduler::FramesInFlight::NONE),
        PollDecision::Produce,
        "warmup produce"
    );
    let _ = clock.record_frame(
        clock.telemetry_cut(),
        address(),
        FrameEpoch::ZERO,
        frame_times(now),
        PresentOutcome::Presented,
        None,
    );

    const CYCLES: usize = 10_000;
    let mut cycles_with_allocation = 0usize;
    let mut worst_cycle_bytes = 0_u64;
    let mut frame_path_alloc_calls = 0_u64;
    let mut frame_path_alloc_bytes = 0_u64;

    for _ in 0..CYCLES {
        let before = HeapCounts::now();

        let arrival = clock.now();
        let _epoch_id = clock.stamp_input_epoch(arrival);
        clock.mark_demand(DemandKind::Dirty);
        let now = clock.now();
        let decision = clock.poll(now, flui_scheduler::FramesInFlight::NONE);
        assert_eq!(decision, PollDecision::Produce, "every cycle must produce");
        let _snapshot = clock.record_frame(
            clock.telemetry_cut(),
            address(),
            FrameEpoch::ZERO,
            frame_times(now),
            PresentOutcome::Presented,
            None,
        );

        let spent = HeapCounts::now().since(before);
        let (calls_this_cycle, bytes_this_cycle) = (spent.allocations, spent.allocated_bytes);
        frame_path_alloc_calls += calls_this_cycle;
        frame_path_alloc_bytes += bytes_this_cycle;
        if calls_this_cycle != 0 {
            cycles_with_allocation += 1;
            worst_cycle_bytes = worst_cycle_bytes.max(bytes_this_cycle);
        }
    }

    eprintln!(
        "frame_telemetry_allocation: {CYCLES} stamp+poll+record cycles -- frame path (the \
         claim under test): {frame_path_alloc_calls} allocating calls, \
         {frame_path_alloc_bytes} bytes total, {worst_cycle_bytes} bytes on the worst single \
         cycle, {cycles_with_allocation} cycles allocated at least once"
    );

    assert_eq!(
        cycles_with_allocation, 0,
        "{cycles_with_allocation} of {CYCLES} stamp+poll+record cycles allocated at least \
         once (worst cycle: {worst_cycle_bytes} bytes) — the frame-telemetry path \
         (InputEpochs, FrameHistory) must be zero-allocation on every steady-state cycle"
    );

    // Overflowing input-epoch burst (> MAX_COALESCED_INPUT_EPOCHS = 8 per frame,
    // routine on 1 kHz pointer drags at 60 Hz): after one warm overflow frame
    // populates `PendingInputEpochs::dropped`, steady-state overflow frames must
    // allocate zero bytes.
    for _ in 0..16 {
        let _ = clock.stamp_input_epoch(clock.now());
    }
    clock.mark_demand(DemandKind::Dirty);
    let now = clock.now();
    let _ = clock.poll(now, flui_scheduler::FramesInFlight::NONE);
    let warm_overflow = clock.record_frame(
        clock.telemetry_cut(),
        address(),
        FrameEpoch::ZERO,
        frame_times(now),
        PresentOutcome::Presented,
        None,
    );
    assert!(
        warm_overflow.input_epochs.overflowed(),
        "16 epochs per frame overflows the 8-slot coalescing ring"
    );

    let mut overflow_alloc_calls = 0_u64;
    for _ in 0..10 {
        let before = HeapCounts::now();
        for _ in 0..16 {
            let _ = clock.stamp_input_epoch(clock.now());
        }
        clock.mark_demand(DemandKind::Dirty);
        let now = clock.now();
        let _ = clock.poll(now, flui_scheduler::FramesInFlight::NONE);
        let snapshot = clock.record_frame(
            clock.telemetry_cut(),
            address(),
            FrameEpoch::ZERO,
            frame_times(now),
            PresentOutcome::Presented,
            None,
        );
        assert!(snapshot.input_epochs.overflowed());
        overflow_alloc_calls += HeapCounts::now().since(before).allocations;
    }
    assert_eq!(
        overflow_alloc_calls, 0,
        "steady-state overflow input-epoch frames allocated {overflow_alloc_calls} times"
    );

    // Warm post-frame callback dispatch: draining a frame's callbacks must reuse
    // `queue` and `active` capacity with zero intermediate Vec allocations.
    use flui_scheduler::__runtime::DriveFrame as _;
    let scheduler = flui_scheduler::UpdateScheduler::new();
    let owner = flui_scheduler::OwnerFrame::try_new(&scheduler).expect("owner frame");
    let post_frame = owner.post_frame_handle();
    for _ in 0..4 {
        let _ = post_frame.schedule(Box::new(|_: &flui_scheduler::FrameTiming| {}));
    }
    owner
        .drive_frame(clock.now(), || {}, || {})
        .expect("warmup post-frame drive");
    let mut post_frame_alloc_calls = 0_u64;
    for _ in 0..8 {
        let cb: flui_scheduler::PostFrameCallback = Box::new(|_| {});
        let _ = post_frame.schedule(cb);
        let before = HeapCounts::now();
        owner
            .drive_frame(clock.now(), || {}, || {})
            .expect("warm post-frame drive");
        post_frame_alloc_calls += HeapCounts::now().since(before).allocations;
    }
    assert_eq!(
        post_frame_alloc_calls, 0,
        "warm post-frame callback dispatch allocated {post_frame_alloc_calls} times"
    );

    // Negative control: same clock, right after the measured loop above --
    // if this did NOT allocate, the zero-allocation claim just pinned would
    // be proving nothing (a no-op counting allocator would pass it too).
    let bytes_before_pull = HeapCounts::now().allocated_bytes;
    let pulled = clock.frames_since(None);
    let bytes_after_pull = HeapCounts::now().allocated_bytes;

    assert!(!pulled.is_empty());
    assert!(
        bytes_after_pull > bytes_before_pull,
        "frames_since must allocate its returned Vec — if it didn't, the frame-path \
         zero-allocation claim above would be proving nothing"
    );
}

/// The one presentation these frames belong to.
fn address() -> PresentationAddress {
    PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(1),
    }
}

/// Every stage of a frame at one instant.
fn frame_times(now: flui_scheduler::Instant) -> FrameTimes {
    FrameTimes {
        clock_timestamp: now,
        segment_start: now,
        segment_end: now,
        submit_at: now,
        phases: FramePhaseDurations::default(),
    }
}
