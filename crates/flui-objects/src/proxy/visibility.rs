//! `RenderVisibility`: keeps its child laid out while suppressing its paint.
//!
//! The render object behind `Visibility`'s `maintain_size` branch: a hidden child keeps the
//! space it would occupy visible. It pushes no opacity layer. Layout, paint, accessibility and
//! pointer participation are independent.

use flui_foundation::inspect::{Fields, Inspect};
use flui_rendering::{
    RenderUpdateImpact,
    layout::{Hooks, Render, RenderConfig, Through},
};

/// A render object that lays its child out normally but paints it only while
/// `visible`.
///
/// A hidden child is out of the accessibility tree too, unless
/// [`with_maintain_semantics`](Self::with_maintain_semantics) keeps it there. Hit-testing is left
/// alone: whether a hidden child still receives pointer events is
/// `Visibility::maintain_interactivity`'s business, composed one level up through
/// `IgnorePointer`.
#[derive(Debug, RenderConfig)]
pub struct RenderVisibility {
    #[affects(by = Gate::change)]
    gate: Gate,
}

/// Whether the child is painted, and whether assistive technology keeps it while it is not. The
/// two decide together what a change of either marks.
#[derive(Debug, Clone, Copy)]
struct Gate {
    visible: bool,
    maintain_semantics: bool,
}

impl Gate {
    /// Whether the child is presented to assistive technology and to the input regions.
    const fn presents(self) -> bool {
        self.visible || self.maintain_semantics
    }

    /// What going from `shown` to `next` marks: each answer that differs, once.
    fn change(shown: &Self, next: &Self) -> RenderUpdateImpact {
        let mut impact = RenderUpdateImpact::NONE;
        if shown.visible != next.visible {
            impact |= RenderUpdateImpact::PAINT;
        }
        if shown.presents() != next.presents() {
            impact |= RenderUpdateImpact::SEMANTICS;
        }
        impact
    }
}

impl RenderVisibility {
    /// A child painted while `visible`.
    #[must_use]
    pub const fn new(visible: bool) -> Self {
        Self {
            gate: Gate {
                visible,
                maintain_semantics: false,
            },
        }
    }

    /// Whether a hidden child stays in the accessibility tree. Off by default.
    #[must_use]
    pub const fn with_maintain_semantics(mut self, maintain: bool) -> Self {
        self.gate.maintain_semantics = maintain;
        self
    }
}

impl Inspect for RenderVisibility {
    fn kind(&self) -> &'static str {
        "RenderVisibility"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        // No default on `visible`: the hidden state is the one worth seeing.
        out.field("visible", &self.gate.visible);
        out.field("maintain_semantics", &self.gate.maintain_semantics)
            .default(&false);
    }
}

impl Render for RenderVisibility {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .skip_paint(|node| !node.gate.visible)
        .visits(|shown, _slot| shown.node.gate.presents());
}
