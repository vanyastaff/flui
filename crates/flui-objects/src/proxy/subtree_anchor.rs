//! `RenderSubtreeAnchor`: a wrapper that names its place in the render tree.

use flui_foundation::inspect::{Fields, Inspect};
use flui_rendering::layout::{Hooks, Render, RenderConfig, SubtreeAnchor, Through};

/// Names itself in a [`SubtreeAnchor`] while it is mounted, and changes nothing else.
///
/// A route, a hero or a focus node measures the subtree it owns against another one by the id of
/// a node at its root. A stateful view owns no such node, and `BuildContext` finds those above it
/// alone, so a view stands this one there. It keeps no picture of its own, unlike a repaint
/// boundary, and is no bound for the pointer: a child that paints outside the box is hit there,
/// as it would be without the anchor.
///
/// It serves a box tree and a sliver tree. In a sliver tree the node it names answers
/// `PipelineOwner::sliver_layout`.
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderSubtreeAnchor {
    #[affects(none)]
    anchor: SubtreeAnchor,
}

impl RenderSubtreeAnchor {
    /// A wrapper named in `anchor`.
    #[must_use]
    pub const fn new(anchor: SubtreeAnchor) -> Self {
        Self { anchor }
    }

    /// Where it is named.
    #[must_use]
    pub const fn anchor(&self) -> &SubtreeAnchor {
        &self.anchor
    }
}

impl Render for RenderSubtreeAnchor {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .bounds_no_hits()
        .identity(|node| Some(&node.anchor));
}

impl Inspect for RenderSubtreeAnchor {
    fn kind(&self) -> &'static str {
        "RenderSubtreeAnchor"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        // Absent while unmounted.
        out.field("render_id", &self.anchor.get());
    }
}
