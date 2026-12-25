//! `RenderPressPassThrough`: a wrapper whose subtree's presses move the window
//! as the application's title bar around it does (ADR-0286).
//!
//! Under a move area the input-region walk cuts every press-claiming node out as window
//! content. A subtree that listens to presses but should still drag the window, a
//! decoration that only animates on a press for instance, is wrapped in
//! this object. Layout, paint and hit-testing are the child's.

use flui_foundation::inspect::{Fields, Inspect};
use flui_rendering::layout::{Hooks, Render, RenderConfig, Through};

/// A render object whose subtree's presses move the window while it is enabled.
#[derive(Debug, RenderConfig)]
pub struct RenderPressPassThrough {
    #[affects(paint)]
    enabled: bool,
}

impl RenderPressPassThrough {
    /// A child whose presses pass through to the move area around it while `enabled`.
    #[must_use]
    pub const fn new(enabled: bool) -> Self {
        Self { enabled }
    }
}

impl Inspect for RenderPressPassThrough {
    fn kind(&self) -> &'static str {
        "RenderPressPassThrough"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("disabled", &!self.enabled).default(&false);
    }
}

impl Render for RenderPressPassThrough {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.passes_presses(|node| node.enabled);
}
