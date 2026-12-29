//! [`RenderOverPopups`]: shows its child over the popups of its window too (ADR-0536 §5).

use flui_foundation::inspect::Inspect;
use flui_rendering::context::PaintContext;
use flui_rendering::layout::{Hooks, Render, RenderConfig, Through};

/// A render object whose child is drawn where it stands, and over the page of each popup of the
/// window it crosses, at the same place: what follows a pointer from the window onto its menus.
///
/// The surface of a popup lies over its window, so a child without it goes under one. It is laid
/// out, hit and read by a screen reader as its child is. What clips or fades it in the window does
/// neither on a popup.
#[derive(Debug, RenderConfig, Inspect)]
pub struct RenderOverPopups;

impl Render for RenderOverPopups {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.paint(|_, ctx| {
        ctx.with_over_popups(PaintContext::paint_children_in_order);
    });
}
