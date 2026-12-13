//! What a layout context reports of a child's size: nothing until this pass lays the child out,
//! then the size its layout returned.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::Variable;
use flui_foundation::geometry::Size;
use flui_rendering::{
    constraints::BoxConstraints, context::BoxLayoutContext, parent_data::BoxParentData,
    pipeline::PipelineOwner, traits::RenderBox,
};

use crate::common::BoxedRenderObject;

/// What [`Host`] saw of each child: before and after laying it out.
type Seen = Vec<(Option<Size>, Option<Size>)>;

#[derive(Debug)]
struct Host {
    seen: Rc<RefCell<Seen>>,
}

impl flui_foundation::inspect::Inspect for Host {
    fn kind(&self) -> &'static str {
        "Host"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Host {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let mut seen = Seen::new();
        // One past the last child: an index out of range reports no size either way.
        for index in 0..=ctx.child_count() {
            let before = ctx.child_geometry(index).copied();
            let side = 10.0 * (1.0 + f64::from(u8::try_from(index).expect("BUG: a test index")));
            let _ = ctx.layout_child(index, BoxConstraints::tight(Size::new(side, side)));
            seen.push((before, ctx.child_geometry(index).copied()));
        }
        *self.seen.borrow_mut() = seen;
        Ok(ctx.constraints().biggest())
    }
}

#[derive(Debug)]
struct Leaf;

impl flui_foundation::inspect::Inspect for Leaf {
    fn kind(&self) -> &'static str {
        "Leaf"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Leaf {
    type Arity = flui_foundation::Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, flui_foundation::Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constraints().biggest())
    }
}

/// Each pass starts with no size for any child, the first pass and a relayout alike.
#[test]
fn a_child_has_a_size_once_this_pass_lays_it_out() {
    let seen = Rc::new(RefCell::new(Seen::new()));
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let host = owner.insert(Box::new(Host {
        seen: Rc::clone(&seen),
    }) as BoxedRenderObject);
    for _ in 0..2 {
        owner
            .insert_child_render_object(host, Box::new(Leaf) as BoxedRenderObject)
            .expect("box child");
    }
    let mut owner = crate::common::laid_out_tight_300x100(owner, host);
    let expected = [
        (None, Some(Size::new(10.0, 10.0))),
        (None, Some(Size::new(20.0, 20.0))),
        (None, None),
    ];
    assert_eq!(*seen.borrow(), expected, "the first pass");

    owner.mark_needs_layout(host);
    owner
        .layout_pass()
        .run_layout()
        .expect("the relayout succeeds");
    assert_eq!(*seen.borrow(), expected, "a relayout");
}

type SeenSliver = Vec<(Option<f64>, Option<f64>)>;

#[derive(Debug)]
struct SliverHost {
    seen: Rc<RefCell<SeenSliver>>,
}

impl flui_foundation::inspect::Inspect for SliverHost {
    fn kind(&self) -> &'static str {
        "SliverHost"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderSliver for SliverHost {
    type Arity = Variable;
    type ParentData = flui_rendering::parent_data::SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::SliverLayoutContext<'_, Variable, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_rendering::constraints::SliverGeometry> {
        let mut seen = SeenSliver::new();
        for index in 0..=ctx.child_count() {
            let before = ctx.child_geometry(index).map(|g| g.scroll_extent);
            let mut cc = *ctx.constraints();
            cc.remaining_paint_extent =
                25.0 * (1.0 + f64::from(u8::try_from(index).expect("BUG: a test index")));
            let _ = ctx.layout_child(index, cc)?;
            let after = ctx.child_geometry(index).map(|g| g.scroll_extent);
            seen.push((before, after));
        }
        *self.seen.borrow_mut() = seen;
        Ok(flui_rendering::constraints::SliverGeometry::new(
            75.0, 75.0, 0.0,
        ))
    }
}

#[derive(Debug)]
struct SliverLeaf;

impl flui_foundation::inspect::Inspect for SliverLeaf {
    fn kind(&self) -> &'static str {
        "SliverLeaf"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderSliver for SliverLeaf {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::SliverLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_rendering::constraints::SliverGeometry> {
        let extent = ctx.constraints().remaining_paint_extent;
        Ok(flui_rendering::constraints::SliverGeometry::new(
            extent, extent, 0.0,
        ))
    }
}

#[derive(Debug)]
struct SliverViewportAdapter;

impl flui_foundation::inspect::Inspect for SliverViewportAdapter {
    fn kind(&self) -> &'static str {
        "SliverViewportAdapter"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for SliverViewportAdapter {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let size = ctx.constraints().biggest();
        let sc = flui_rendering::constraints::SliverConstraints {
            remaining_paint_extent: size.height,
            remaining_cache_extent: size.height,
            viewport_main_axis_extent: size.height,
            cross_axis_extent: size.width,
            ..flui_rendering::constraints::SliverConstraints::default()
        };
        let _ = ctx.layout_sliver_child(0, sc)?;
        Ok(size)
    }
}

/// Each sliver pass starts with `None` for every child's geometry in the
/// pipeline driver context, populates `Some(&geometry)` once `layout_child`
/// runs, and reports `None` out of range, on both the first pass and relayout.
#[test]
fn a_sliver_child_has_a_geometry_once_this_pass_lays_it_out() {
    type BoxedSliver =
        Box<dyn flui_rendering::traits::RenderObject<flui_rendering::protocol::SliverProtocol>>;

    let seen = Rc::new(RefCell::new(SeenSliver::new()));
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let root = owner.insert(Box::new(SliverViewportAdapter) as BoxedRenderObject);
    let host = owner
        .insert_sliver_child_render_object(
            root,
            Box::new(SliverHost {
                seen: Rc::clone(&seen),
            }) as BoxedSliver,
        )
        .expect("sliver host");
    for _ in 0..2 {
        owner
            .insert_sliver_child_render_object(host, Box::new(SliverLeaf) as BoxedSliver)
            .expect("sliver leaf");
    }
    let mut owner = crate::common::laid_out_tight_300x100(owner, root);
    let expected = [(None, Some(25.0)), (None, Some(50.0)), (None, None)];
    assert_eq!(*seen.borrow(), expected, "the first pass");

    owner.mark_needs_layout(host);
    owner.mark_needs_layout(root);
    owner
        .layout_pass()
        .run_layout()
        .expect("the relayout succeeds");
    assert_eq!(*seen.borrow(), expected, "a relayout");
}
