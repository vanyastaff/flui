//! A change below a part of a scrolling list that was laid out twice in one layout reaches the parent
//! that used the first answer, though the size stays in the room the part was given last (ADR-0643).

use flui_foundation::geometry::{Offset, Size};
use flui_foundation::{Leaf, RenderId, Single};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::{BoxConstraints, SliverConstraints, SliverGeometry};
use flui_rendering::context::{BoxLayoutContext, SliverLayoutContext};
use flui_rendering::parent_data::{BoxParentData, SliverPhysicalParentData};
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::testing::{
    SceneHost, TreeNode, box_node, sliver_node, tree, update_render_object,
};
use flui_rendering::traits::{RenderBox, RenderSliver};

use crate::common::vertical_constraints;

/// The room every child here is asked in first, and alone where it is asked once.
const WIDE: f64 = 90.0;
/// The room a child asked twice is left in: less than the leaf takes before or after its change.
const NARROW: f64 = 10.0;

/// How often a parent lays its child out. It takes its own measure from the first answer.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Asks {
    Once,
    Twice,
}

impl Asks {
    fn rooms(self) -> &'static [f64] {
        match self {
            Self::Once => &[WIDE],
            Self::Twice => &[WIDE, NARROW],
        }
    }
}

fn across(width: f64) -> SliverConstraints {
    let mut given = vertical_constraints(0.0);
    given.cross_axis_extent = width;
    given
}

/// A box as tall as the sliver in it is long.
#[derive(Debug)]
struct Window(Asks);

/// A sliver as long as the box in it is tall.
#[derive(Debug)]
struct Strip(Asks);

/// A sliver as long as the sliver in it.
#[derive(Debug)]
struct Group(Asks);

/// A box of its own height, as far as its room goes.
#[derive(Debug)]
struct Leafy(f64);

macro_rules! inspected {
    ($($name:ident),*) => {$(
        impl flui_foundation::inspect::Inspect for $name {
            fn kind(&self) -> &'static str {
                stringify!($name)
            }

            fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
        }
    )*};
}

inspected!(Window, Strip, Group, Leafy);

impl RenderBox for Leafy {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constraints().constrain(Size::new(5.0, self.0)))
    }
}

impl RenderBox for Window {
    type Arity = Single;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let mut first = None;
        for &room in self.0.rooms() {
            let answer = ctx.layout_sliver_child(0, across(room))?.scroll_extent;
            first.get_or_insert(answer);
        }
        ctx.position_child(0, Offset::ZERO);
        Ok(Size::new(60.0, first.unwrap_or_default()))
    }
}

impl RenderSliver for Strip {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, Self::ParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let across = ctx.constraints().cross_axis_extent;
        let mut first = None;
        for &room in self.0.rooms() {
            let room = room.min(across);
            let answer = ctx.layout_box_child(0, BoxConstraints::loose(Size::new(room, room)))?;
            first.get_or_insert(answer.height);
        }
        ctx.position_child(0, Offset::ZERO);
        let long = first.unwrap_or_default();
        Ok(SliverGeometry::new(long, long, 0.0))
    }
}

impl RenderSliver for Group {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, Self::ParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let mut first = None;
        for &room in self.0.rooms() {
            let answer = ctx.layout_child(0, across(room))?;
            first.get_or_insert(answer);
        }
        ctx.position_child(0, Offset::ZERO);
        let long = first.map_or(0.0, |answer| answer.scroll_extent);
        Ok(SliverGeometry::new(long, long, 0.0))
    }
}

/// How tall the window over `list` is before and after the leaf of 20 in it becomes one of 30.
fn heights(window: Asks, list: impl FnOnce(TreeNode) -> TreeNode) -> (f64, f64) {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let leaf = box_node(Leafy(20.0)).label("leaf");
    let (root, ids) = tree::mount(&mut owner, box_node(Window(window)).child(list(leaf)));
    owner.set_root_constraints(Some(BoxConstraints::loose(Size::new(200.0, 200.0))));
    owner.set_root_id(Some(root));
    let mut scene = SceneHost::new();
    let before = laid_out(&mut owner, &mut scene, root);
    let leaf = ids.get("leaf").expect("it is mounted");
    update_render_object::<Leafy>(&mut owner, leaf, |leaf| {
        leaf.0 = 30.0;
        RenderUpdateImpact::LAYOUT
    });
    (before, laid_out(&mut owner, &mut scene, root))
}

fn laid_out(owner: &mut PipelineOwner, scene: &mut SceneHost, root: RenderId) -> f64 {
    let _ = scene.run_frame(owner).expect("a frame");
    let node = owner.render_tree().get(root).expect("live");
    node.geometry_box().expect("laid out").height
}

#[test]
fn a_change_in_a_sliver_sized_twice_reaches_the_parent() {
    use Asks::{Once, Twice};
    let strip = |asks| move |leaf| sliver_node(Strip(asks)).child(leaf);
    let group = |leaf| sliver_node(Group(Twice)).child(sliver_node(Strip(Once)).child(leaf));
    let grown = (20.0, 30.0);
    assert_eq!(heights(Once, strip(Once)), grown, "each asked once");
    assert_eq!(heights(Twice, strip(Once)), grown, "a sliver in a box");
    assert_eq!(heights(Once, strip(Twice)), grown, "a box in a sliver");
    assert_eq!(heights(Once, group), grown, "a sliver in a sliver");
}
