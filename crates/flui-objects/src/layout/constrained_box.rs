//! `RenderConstrainedBox`: limits of its own for one child.

use flui_foundation::geometry::{Axis, Offset, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_rendering::RenderResult;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::{
    BoxLayout, Hooks, KidsOf, LayoutContext, One, Render, RenderConfig, Room,
};
use flui_rendering::protocol::BoxProtocol;

/// A render object that holds its child to limits of its own, as far as the room allows them.
///
/// Without a child it is as small as the limits and the room let it be.
///
/// # Example
///
/// ```
/// use flui_objects::RenderConstrainedBox;
/// use flui_rendering::constraints::BoxConstraints;
///
/// // The child is at least 200 by 100 logical pixels.
/// let extra = BoxConstraints::new(200.0, f64::INFINITY, 100.0, f64::INFINITY);
/// let node = RenderConstrainedBox::new(extra);
/// assert_eq!(node.additional_constraints().min_width, 200.0);
/// assert_eq!(node.additional_constraints().min_height, 100.0);
/// ```
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderConstrainedBox {
    /// Ordered, 0 or more and rounded.
    #[affects(layout)]
    additional_constraints: BoxConstraints,
}

impl RenderConstrainedBox {
    /// The limits `additional_constraints`, normalized: a bound that is negative or not a number
    /// becomes 0, and an upper bound below its lower one becomes that one.
    #[must_use]
    pub fn new(additional_constraints: BoxConstraints) -> Self {
        Self {
            additional_constraints: additional_constraints.normalize().round_for_cache(),
        }
    }

    /// The limits, normalized.
    #[must_use]
    pub const fn additional_constraints(&self) -> BoxConstraints {
        self.additional_constraints
    }

    fn within(&self, room: Room) -> Room {
        let own = self.additional_constraints;
        room.within(Axis::Horizontal, own.min_width..=own.max_width)
            .within(Axis::Vertical, own.min_height..=own.max_height)
    }
}

impl Inspect for RenderConstrainedBox {
    fn kind(&self) -> &'static str {
        "RenderConstrainedBox"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        let unit = Unit::LogicalPx;
        // An unbounded bound is infinity (`expand()` makes the minimum itself infinite).
        let bounds = self.additional_constraints;
        out.field("additional_min_width", &bounds.min_width)
            .unit(unit);
        out.field("additional_min_height", &bounds.min_height)
            .unit(unit);
        out.field("additional_max_width", &bounds.max_width)
            .unit(unit);
        out.field("additional_max_height", &bounds.max_height)
            .unit(unit);
    }
}

impl Render for RenderConstrainedBox {
    type Children = One<BoxProtocol>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .same_room(|limits, shown, next| limits.within(shown) == limits.within(next));
}

impl BoxLayout for RenderConstrainedBox {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let own = self.within(room);
        let Some(child) = child else {
            return Ok(own.clamp(Size::ZERO));
        };
        let child = child.layout(own)?;
        // Laid out, the child keeps to the limits by itself. Asked about its content, it does not
        // know of them.
        let size = if own.is_content() {
            own.clamp(child.size())
        } else {
            child.size()
        };
        child.place(Offset::ZERO);
        Ok(size)
    }
}

#[cfg(test)]
mod normalize_tests {
    use super::*;
    use flui_rendering::layout::Mounted;
    use flui_rendering::parent_data::BoxParentData;
    use flui_rendering::traits::RenderBox;

    #[test]
    fn new_normalizes_inverted_negative_and_nan_bounds() {
        let bx = RenderConstrainedBox::new(BoxConstraints::new(120.0, 40.0, f64::NAN, -5.0));
        assert_eq!(
            bx.additional_constraints(),
            BoxConstraints::new(120.0, 120.0, 0.0, 0.0)
        );

        let bx = RenderConstrainedBox::new(BoxConstraints::new(-3.0, f64::NAN, 80.0, 20.0));
        assert_eq!(
            bx.additional_constraints(),
            BoxConstraints::new(0.0, 0.0, 80.0, 80.0)
        );
    }

