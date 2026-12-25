//! [`RenderPopup`]: shows its child on the surface of a popup of its window (ADR-0536 §5).

use flui_foundation::PopupId;
use flui_foundation::inspect::{Fields, Inspect};
use flui_rendering::context::PaintContext;
use flui_rendering::layout::{Boundary, Hooks, Render, RenderConfig, Through};

/// A render object whose child is the page of popup `id`: laid out where its parent places it,
/// drawn on the popup's surface and left out of the window's picture.
///
/// The page's surface may lie past the window's edge, so nothing above the node governs it: no
/// ancestor's clip, fade or transform is drawn on it, a pointer on the window finds nothing of
/// it, and a pointer on the popup's surface is tested from this node
/// ([`PipelineOwner::hit_test_from`](flui_rendering::pipeline::PipelineOwner::hit_test_from)).
/// For a screen reader the page stays in the window's tree as a node of its own, with its bounds
/// where the page lies, uncut and unscaled. An ancestor that paints none of its children, at an
/// opacity of 0 for one, shows no page either.
#[derive(Debug, RenderConfig)]
pub struct RenderPopup {
    #[affects(paint)]
    id: PopupId,
}

impl RenderPopup {
    /// The page of popup `id`.
    #[must_use]
    pub const fn new(id: PopupId) -> Self {
        Self { id }
    }
}

impl Inspect for RenderPopup {
    fn kind(&self) -> &'static str {
        "RenderPopup"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("id", &self.id.get());
    }
}

impl Render for RenderPopup {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .boundary(Boundary::Popup)
        .paint(|shown, ctx| {
            ctx.with_popup(shown.node.id, PaintContext::paint_children_in_order);
        })
        // A boundary of merging too, so the page forms its own node under any ancestor.
        .semantics(|_, config| config.set_merge_boundary(true));
}
