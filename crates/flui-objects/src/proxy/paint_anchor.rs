//! `RenderPaintAnchor`: a repaint boundary its descendants measure their
//! paint position from.
//!
//! Paint is sans-IO: a render object records its fragment in its own
//! coordinates and cannot walk up to an ancestor. A node that has to agree
//! with its relatives on one coordinate space (every skeleton under a
//! shimmer drawing the same band) reads its offset from the nearest anchor
//! through `PaintContext::paint_anchor`, which the paint walk accumulates across
//! inline children and repaint boundaries alike.
//!
//! The anchor is also a repaint boundary: whatever animates against it
//! repaints every frame, and the boundary keeps those frames from repainting
//! the surrounding content.

use flui_foundation::inspect::Inspect;
use flui_rendering::layout::{Boundary, Hooks, Render, RenderConfig, Through};

/// A wrapper that is a paint anchor and a repaint boundary, and adds nothing else to its child.
#[derive(Debug, RenderConfig, Inspect)]
pub struct RenderPaintAnchor;

impl Render for RenderPaintAnchor {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.boundary(Boundary::PaintAnchor);
}
