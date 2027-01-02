//! Frame performance over a span (ADR-0238 §10): what `perf.stop` reports and the budget
//! `perf.expect` judges it against.
//!
//! Times are milliseconds. Dropped and janky frames need the presentation's refresh period, or
//! the interval of its frames where the host shows each for several refreshes; when neither is
//! known they are `None`, and a budget that names them cannot judge.

mod explained;
mod type_name;

pub use explained::{
    BudgetSource, EngineStage, FrameCost, PerfExplainParams, PerfExplanation, StageTimes, StepCost,
    WorkCost, WorkParts,
};
pub use type_name::short_type_name;

use crate::tree::WindowId;
use crate::verdict::Verdict;

/// `perf.start`: begin keeping frame samples for a window.
///
/// A span is a hold of its caller's lease (ADR-0421 §1), one per lease: another lease's span never
/// refuses this one's `perf.start` and never ends with this one's `perf.stop`. A `perf.start`
/// while the lease's own span runs is refused `invalid_argument`, and so is a `perf.stop` with
/// none running. A span ends with its lease.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PerfStartParams {
    /// The window.
    pub window: WindowId,
    /// A dropped frame whose work exceeds this many refresh periods is janky too; 2 when
    /// absent. Finite and at least 1: any other value is refused `invalid_argument`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub jank_multiplier: Option<f64>,
    /// How many of the worst frames to report; 5 when absent, at most 64: a larger number
    /// reports 64.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub worst: Option<u32>,
    /// How many of the views that took the longest to build to report; 10 when absent, at most
    /// 64: a larger number reports 64. Each build is timed for it, which its frame's time then holds:
    /// a span that measures frames alone asks for 0, and times none.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub views: Option<u32>,
    /// Whether the span keeps the time line that `perf.explain` sums up and `perf.read` answers whole.
    /// It is what the window's owners did in each frame, in order (ADR-0603). The window keeps one, of
    /// 262 144 events, while a span of it asked; each build, layout and paint is timed for it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub timeline: Option<bool>,
}

impl PerfStartParams {
    /// Samples for `window` with the default jank threshold.
    #[must_use]
    pub const fn new(window: WindowId) -> Self {
        Self {
            window,
            jank_multiplier: None,
            worst: None,
            views: None,
            timeline: None,
        }
    }
}

/// Percentiles of a set of times, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Distribution {
    /// The median.
    pub p50: f64,
    /// The 90th percentile.
    pub p90: f64,
    /// The 95th percentile.
    pub p95: f64,
    /// The 99th percentile.
    pub p99: f64,
    /// The largest.
    pub max: f64,
}

impl Distribution {
    /// The percentiles `p50`, `p90`, `p95`, `p99` and the largest.
    #[must_use]
    pub const fn new(p50: f64, p90: f64, p95: f64, p99: f64, max: f64) -> Self {
        Self {
            p50,
            p90,
            p95,
            p99,
            max,
        }
    }
}

/// How often a window's motion tracks moved on without a frame of the window's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TickCount {
    /// The ticks the window presented.
    pub shown: u64,
    /// The ticks that were due while a track moved and that the window showed nothing new at:
    /// the thread that draws was late, the window had no room, or a draw failed. One is due at
    /// each refresh of the display, or at every second or later one on a machine that saves
    /// energy, as the window's frames are; at 60 Hz while the display's period is unknown. They
    /// are counted by the draw that ends the wait, a tick or a frame of the window's own: a wait
    /// that began before the span counts whole, and one that still runs as it ends does not.
    pub passed_over: u64,
}

impl TickCount {
    /// `shown` ticks, and `passed_over` ones nothing was drawn at.
    #[must_use]
    pub const fn new(shown: u64, passed_over: u64) -> Self {
        Self { shown, passed_over }
    }
}

/// Input-to-present latency in INP's three phases.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Latency {
    /// From the routing of the input to the showing of the frame that carried it.
    pub total: Distribution,
    /// From the routing of the input to the start of the frame that carried it.
    pub input_delay: Distribution,
    /// That frame's build, layout and paint.
    pub processing: Distribution,
    /// From that frame's submit to its showing.
    pub presentation_delay: Distribution,
}

impl Latency {
    /// The distributions of the whole latency and of its phases.
    #[must_use]
    pub const fn new(
        total: Distribution,
        input_delay: Distribution,
        processing: Distribution,
        presentation_delay: Distribution,
    ) -> Self {
        Self {
            total,
            input_delay,
            processing,
            presentation_delay,
        }
    }
}