    #[test]
    fn constraints_hold_skips_subtree_relayout_when_enforced_bounds_unchanged() {
        use flui_foundation::{Leaf, Single};
        use flui_rendering::context::{BoxLayoutContext, PaintContext};
        use flui_rendering::testing::{RenderReads, RenderTester, box_node};
        use std::cell::Cell;
        use std::rc::Rc;

        #[derive(Debug)]
        struct LooseParent(Rc<Cell<Size>>);

        impl flui_foundation::inspect::Inspect for LooseParent {
            fn kind(&self) -> &'static str {
                "LooseParent"
            }
            fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
        }

        impl RenderBox for LooseParent {
            type Arity = Single;
            type ParentData = BoxParentData;

            fn perform_layout(
                &mut self,
                ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
            ) -> flui_rendering::RenderResult<Size> {
                let target = self.0.get();
                let child_size = ctx.layout_child(0, BoxConstraints::loose(target))?;
                ctx.position_child(0, Offset::ZERO);
                Ok(ctx.constrain(child_size))
            }

            fn paint(&self, _: &mut PaintContext<'_, Single>) {}
        }

        #[derive(Debug)]
        struct CountingLeaf(Rc<Cell<u32>>);

        impl flui_foundation::inspect::Inspect for CountingLeaf {
            fn kind(&self) -> &'static str {
                "CountingLeaf"
            }
            fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
        }

        impl RenderBox for CountingLeaf {
            type Arity = Leaf;
            type ParentData = BoxParentData;

            fn perform_layout(
                &mut self,
                ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
            ) -> flui_rendering::RenderResult<Size> {
                self.0.set(self.0.get() + 1);
                Ok(ctx.constraints().biggest())
            }

            fn paint(&self, _: &mut PaintContext<'_, Leaf>) {}
        }

        let parent_size = Rc::new(Cell::new(Size::new(800.0, 600.0)));
        let layouts = Rc::new(Cell::new(0));
        let tree = box_node(LooseParent(Rc::clone(&parent_size))).child(
            box_node(Mounted::new(RenderConstrainedBox::new(
                BoxConstraints::tight(Size::new(200.0, 100.0)),
            )))
            .child(box_node(CountingLeaf(Rc::clone(&layouts)))),
        );

        let mut run = RenderTester::mount(tree)
            .with_size(Size::new(1200.0, 900.0))
            .run_frame();
        let root = run.only::<LooseParent>().expect("root").render;
        let boxed = run
            .only::<Mounted<RenderConstrainedBox>>()
            .expect("boxed")
            .render;
        assert_eq!(layouts.get(), 1);
        assert_eq!(
            run.geometry::<Mounted<RenderConstrainedBox>>(boxed)
                .expect("geom")
                .size,
            Some(Size::new(200.0, 100.0))
        );

        // Resizing loose parent constraints while keeping enforced tight(200, 100)
        // must skip relayout of the constrained subtree completely.
        parent_size.set(Size::new(1024.0, 768.0));
        run.owner_mut().mark_needs_layout(root);
        run = run.run_frame_again();
        assert_eq!(layouts.get(), 1);
        // The node still records the constraints it stands under now.
        assert_eq!(
            run.owner().render_tree().get(boxed).and_then(|node| node
                .as_box()?
                .state()
                .constraints()
                .copied()),
            Some(BoxConstraints::loose(Size::new(1024.0, 768.0)))
        );
        assert_eq!(
            run.geometry::<Mounted<RenderConstrainedBox>>(boxed)
                .expect("geom")
                .size,
            Some(Size::new(200.0, 100.0))
        );

        parent_size.set(Size::new(400.0, 300.0));
        run.owner_mut().mark_needs_layout(root);
        run = run.run_frame_again();
        assert_eq!(layouts.get(), 1);
        assert_eq!(
            run.geometry::<Mounted<RenderConstrainedBox>>(boxed)
                .expect("geom")
                .size,
            Some(Size::new(200.0, 100.0))
        );

        // Shrinking below the constrained width changes enforced bounds and must relayout.
        parent_size.set(Size::new(150.0, 100.0));
        run.owner_mut().mark_needs_layout(root);
        run = run.run_frame_again();
        assert_eq!(layouts.get(), 2);
        assert_eq!(
            run.geometry::<Mounted<RenderConstrainedBox>>(boxed)
                .expect("geom")
                .size,
            Some(Size::new(150.0, 100.0))
        );
    }
}
