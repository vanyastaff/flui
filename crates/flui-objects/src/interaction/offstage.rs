//! [`RenderOffstage`]: keeps its child laid out while it is out of the picture.

use flui_foundation::inspect::{Fields, Inspect};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::layout::{Hooks, Render, RenderConfig, Through};

/// Hides its child and gives up the child's room, and keeps the child laid out.
///
/// The child is laid out under the constraints of the node, as it would be shown: a modal route
/// measures itself so at its final geometry before it is seen
/// ([ADR-0020](../../../../docs/adr/ADR-0020-transition-modal-route-seam.md)). The node takes the
/// least room, `constraints.smallest()` in a box tree, which is not zero under a tight parent, and
/// no extent in a sliver tree, whatever scroll correction the child asked for. Nothing of the
/// child is painted, hit, reported as an input region or told to assistive technology.
///
/// Not offstage, the node adds nothing to its child. It serves both trees.
#[derive(Debug, RenderConfig)]
pub struct RenderOffstage {
    #[affects(by = shown_or_hidden)]
    offstage: bool,
}

/// Its own room changes, and what assistive technology is told; the layout repaints.
fn shown_or_hidden(shown: &bool, next: &bool) -> RenderUpdateImpact {
    if shown == next {
        return RenderUpdateImpact::NONE;
    }
    RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS
}

impl RenderOffstage {
    /// Hides the child while `offstage`.
    #[must_use]
    pub const fn new(offstage: bool) -> Self {
        Self { offstage }
    }

    /// Hides the child.
    #[must_use]
    pub const fn hidden() -> Self {
        Self::new(true)
    }

    /// Shows the child.
    #[must_use]
    pub const fn visible() -> Self {
        Self::new(false)
    }

    /// Whether the child is hidden.
    #[must_use]
    pub const fn offstage(&self) -> bool {
        self.offstage
    }
}

impl Inspect for RenderOffstage {
    fn kind(&self) -> &'static str {
        "RenderOffstage"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("offstage", &self.offstage).default(&false);
    }
}

impl Render for RenderOffstage {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.offstage(Self::offstage);
}
