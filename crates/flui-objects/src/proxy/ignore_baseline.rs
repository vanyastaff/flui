//! [`RenderIgnoreBaseline`]: hides its child's baseline from the parent.
//!
//! # What it is for
//!
//! A baseline-aligning parent, a `RenderFlex` row with
//! `CrossAxisAlignment::Baseline`, shifts each child down so their baselines
//! meet, and sizes itself to the tallest ascent plus the deepest descent. A
//! child with a large font therefore drags the whole row taller and pushes its
//! siblings down. Wrapping that child here takes it out of the baseline
//! computation: the parent sees no baseline, so it neither aligns the child
//! nor lets it grow the row, and the child sits flush at the cross start.

use flui_foundation::inspect::Inspect;
use flui_rendering::layout::{Hooks, Line, Render, RenderConfig, Through};

/// Excludes its child from the parent's baseline computation.
///
/// Layout, paint, hit-testing and intrinsics pass straight through to the
/// child; a baseline asked before a layout and one asked after it are both
/// `None` whatever the child reports, so a parent sizes itself around what its
/// layout then places.
#[derive(Debug, RenderConfig, Inspect)]
pub struct RenderIgnoreBaseline;

impl Render for RenderIgnoreBaseline {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.line(|_, _| Line::None);
}