vocabulary! {
    /// A phase of a frame.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum FramePhase {
        /// Input dispatch.
        Input => "input",
        /// Animation ticks and build.
        Build => "build",
        /// Layout.
        Layout => "layout",
        /// Paint.
        Paint => "paint",
        /// Semantics publish.
        Semantics => "semantics",
        /// Layer commit.
        Commit => "commit",
        /// Raster and submit.
        Submit => "submit",
    }
}

/// How long one phase of a frame took.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PhaseTime {
    /// The phase.
    pub phase: FramePhase,
    /// How long, in milliseconds.
    pub ms: f64,
}

impl PhaseTime {
    /// `phase` took `ms`.
    #[must_use]
    pub const fn new(phase: FramePhase, ms: f64) -> Self {
        Self { phase, ms }
    }
}

/// One frame among the worst of a span.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FrameSample {
    /// The frame's number in the window.
    pub frame: u64,
    /// Its frame time, in milliseconds, as [`PerfReport::frame_time`] measures it.
    pub ms: f64,
    /// Its phases. The `submit` phase runs from the end of paint to the submit's return, so
    /// it includes the wait for the next vsync where the backend's present blocks, and is not
    /// part of the frame time.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub phases: Vec<PhaseTime>,
    /// The `perf.tag` states active during it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub tags: Vec<String>,
}

impl FrameSample {
    /// Frame `frame`, which took `ms`, with no phase and no tag.
    #[must_use]
    pub const fn new(frame: u64, ms: f64) -> Self {
        Self {
            frame,
            ms,
            phases: Vec::new(),
            tags: Vec::new(),
        }
    }

    /// With how long each of its phases took.
    #[must_use]
    pub fn phases(mut self, phases: Vec<PhaseTime>) -> Self {
        self.phases = phases;
        self
    }
}

vocabulary! {
    /// Why a view built: what asked for it. One build can have several causes.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum BuildCause {
        /// It entered the tree.
        InitialMount => "initial_mount",
        /// Its parent built and handed it a view that is not known to equal the one before, or an
        /// equal one while it was to build for another cause.
        ParentUpdate => "parent_update",
        /// Its state changed.
        StateChange => "state_change",
        /// A value it inherits changed.
        DependencyChange => "dependency_change",
        /// An animation it listens to moved.
        AnimationTick => "animation_tick",
        /// A future or a stream gave it a value.
        AsyncCompletion => "async_completion",
        /// Its constraints changed.
        LayoutChange => "layout_change",
        /// A list built its children on demand.
        ChildListChange => "child_list_change",
        /// The window's root view was replaced.
        RootChange => "root_change",
        /// A hot reload replaced the code.
        HotReload => "hot_reload",
        /// A signal it read was written.
        SignalChange => "signal_change",
        /// A cause this vocabulary has no name for. One a newer schema added reads as this one.
        #[cfg_attr(feature = "serde", serde(other))]
        Unknown => "unknown",
    }
}

/// How many builds of a view had one cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CauseCount {
    /// The cause.
    pub cause: BuildCause,
    /// The builds that had it.
    pub builds: u64,
}

impl CauseCount {
    /// `builds` builds for `cause`.
    #[must_use]
    pub const fn new(cause: BuildCause, builds: u64) -> Self {
        Self { cause, builds }
    }
}

/// What every element of one view, created at one place, built over the span.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ViewCost {
    /// The view, as `inspect.widget_tree` names it (`TodoRow`).
    pub view: String,
    /// The view's whole type (`todo::list::TodoRow`).
    pub type_name: String,
    /// Where the view is created (`src/list.rs:41:9`), for a view that records it, in a build of
    /// the app that keeps it. The same view created at two places is two entries then.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub created_at: Option<String>,
    /// Builds, first ones included.
    pub builds: u64,
    /// Times its parent built and handed it an equal view, and it built nothing.
    pub skips: u64,
    /// The time its builds took, in milliseconds, without what its children built. Comparing views,
    /// `did_update_view` and render objects are in no view's time.
    pub ms: f64,
    /// Why it built.
    pub causes: Vec<CauseCount>,
    /// Why the view builds whenever its parent does, though nothing it shows changed: the field
    /// whose type has no comparison, `enum` for an enum without `PartialEq`, `always_rebuild`
    /// for a view that declines, `hand_written` for one that implements `View` by hand and
    /// compares nothing. `#[derive(ViewValue)]` on the field's type, or `PartialEq` on a view that
    /// derives, lets it be skipped; a view that implements `View` by hand says so in
    /// `should_skip_rebuild`. Absent for a view that is compared, and in a build of the app that
    /// keeps no places of creation.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub uncompared: Option<String>,
}

