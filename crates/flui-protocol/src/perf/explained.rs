//! Where the time of a window's frames went (`perf.explain`, ADR-0603 §7): the time line of a span
//! summed up by a driver, small enough for a model to read.
//!
//! Times are milliseconds, to a hundredth.

mod lines;

use super::Distribution;
use crate::timeline::WorkKind;
use crate::tree::WindowId;

/// `perf.explain`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PerfExplainParams {
    /// The window.
    pub window: WindowId,
    /// One frame to tell of alone, by its number, with more of its work.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub frame: Option<u64>,
    /// Only the frames after this one; every frame since the span began when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub since_frame: Option<u64>,
    /// How long a frame may take, in milliseconds; the time the display gives it when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub budget_ms: Option<f64>,
}

impl PerfExplainParams {
    /// Every frame of `window` since the span began.
    #[must_use]
    pub const fn new(window: WindowId) -> Self {
        Self {
            window,
            frame: None,
            since_frame: None,
            budget_ms: None,
        }
    }

    /// The frame `frame` alone.
    #[must_use]
    pub const fn frame(mut self, frame: u64) -> Self {
        self.frame = Some(frame);
        self
    }

    /// Only the frames after `frame`.
    #[must_use]
    pub const fn since_frame(mut self, frame: u64) -> Self {
        self.since_frame = Some(frame);
        self
    }

    /// Each frame may take `budget_ms`.
    #[must_use]
    pub const fn budget_ms(mut self, budget_ms: f64) -> Self {
        self.budget_ms = Some(budget_ms);
        self
    }
}

vocabulary! {
    /// Who said how long a frame may take.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum BudgetSource {
        /// The caller.
        Asked => "asked",
        /// The app: the time to the window's next frame on its display.
        Display => "display",
        /// Nobody: the app does not know its display's rate, and 60 frames a second are taken for it.
        Assumed => "assumed",
    }
}

/// How long one stage of the frames took, each frame's on its own.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct StageTimes {
    /// The frames whose time at this stage is known.
    pub frames: u32,
    /// Those of them that took longer than the budget at this stage alone.
    pub past_budget: u32,
    /// The times.
    pub ms: Distribution,
}

impl StageTimes {
    /// `frames` frames, `past_budget` of them too long, that took `ms`.
    #[must_use]
    pub const fn new(frames: u32, past_budget: u32, ms: Distribution) -> Self {
        Self {
            frames,
            past_budget,
            ms,
        }
    }
}

/// What a time was spent on, with nothing counted twice.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkParts {
    /// Building views.
    pub build_ms: f64,
    /// Laying render objects out, without the builds a layout asked for.
    pub layout_ms: f64,
    /// Painting render objects.
    pub paint_ms: f64,
    /// Telling accessibility readers what the tree says.
    pub semantics_ms: f64,
    /// Making what was painted the scene that is shown.
    pub scene_ms: f64,
    /// The rest of the work on the thread that does these.
    pub rest_ms: f64,
    /// The steps of the raster, on its own thread.
    pub raster_ms: f64,
    /// The passes on the GPU.
    pub gpu_ms: f64,
}

impl WorkParts {
    /// The parts of the thread that builds, lays out and paints: all but the engine's.
    #[must_use]
    pub const fn work_ms(&self) -> f64 {
        self.build_ms
            + self.layout_ms
            + self.paint_ms
            + self.semantics_ms
            + self.scene_ms
            + self.rest_ms
    }
}

/// What one kind of work on one type cost.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkCost {
    /// What was done.
    pub kind: WorkKind,
    /// The type of the view that was built, or of the render object: with its modules where they fit in
    /// [`PerfExplanation::MAX_NAME`], else as [`short_type_name`](super::short_type_name) has it.
    pub name: String,
    /// Where the view is created (`src/list.rs:41:9`), where its build keeps that.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub created_at: Option<String>,
    /// How often it was done.
    pub times: u64,
    /// How long it took in all, without the work it held.
    pub own_ms: f64,
    /// How long it took in all, with the work it held.
    pub with_held_ms: f64,
    /// How long the longest one of them took, with the work it held.
    pub longest_ms: f64,
    /// The number of the frame that one is of, over several frames.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub longest_frame: Option<u64>,
}

impl WorkCost {
    /// `kind` on `name`, with no time yet.
    #[must_use]
    pub fn new(kind: WorkKind, name: impl Into<String>, created_at: Option<String>) -> Self {
        Self {
            kind,
            name: name.into(),
            created_at,
            times: 0,
            own_ms: 0.0,
            with_held_ms: 0.0,
            longest_ms: 0.0,
            longest_frame: None,
        }
    }
}

