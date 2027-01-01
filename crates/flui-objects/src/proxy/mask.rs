//! [`RenderMask`]: shows its content through the alpha of a second child.

use flui_foundation::geometry::{Offset, Point, Rect, Size};
use flui_foundation::inspect::Inspect;
use flui_painting::paint::{BlendMode, Clip};
use flui_rendering::RenderResult;
use flui_rendering::layout::{
    BoxLayout, Hooks, KidsOf, LayoutContext, Line, Many, Render, RenderConfig, Room,
};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::traits::{PaintClip, PaintOpacity};

/// The child that is shown.
const CONTENT: usize = 0;
/// The child whose alpha shows it.
const MASK: usize = 1;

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
/// use flui_rendering::layout::Mounted;
/// use flui_rendering::testing::{Probe, RenderReads, RenderTester, box_node};
///
/// let run = RenderTester::mount(
///     box_node(Mounted::new(RenderMask))
///         .child(box_node(RenderColoredBox::red(40.0, 30.0)))
///         .child(box_node(RenderColoredBox::blue(10.0, 10.0)).label("mask")),
/// )
/// .run_frame();
/// let mask = run.geometry::<RenderColoredBox>(run.id("mask")).expect("one mask");
/// assert_eq!(mask.size.map(|size| size.width), Some(40.0));
/// ```
#[derive(Debug, Clone, Copy, RenderConfig, Inspect)]
pub struct RenderMask;

impl Render for RenderMask {
    type Children = Many<BoxProtocol>;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        // The clip bounds the inner group, which reaches every pixel its clips allow; its hard edge
        // leaves no pixel of the box half covered twice.
        .clip_in_paint(|shown| {
            let shown = Rect::from_origin_size(Point::ZERO, shown.size);
            Some(PaintClip::Rect {
                rect: shown,
                behavior: Clip::HardEdge,
            })
        })
        .paint(|_, ctx| {
            if ctx.child_count() == 0 {
                return;
            }
            ctx.with_opacity(PaintOpacity::new(1.0).isolated(), |ctx| {
                ctx.paint_child(CONTENT);
                let through = PaintOpacity::new(1.0).with_blend(BlendMode::DstIn);
                ctx.with_opacity(through, |ctx| ctx.paint_child(MASK));
            });
        })
        .line(|_, _| Line::Of(CONTENT))
        .only_drawn(|_, slot| slot == MASK);
}

impl BoxLayout for RenderMask {
    fn layout(
        &self,
        room: Room,
        mut children: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let Some(content) = children.next() else {
            return Ok(room.clamp(Size::ZERO));
        };
        let content = content.layout(room)?;
        let size = content.size();
        content.place(Offset::ZERO);
        if let Some(mask) = children.next() {
            mask.overlay(Room::tight(size), |_| Offset::ZERO)?;
        }
        Ok(size)
    }
}
