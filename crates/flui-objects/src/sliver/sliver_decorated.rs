//! `RenderDecoratedSliver`: a sliver that passes layout through to its one sliver child and
//! paints a [`BoxDecoration`] behind it or in front of it, over the sliver's maximum paint
//! rectangle.
//!
//! # The decoration covers the whole sliver, not the visible slice
//!
//! The layout lays the child out under the sliver's own constraints, reports the child's
//! geometry as its own, and keeps the rectangle the decoration covers: [`MaxPaintRect`] of those
//! constraints and that geometry. The rectangle starts at minus the scroll offset and runs the
//! geometry's maximum paint extent, so the decoration scrolls with the content, covers items a
//! lazy child has not built, and draws its rounded corners, its border and its gradient's ends
//! at the sliver's real start and end, in every axis direction (flutter/flutter#107498). A child
//! that pins part of itself keeps that part inside the rectangle, so a decoration around a pinned
//! header follows the header, overscrolled or reversed (flutter/flutter#179801). A child of
//! endless content is covered as far as the cache reaches, so the rectangle is finite.
//!
//! - **One writer, on every exit.** A layout empties the rectangle before it lays the child out.
//!   An error the walk hands back from the child returns before the rectangle is written, and
//!   the node keeps needing layout, so no paint runs until a layout writes it again: the paint
//!   half of this rule rests on the pipeline, which paints no node that still needs layout
//!   (`FramePass::run_paint` refuses while layout work is queued), and what the emptied
//!   rectangle changes until then is the layout line, which reads `decoration_rect=none`. A
//!   child the walk replaces with its stand-in reports zero geometry in the pass that fails,
//!   which the pipeline does not paint. A later pass that serves the poisoned child the geometry
//!   it last committed places the rectangle by the constraints that geometry was computed under
//!   (`ComputedUnder`, `max_paint_rect.rs`), so it covers what the child paints, at whatever
//!   scroll offset the pass runs; a child that is laid out again, its own descendant still
//!   failing, is placed where it lays out, at a new width too. A rectangle that is not finite (a
//!   cross axis a parent hands on unbounded) is not kept: the child is painted without its
//!   decoration.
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

use flui_foundation::Single;
use flui_foundation::geometry::Rect;
use flui_foundation::inspect::{Fields, Inspect, Untyped, Value};
use flui_painting::styling::{BoxDecoration, DecorationPaintOptions};
use flui_rendering::{
    RenderResult, RenderUpdateImpact,
    constraints::SliverGeometry,
    context::{PaintContext, SliverHitTestContext, SliverLayoutContext},
    parent_data::SliverPhysicalParentData,
    traits::RenderSliver,
};

use super::max_paint_rect::{ComputedUnder, MaxPaintRect};
use super::pass_through;
use crate::decoration_position::DecorationPosition;

/// A sliver that paints a [`BoxDecoration`] over everything its sliver child can paint: see the
/// module documentation.
#[derive(Debug, Clone)]
pub struct RenderDecoratedSliver {
    decoration: BoxDecoration,
    position: DecorationPosition,
    /// The rectangle the decoration covers, in the sliver's paint coordinates. Written by
    /// `perform_layout` alone; `None` until a layout succeeds and while the rectangle is not
    /// finite.
    rect: Option<Rect>,
    /// The constraints of the layout that computed the geometry the rectangle is placed over.
    computed: ComputedUnder,
}

impl RenderDecoratedSliver {
    /// A sliver that paints `decoration` behind its child.
    #[must_use]
    pub fn new(decoration: BoxDecoration) -> Self {
        Self {
            decoration,
            position: DecorationPosition::Background,
            rect: None,
            computed: ComputedUnder::default(),
        }
    }

    /// Paints the decoration at `position` relative to the child.
    #[must_use]
    pub fn with_position(mut self, position: DecorationPosition) -> Self {
        self.position = position;
        self
    }

    /// Replaces the decoration. The rectangle it covers is the layout's, so a change repaints.
    pub fn set_decoration(&mut self, decoration: BoxDecoration) -> RenderUpdateImpact {
        if self.decoration == decoration {
            return RenderUpdateImpact::NONE;
        }
        self.decoration = decoration;
        RenderUpdateImpact::PAINT
    }

    /// Sets where the decoration paints relative to the child; a change repaints.
    pub fn set_position(&mut self, position: DecorationPosition) -> RenderUpdateImpact {
        if self.position == position {
            return RenderUpdateImpact::NONE;
        }
        self.position = position;
        RenderUpdateImpact::PAINT
    }

    /// Paints the decoration over the rectangle the last layout kept, if it kept one.
    fn paint_decoration(&self, ctx: &mut PaintContext<'_, Single>) {
        if let Some(rect) = self.rect {
            self.decoration
                .paint(ctx.canvas(), rect, DecorationPaintOptions::default());
        }
    }
}

impl Inspect for RenderDecoratedSliver {
    fn kind(&self) -> &'static str {
        "RenderDecoratedSliver"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        #[expect(
            deprecated,
            reason = "BoxDecoration is a composite with no typed value"
        )]
        out.value("decoration", Value::Debug(Untyped::new(&self.decoration)));
        out.field("position", &self.position)
            .default(&DecorationPosition::Background);
    }
}

impl RenderSliver for RenderDecoratedSliver {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    fn inspect_layout(&self, out: &mut Fields<'_>) {
        out.field("decoration_rect", &self.rect);
    }

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, SliverPhysicalParentData>,
    ) -> RenderResult<SliverGeometry> {
        self.rect = None;
        let constraints = *ctx.constraints();
        let geometry = pass_through::lay_out_child(ctx, constraints)?;
        let computed_under =
            self.computed
                .constraints(constraints, geometry, ctx.descendant_layout_degraded());
        let rect = MaxPaintRect::of(&computed_under, &geometry).rect();
        self.rect = rect.is_finite().then_some(rect);
        Ok(geometry)
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        match self.position {
            DecorationPosition::Background => {
                self.paint_decoration(ctx);
                ctx.paint_child();
            }
            DecorationPosition::Foreground => {
                ctx.paint_child();
                self.paint_decoration(ctx);
            }
        }
    }

    fn hit_test(
        &self,
        ctx: &mut SliverHitTestContext<'_, Single, SliverPhysicalParentData>,
    ) -> bool {
        pass_through::hit_test_child(ctx)
    }
}
