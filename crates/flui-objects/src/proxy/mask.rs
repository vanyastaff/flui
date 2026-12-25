//! [`RenderMask`]: shows its content through the alpha of a second child.

use flui_foundation::Variable;
use flui_foundation::geometry::{Offset, Point, Rect, Size};
use flui_painting::paint::{BlendMode, Clip};
use flui_rendering::{
    RenderResult,
    constraints::BoxConstraints,
    context::{BoxHitTestContext, BoxLayoutContext, PaintContext},
    parent_data::BoxParentData,
    traits::{PaintOpacity, RenderBox},
};

/// The child that is shown.
const CONTENT: usize = 0;
/// The child whose alpha shows it.
const MASK: usize = 1;

/// The clip of both children.
fn shown_box(size: Size) -> Rect<f64> {
    Rect::from_origin_size(Point::ZERO, size)
}

/// A render object of two children, the content and then its mask: each pixel of the content is
/// multiplied by the alpha the mask has there. The mask's colours are not read.
///
/// The object is the content's in layout, baselines and hit testing. The mask is laid out tight at
/// the content's size; it is painted, and neither hit nor published to assistive technology. Both
/// are clipped to that box, so a mask that draws nothing, or is not there, hides the content whole.
/// A pixel that is hidden is still hit (ADR-0447 §4).
///
/// ```
/// use flui_objects::{RenderColoredBox, RenderMask};
/// use flui_rendering::testing::{Probe, RenderReads, RenderTester, box_node};
///
/// let run = RenderTester::mount(
///     box_node(RenderMask::new())
///         .child(box_node(RenderColoredBox::red(40.0, 30.0)))
///         .child(box_node(RenderColoredBox::blue(10.0, 10.0)).label("mask")),
/// )
/// .run_frame();
/// let mask = run.geometry::<RenderColoredBox>(run.id("mask")).expect("one mask");
/// assert_eq!(mask.size.map(|size| size.width), Some(40.0));
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct RenderMask {
    has_content: bool,
}

impl RenderMask {
    /// A mask of its first child by the alpha of its second.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl flui_foundation::inspect::Inspect for RenderMask {
    fn kind(&self) -> &'static str {
        "RenderMask"
    }

    fn inspect(&self, _out: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for RenderMask {
    type Arity = Variable;
    type ParentData = BoxParentData;

    /// `hit_test` misses outside the size before it asks the content.
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> RenderResult<Size> {
        self.has_content = ctx.child_count() > CONTENT;
        let constraints = *ctx.constraints();
        if !self.has_content {
            return Ok(constraints.smallest());
        }
        let size = ctx.layout_child(CONTENT, constraints)?;
        ctx.position_child(CONTENT, Offset::ZERO);
        if ctx.child_count() > MASK {
            ctx.layout_child(MASK, BoxConstraints::tight(size))?;
            ctx.position_child(MASK, Offset::ZERO);
        }
        Ok(size)
    }

    // The content is the first child, the one these ask.
    flui_rendering::forward_single_child_box_queries!();

    /// The clip bounds the inner group, which reaches every pixel its clips allow; its hard edge
    /// leaves no pixel of the box half covered twice.
    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        if !self.has_content {
            return;
        }
        ctx.with_clip_rect(shown_box(ctx.size()), Clip::HardEdge, |ctx| {
            ctx.with_opacity(PaintOpacity::new(1.0).isolated(), |ctx| {
                ctx.paint_child(CONTENT);
                let through = PaintOpacity::new(1.0).with_blend(BlendMode::DstIn);
                ctx.with_opacity(through, |ctx| ctx.paint_child(MASK));
            });
        });
    }

    /// The box both children are cut to, so what the content paints past it is not reported as shown.
    fn describe_approximate_paint_clip(&self, _child_slot: usize, size: Size) -> Option<Rect<f64>> {
        self.has_content.then(|| shown_box(size))
    }

    fn visits_child_for_semantics(&self, child_slot: usize, _size: Size) -> bool {
        child_slot == CONTENT
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Variable, BoxParentData>) -> bool {
        self.has_content && ctx.is_within_own_size() && ctx.hit_test_child_at_layout_offset(CONTENT)
    }
}
