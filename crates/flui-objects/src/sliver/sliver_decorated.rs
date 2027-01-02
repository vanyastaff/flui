//! `RenderDecoratedSliver`: a sliver that passes layout through to its one sliver child and
//! paints a [`BoxDecoration`] behind it or in front of it, over the sliver's maximum paint
//! rectangle.
//!
//! # The decoration covers the whole sliver, not the visible slice
//!
//! The node keeps the constraints and the geometry of its last layout ([`Through<Kept>`](Through)),
//! and the rectangle the decoration covers is [`MaxPaintRect`] of the two. The rectangle starts at
//! minus the scroll offset and runs the
//! geometry's maximum paint extent, so the decoration scrolls with the content, covers items a
//! lazy child has not built, and draws its rounded corners, its border and its gradient's ends
//! at the sliver's real start and end, in every axis direction (flutter/flutter#107498). A child
//! that pins part of itself keeps that part inside the rectangle, so a decoration around a pinned
//! header follows the header, overscrolled or reversed (flutter/flutter#179801). A child of
//! endless content is covered as far as the cache reaches, so the rectangle is finite.
//!
//! - **No layout, no picture.** While the last layout failed the node keeps none, and is neither
//!   painted, hit nor published; the layout line then reads `decoration_rect=none`. A
//!   child the walk replaces with its stand-in reports zero geometry in the pass that fails,
//!   which the pipeline does not paint. A later pass that serves the poisoned child the geometry
//!   it last committed keeps the constraints that geometry was laid out under, so the decoration
//!   stays over the content the child paints. Over a rectangle that is not finite (a cross
//!   axis a parent hands on unbounded) the child is painted without its decoration.
//! - **Paint follows the child's visibility.** The geometry is the child's, and the pipeline
//!   paints no sliver whose geometry is not visible (`pipeline/owner/paint.rs`), so a child
//!   scrolled out of the viewport, an empty child and no child paint no decoration.
//! - **Hits and semantics are the child's.** The decoration takes no hit of its own, unlike
//!   `RenderDecoratedBox`'s, and reports no clip: a point on the decoration that misses the child
//!   misses the sliver.
//! - **The viewport clips it.** A box shadow that reaches past the viewport is cut by the scroll
//!   view's clip while the content overflows it; the scroll view's clip behaviour is the switch,
//!   and the object adds no clip of its own.
//!
//! [`BoxDecoration::paint`] keeps no state between paints, so a replaced decoration leaves
//! nothing behind: Flutter's `BoxPainter`, created per decoration and disposed when it changes,
//! and its `ImageConfiguration`, which resolves an image provider, have no counterpart, since a
//! `DecorationImage` holds a decoded image. The decoration's background is anti-aliased: the
//! switch `RenderDecoratedBox` keeps for `ColoredBox` has no sliver widget to set it.

use flui_foundation::geometry::Rect;
use flui_foundation::inspect::{DebugField, Fields, Inspect, Value};
use flui_painting::styling::{BoxDecoration, DecorationPaintOptions};
use flui_rendering::constraints::MovesAlong;
use flui_rendering::layout::{Hooks, Kept, LaidOutNode, Render, RenderConfig, Through};

use super::kept_place;
use super::max_paint_rect::MaxPaintRect;
use crate::decoration_paint::StoredDecoration;
use crate::decoration_position::DecorationPosition;

/// A sliver that paints a [`BoxDecoration`] over everything its sliver child can paint: see the
/// module documentation.
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderDecoratedSliver {
    #[affects(paint)]
    decoration: StoredDecoration,
    #[affects(paint)]
    position: DecorationPosition,
}

const _: () = assert!(std::mem::size_of::<RenderDecoratedSliver>() <= 32);

impl RenderDecoratedSliver {
    /// A sliver that paints `decoration` behind its child.
    #[must_use]
    pub fn new(decoration: BoxDecoration) -> Self {
        Self {
            decoration: StoredDecoration::from(decoration),
            position: DecorationPosition::Background,
        }
    }

    /// Paints the decoration at `position` relative to the child.
    #[must_use]
    pub const fn with_position(mut self, position: DecorationPosition) -> Self {
        self.position = position;
        self
    }
}

impl Inspect for RenderDecoratedSliver {
    fn kind(&self) -> &'static str {
        "RenderDecoratedSliver"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        let dec = self.decoration.to_cow();
        #[expect(
            deprecated,
            reason = "BoxDecoration is a composite with no typed value"
        )]
        out.value("decoration", Value::Debug(DebugField::new(&*dec)));
        out.field("position", &self.position)
            .default(&DecorationPosition::Background);
    }
}

/// The rectangle the decoration covers, in the sliver's paint coordinates; `None` before a layout
/// and where the rectangle is not finite.
fn decorated(laid_out_node: &LaidOutNode<'_, RenderDecoratedSliver>) -> Option<Rect> {
    let laid = laid_out_node.laid()?;
    Some(MaxPaintRect::of(&laid.constraints, &laid.geometry).rect()).filter(Rect::is_finite)
}

impl Render for RenderDecoratedSliver {
    type Children = Through<Kept>;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .paint(|laid_out_node, ctx| {
            let node = laid_out_node.node;
            if node.position == DecorationPosition::Foreground {
                ctx.paint_child();
            }
            if let Some(rect) = decorated(laid_out_node) {
                let options = DecorationPaintOptions::default();
                node.decoration.paint(ctx, None, rect, options);
            }
            if node.position == DecorationPosition::Background {
                ctx.paint_child();
            }
        })
        // It stays with what its child pins at the edge, which no move of the content shows.
        .moves_along(|_, constraints, child| {
            if child.pinned_extent > 0.0 {
                let gone = child.scroll_extent - child.pinned_extent;
                let stays = constraints.edge_distance + gone.max(0.0);
                kept_place::moves_outside(constraints, stays, f64::INFINITY)
            } else {
                MovesAlong::FREELY
            }
        })
        .inspect(|laid_out_node, out| {
            out.field("decoration_rect", &decorated(laid_out_node));
        });
}
