//! `RenderAbsorbPointer`: takes the pointer hits over its child for itself.

use flui_foundation::inspect::Inspect;
use flui_rendering::layout::{Hit, Hooks, Render, RenderConfig, Through};

/// A render object that, while `absorbing`, takes any pointer hit within its bounds for itself:
/// its child is not tested, and neither is what lies below.
///
/// Layout and paint are the child's. [`RenderIgnorePointer`](crate::RenderIgnorePointer) lets the
/// position through to what lies below instead.
#[derive(Debug, RenderConfig, Inspect)]
pub struct RenderAbsorbPointer {
    #[affects(semantics)]
    #[inspect(default)]
    absorbing: bool,
}

impl RenderAbsorbPointer {
    /// A child whose pointer hits are taken while `absorbing`.
    #[must_use]
    pub const fn new(absorbing: bool) -> Self {
        Self { absorbing }
    }
}

impl Render for RenderAbsorbPointer {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .hit(|node| {
            if node.absorbing {
                Hit::ABSORB
            } else {
                Hit::CHILD
            }
        })
        // What a pointer cannot reach here, an assistive technology cannot act on either: the
        // subtree stays announced and its actions are blocked.
        .semantics(|node, semantics| semantics.set_blocks_user_actions(node.absorbing));
}
