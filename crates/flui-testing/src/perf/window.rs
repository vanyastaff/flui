//! The window a perf scenario counts: [`measure`] runs the scenario's steps
//! and returns what they cost, which a [`Baselines`](super::Baselines) hold
//! takes (ADR-0396 §1).
//!
//! Each window a thread opens takes the next number of that thread's
//! sequence, so a test run again from its start opens the same windows in the
//! same order. That is how a window's instructions are counted (ADR-0396 §3):
//! the hold runs its test again under callgrind with the window's number, and
//! that run collects instructions only while the window with that number runs
//! ([`super::instructions`]).

use std::num::NonZeroU32;

use flui_foundation::IdMint;
use flui_foundation::testing::heap::HeapCounts;

use super::instructions;
use crate::FrameReport;

thread_local! {
    /// The numbers of the windows this thread opens, from 1. libtest runs
    /// each test on a thread of its own, so a test's first window is 1.
    static WINDOWS: IdMint<NonZeroU32> = const { IdMint::new() };
}

/// What a scenario's measured steps cost, as [`measure`] counted it: what
/// they asked of the heap on this thread, and which of the thread's windows
/// they ran in, which a hold that counts instructions runs again.
#[derive(Clone, Copy, Debug)]
pub struct Cost {
    heap: HeapCounts,
    window: NonZeroU32,
}

impl Cost {
    /// What the steps asked of the heap on this thread: allocations,
    /// reallocations and the bytes they asked for. `live_bytes` is zero:
    /// what a window leaves live is a mount's figure, which no frame's
    /// window is held to.
    #[must_use]
    pub fn heap(&self) -> HeapCounts {
        self.heap
    }

    /// The number of the window the steps ran in.
    pub(super) fn window(&self) -> NonZeroU32 {
        self.window
    }
}

/// What a scenario tester's measured window cost and did, as
/// [`Tester::measure`](crate::scenario::Tester::measure) returns it: its
/// [`Cost`], and its [`FrameReport`], the work of everything its steps ran.
#[derive(Clone, Debug)]
pub struct WindowMeasure {
    cost: Cost,
    report: Option<FrameReport>,
}

impl WindowMeasure {
    pub(crate) fn new(cost: Cost, report: Option<FrameReport>) -> Self {
        Self { cost, report }
    }

    /// What the window's steps asked of the heap and which window they ran
    /// in, for a [`Baselines`](super::Baselines) hold.
    #[must_use]
    pub fn cost(&self) -> Cost {
        self.cost
    }

    /// What the window's steps did, phase by phase: the difference of the
    /// window's running totals at its two ends. Every frame a step ran counts,
    /// a frame of an action, an `expect` or a settle as much as one of a pump,
    /// and so does work outside any frame, such as the hit test of a
    /// delivered input. The scene's damage is the last patch's, as a frame's
    /// report gives it. `None` when the host had no window at either end, so a
    /// window that read no totals never reports zero work.
    ///
    /// It holds no [`raster`](FrameReport::raster) section, and its cost would count the heap of a
    /// renderer drawing on this thread: what a renderer did is read frame by frame, from
    /// [`Frame::report`](crate::frame::Frame::report).
    #[must_use]
    pub fn report(&self) -> Option<&FrameReport> {
        self.report.as_ref()
    }
}

/// Runs a scenario's measured steps and returns their result with what they
/// cost.
///
/// The heap counts need the target's `#[global_allocator]` to be the kit's
/// counting allocator (`flui_testing::heap`); without it they are zero. Under
/// a hold that counts instructions, this is the window the run under
/// callgrind collects.
///
/// # Panics
///
/// When this thread has opened `u32::MAX` windows, or the run under callgrind
/// names its window in a form it cannot read.
pub fn measure<R>(steps: impl FnOnce() -> R) -> (R, Cost) {
    let window = WINDOWS
        .with(IdMint::next)
        .expect("BUG: a thread opens fewer than u32::MAX perf windows");
    // Read before the heap is, since reading the environment allocates.
    let collected = instructions::collected_window() == Some(window);
    let before = HeapCounts::now();
    let result = if collected {
        flui_perf_collected_window(|| flui_perf_measured_steps(steps))
    } else {
        flui_perf_measured_steps(steps)
    };
    let heap = HeapCounts {
        live_bytes: 0,
        ..HeapCounts::now().since(before)
    };
    (result, Cost { heap, window })
}

/// The steps of the one window a run under callgrind collects: its
/// `--toggle-collect` names this function ([`instructions::WINDOW_SYMBOL`]),
/// so it keeps its name and stays out of line. `black_box` keeps the call of
/// `steps` from becoming a tail jump, which callgrind would not see return
/// through this frame.
#[inline(never)]
fn flui_perf_collected_window<R>(steps: impl FnOnce() -> R) -> R {
    std::hint::black_box(steps())
}

/// The name of the frame every [`measure`] window's steps run in, for
/// `SiteProfiler::finish` (`flui_testing::heap::sites`) to keep only the
/// allocations inside a window. In the workspace's dev build (opt-level 1,
/// line tables only) `measure` is inlined and no frame of a profile's stack
/// contains the path `perf::window::measure`; this frame stays out of line
/// and keeps its own name.
pub const MEASURED_STEPS: &str = "flui_perf_measured_steps";

/// The frame [`MEASURED_STEPS`] names: out of line so that it is a frame of
/// its own, and `black_box` keeps the call of `steps` from becoming a tail
/// jump that leaves it.
#[inline(never)]
fn flui_perf_measured_steps<R>(steps: impl FnOnce() -> R) -> R {
    std::hint::black_box(steps())
}