vocabulary! {
    /// Where the engine did a step.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum EngineStage {
        /// On the thread of the raster.
        Raster => "raster",
        /// On the GPU.
        Gpu => "gpu",
    }
}

/// What the steps of the engine of one name cost.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct StepCost {
    /// Where they were done.
    pub stage: EngineStage,
    /// The name of the step, or the label of the pass.
    pub name: String,
    /// How many there were.
    pub times: u64,
    /// How long they took in all.
    pub ms: f64,
}

impl StepCost {
    /// So many steps `name` of `stage`, which took `ms`.
    #[must_use]
    pub fn new(stage: EngineStage, name: impl Into<String>, times: u64, ms: f64) -> Self {
        Self {
            stage,
            name: name.into(),
            times,
            ms,
        }
    }
}

/// One frame and what it was spent on.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FrameCost {
    /// Its number, once the app counted it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub frame: Option<u64>,
    /// Its parts.
    pub parts: WorkParts,
    /// The heaviest steps of its raster or its GPU passes, where that stage took the longest: at most 3.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub steps: Vec<StepCost>,
    /// The work that took the most time of its own, first.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub work: Vec<WorkCost>,
    /// How many more there were.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub more_work: u32,
}

impl FrameCost {
    /// The frame `frame`, made of `parts`.
    #[must_use]
    pub const fn new(frame: Option<u64>, parts: WorkParts) -> Self {
        Self {
            frame,
            parts,
            steps: Vec::new(),
            work: Vec::new(),
            more_work: 0,
        }
    }
}

/// What `perf.explain` answers.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PerfExplanation {
    /// How long a frame may take.
    pub budget_ms: f64,
    /// Who said so.
    pub budget_from: BudgetSource,
    /// The frames read.
    pub frames: u32,
    /// The first and the last of their numbers.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub numbers: Option<(u64, u64)>,
    /// From the start of the first of them to the end of the last.
    pub over_ms: f64,
    /// The build, layout and paint of each, which one thread does.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub work: Option<StageTimes>,
    /// The raster of each, where the app told it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub raster: Option<StageTimes>,
    /// The GPU's passes of each, where the app told them.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub gpu: Option<StageTimes>,
    /// What all of them together were spent on.
    pub parts: WorkParts,
    /// How often the window built, laid out or painted and presented nothing. No other number here
    /// holds that work.
    pub presented_nothing: u32,
    /// How long that took in all.
    pub presented_nothing_ms: f64,
    /// The work that took the most time of its own over all the frames, first: at most 10.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub heaviest: Vec<WorkCost>,
    /// How many more there were.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub more_work: u32,
    /// The steps of the engine that took the most time over all the frames, first: at most 5.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub steps: Vec<StepCost>,
    /// The frames whose longest stage took the longest, first: at most 5, or the one asked for.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub slowest: Vec<FrameCost>,
    /// What makes the numbers say less than they seem to, and what to do about it, for people.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub cautions: Vec<String>,
}

impl PerfExplanation {
    /// The most kinds of work told over all the frames.
    pub const MAX_HEAVIEST: usize = 10;
    /// The most frames told of.
    pub const MAX_SLOWEST: usize = 5;
    /// The most kinds of work told of each of them.
    pub const MAX_WORK: usize = 3;
    /// The most told of a frame that was asked for alone.
    pub const MAX_WORK_ALONE: usize = 20;
    /// The most steps of the engine told over all the frames.
    pub const MAX_STEPS: usize = 5;
    /// The most told of each frame.
    pub const MAX_FRAME_STEPS: usize = 3;
    /// The most bytes of a type's name or a place.
    pub const MAX_NAME: usize = 160;

    /// No frame, each of which may take `budget_ms`.
    #[must_use]
    pub const fn new(budget_ms: f64, budget_from: BudgetSource) -> Self {
        Self {
            budget_ms,
            budget_from,
            frames: 0,
            numbers: None,
            over_ms: 0.0,
            work: None,
            raster: None,
            gpu: None,
            parts: WorkParts {
                build_ms: 0.0,
                layout_ms: 0.0,
                paint_ms: 0.0,
                semantics_ms: 0.0,
                scene_ms: 0.0,
                rest_ms: 0.0,
                raster_ms: 0.0,
                gpu_ms: 0.0,
            },
            presented_nothing: 0,
            presented_nothing_ms: 0.0,
            heaviest: Vec::new(),
            more_work: 0,
            steps: Vec::new(),
            slowest: Vec::new(),
            cautions: Vec::new(),
        }
    }
}
