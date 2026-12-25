//! `RenderIgnorePointer`: hides its child from pointers, in a box tree and in a sliver tree.

use flui_foundation::inspect::Inspect;
use flui_rendering::{
    RenderUpdateImpact,
    layout::{Hit, Hooks, Render, RenderConfig, Through},
};

/// A render object that, while `ignoring`, is hit nowhere, and neither is its child: a pointer
/// sees through to what lies below.
///
/// Layout and paint are the child's. It serves a box tree and a sliver tree alike.
/// [`RenderAbsorbPointer`](crate::RenderAbsorbPointer) keeps the position from what lies below
/// too.
#[derive(Debug, RenderConfig, Inspect)]
pub struct RenderIgnorePointer {
    #[affects(by = reach)]
    #[inspect(default)]
    ignoring: bool,
}

/// What a change of `ignoring` marks. The input regions say whether presses reach the subtree and
/// are collected on composited frames, so it marks a paint beside the semantics.
fn reach(shown: &bool, next: &bool) -> RenderUpdateImpact {
    if shown == next {
        RenderUpdateImpact::NONE
    } else {
        RenderUpdateImpact::SEMANTICS | RenderUpdateImpact::PAINT
    }
}

impl RenderIgnorePointer {
    /// A child hidden from pointers while `ignoring`.
    #[must_use]
    pub const fn new(ignoring: bool) -> Self {
        Self { ignoring }
    }
}

impl Render for RenderIgnorePointer {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .hit(|node| {
            if node.ignoring {
                Hit::NOTHING
            } else {
                Hit::CHILD
            }
        })
        // Presses here reach nothing of the subtree, so under an application's title bar a
        // press-taking descendant keeps moving the window instead of leaving a dead cut-out.
        .passes_presses(|node| node.ignoring)
        // What a pointer cannot reach here, an assistive technology cannot act on either: the
        // subtree stays announced and its actions are blocked.
        .semantics(|node, semantics| semantics.set_blocks_user_actions(node.ignoring));
}
