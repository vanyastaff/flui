//! `RenderRepaintBoundary`: records the paint of its child apart.

use flui_foundation::inspect::Inspect;
use flui_rendering::layout::{Boundary, Hooks, Render, RenderConfig, Through};

/// A render object whose subtree is recorded apart: when the subtree repaints, its siblings and
/// ancestors keep what they recorded, and when they repaint, it keeps its own.
///
/// It draws nothing itself, and is hit where its child is.
#[derive(Debug, RenderConfig, Inspect)]
pub struct RenderRepaintBoundary;

impl Render for RenderRepaintBoundary {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.boundary(Boundary::Repaint);
}