impl ViewCost {
    /// The view named `view`, of the type `type_name`, with nothing counted yet.
    #[must_use]
    pub fn new(view: impl Into<String>, type_name: impl Into<String>) -> Self {
        Self {
            view: view.into(),
            type_name: type_name.into(),
            ..Self::default()
        }
    }
}

/// What `perf.stop` answers for the span since `perf.start`.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PerfReport {
    /// Frames presented.
    pub frames: u64,
    /// Frame times: the work of each frame on the thread that builds, lays out and paints it,
    /// from the start of build to the end of paint. The submit is not part of it: on a backend
    /// whose present blocks, the submit's span holds the wait for the next vsync, and raster
    /// work after the hand-off to a raster thread is not timed here at all.
    pub frame_time: Distribution,
    /// Raster CPU times per presented frame, in milliseconds, summing the raster phases
    /// (`plan`, `record`, `lower`, `replay`, `blit`, `overlay`, `submit`) and excluding
    /// `present` so blocking vsync waits are not counted as raster work. `None` when no
    /// presented frame in the span reported raster phase timings.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub raster_time: Option<Distribution>,
    /// GPU execution times per presented frame, in milliseconds, from hardware timestamp
    /// queries (ADR-0388). Frames whose GPU timestamp arrives after `perf.stop` are not
    /// included. `None` when no frame's GPU time landed during the span.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub gpu_time: Option<Distribution>,
    /// The refresh period every frame of the span was judged against, in milliseconds; for a
    /// span with no frame, the period at `perf.stop`. `None` when a frame had no known period,
    /// or when frames were judged against different ones (the window moved to a display with
    /// another period).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub refresh_period_ms: Option<f64>,
    /// Frames that missed their present deadline: whose frame time exceeded the refresh
    /// period the frame was judged against, each against that of the display the window was on
    /// when it presented, or against the interval of its frames where the host showed each for
    /// several refreshes. A frame that missed the deadline only in its submit is not
    /// counted, since the frame time does not hold the submit. `None` when a frame of the span
    /// had no known period.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub dropped: Option<u32>,
    /// The dropped frames whose frame time also exceeded `jank_multiplier` refresh periods:
    /// the hitches among them, each counted in `dropped` too. `None` when `dropped` is.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub janky: Option<u32>,
    /// The latency of each input a frame of the span carried, from its routing to the showing
    /// the platform reported for that frame (ADR-0347). `None` when no such frame carried input:
    /// on a window whose host reports no presentation, for one.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub input_to_present: Option<Latency>,
    /// The ticks of the window's motion tracks: the scene it shows, drawn again at a later time of
    /// an animation that nothing else in the window changes with. They are not among `frames`,
    /// and no time or budget here is about them: a tick builds, lays out and paints nothing.
    /// `None` where the host does not count them.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub track_ticks: Option<TickCount>,
    /// The worst frames, worst first.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub worst: Vec<FrameSample>,
    /// The views whose builds took the most time, longest first: at most as many as
    /// `perf.start` asked for.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub views: Vec<ViewCost>,
}

/// A time limit, absolute or in refresh periods.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum TimeLimit {
    /// Milliseconds.
    Ms(f64),
    /// Refresh periods; cannot judge without a period.
    Periods(f64),
}

/// The limits a target's runs must stay within; a limit left out is not judged.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PerfBudget {
    /// Dropped frames at most. A janky frame is a dropped frame, so the limit holds the worst
    /// hitch of the span too.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub max_dropped: Option<u32>,
    /// The 95th-percentile frame time at most.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub p95_frame_time: Option<TimeLimit>,
    /// The 95th-percentile input-to-present latency at most.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub p95_input_to_present: Option<TimeLimit>,
}

/// One target's budget, keyed like `android:SM-G991B`.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TargetBudget {
    /// The target.
    pub target: String,
    /// Its limits.
    pub budget: PerfBudget,
}

/// `perf.expect`: judge a target's runs against its budget. The caller ran the span
/// `reports.len()` times; the median of the per-run percentiles is judged.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PerfExpectParams {
    /// The target the runs were on.
    pub target: String,
    /// The budgets by target; a target with no entry cannot be verified, never passes.
    pub budgets: Vec<TargetBudget>,
    /// One report per run.
    pub reports: Vec<PerfReport>,
}

/// What `perf.expect` answers.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PerfVerdict {
    /// Pass, fail, or cannot verify.
    pub verdict: Verdict,
    /// Each limit exceeded, or each reason a limit could not be judged, for people.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub reasons: Vec<String>,
    /// The median of the runs, as judged.
    pub median: PerfReport,
}
