//! How much of a node a pointer reaches once every viewport above has scrolled it into view.

use flui_foundation::Single;
use flui_foundation::geometry::{Matrix4, Rect, Size};
use flui_objects::{
    RenderColoredBox, RenderConstrainedBox, RenderSliverCrossAxisGroup, RenderSliverMainAxisGroup,
    RenderSliverPadding, RenderSliverPinnedPersistentHeader, RenderSliverToBoxAdapter,
    RenderTransform, RenderViewport,
};
use flui_rendering::BoxProtocol;
use flui_rendering::constraints::{AxisDirection, BoxConstraints, SliverGeometry};
use flui_rendering::context::SliverLayoutContext;
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::SliverPhysicalParentData;
use flui_rendering::testing::{Probe, TreeNode, box_node, sliver_node};
use flui_rendering::traits::{PinnedBefore, RenderObject, RenderSliver};
use flui_rendering::view::ScrollPosition;

use crate::kept_semantics::page;
use crate::semantics_assembly::SemanticsContainer;

/// The first `width` × `height` pixels of a box, as its paint cuts its children.
fn cut(width: f64, height: f64, child: TreeNode) -> TreeNode {
    let container = SemanticsContainer {
        paint_clip: Some(Rect::from_ltrb(0.0, 0.0, width, height)),
        ..SemanticsContainer::default().with_side(200.0)
    };
    box_node(container).child(child)
}

/// A viewport `side` px on each side that scrolls down, and cuts at its edges.
fn list(side: f64, child: TreeNode) -> TreeNode {
    let bounds = Rect::from_ltrb(0.0, 0.0, side, side);
    let container = SemanticsContainer {
        paint_clip: Some(bounds),
        scroll_cache: Some(bounds),
        ..SemanticsContainer::default().with_side(side)
    };
    box_node(container).child(child)
}

fn at(x: f64, y: f64, child: TreeNode) -> TreeNode {
    box_node(Mounted::new(RenderTransform::new(Matrix4::translation(
        x, y, 0.0,
    ))))
    .child(child)
}

/// The axis a viewport scrolls turns with it: a quarter turn makes a list that scrolls down cut at
/// what is the window's top and bottom.
#[test]
fn a_viewport_cuts_across_the_axis_it_scrolls_as_it_is_turned() {
    let target = || box_node(SemanticsContainer::default().with_side(40.0)).label("target");
    let turned =
        Matrix4::translation(200.0, 0.0, 0.0) * Matrix4::rotation_z(std::f64::consts::FRAC_PI_2);
    let cases = [
        ("in the open", at(10.0, 10.0, target()), (40.0, 40.0)),
        ("cut", cut(30.0, 20.0, target()), (30.0, 20.0)),
        (
            "past a list's end",
            list(50.0, at(30.0, 45.0, target())),
            (20.0, 40.0),
        ),
        ("longer than its list", list(25.0, target()), (25.0, 25.0)),
        (
            "past the end of a turned list",
            box_node(Mounted::new(RenderTransform::new(turned)))
                .child(list(50.0, at(30.0, 45.0, target()))),
            (40.0, 20.0),
        ),
        (
            "in a list that is cut",
            cut(200.0, 20.0, list(50.0, target())),
            (40.0, 20.0),
        ),
        (
            "cut in a list",
            list(50.0, at(0.0, 45.0, cut(200.0, 20.0, target()))),
            (40.0, 20.0),
        ),
        (
            "at the window's bottom",
            at(0.0, 185.0, target()),
            (40.0, 15.0),
        ),
    ];
    for (name, tree, (width, height)) in cases {
        let run = page([tree]);
        let owner = run.owner();
        let id = run.id("target");
        let to_window =
            (owner.transform_to(id, run.id("root"))).unwrap_or_else(|| panic!("{name}: laid out"));
        let rect = to_window.transform_rect(&Rect::from_ltrb(0.0, 0.0, 40.0, 40.0));
        let shown = owner.revealed_size(id, rect).expect("it is presented");
        let wanted = Size::new(width, height);
        assert!(
            (shown.width - width).abs() < 1e-9 && (shown.height - height).abs() < 1e-9,
            "{name}: {shown:?}, not {wanted:?}"
        );
    }
}

/// A viewport of 100 × 100 px that scrolls `slivers` down.
fn scroll_view(slivers: impl IntoIterator<Item = TreeNode>) -> TreeNode {
    let viewport = box_node(RenderViewport::<ScrollPosition>::with_offset(
        AxisDirection::TopToBottom,
        AxisDirection::LeftToRight,
        ScrollPosition::fixed(0.0),
    ));
    let side = BoxConstraints::tight(Size::new(100.0, 100.0));
    box_node(Mounted::new(RenderConstrainedBox::new(side)))
        .child(slivers.into_iter().fold(viewport, TreeNode::child))
}

/// A header that shrinks by 20 px to `extent` px and stays.
fn pinned(extent: f64) -> TreeNode {
    sliver_node(RenderSliverPinnedPersistentHeader::new(
        extent,
        extent + 20.0,
    ))
    .child(box_node(RenderColoredBox::red(100.0, extent + 20.0)))
}

/// A sliver of an application: as long as its child, of which it covers this many logical pixels while it
/// shows.
#[derive(Debug)]
struct Veiled(f64);

impl flui_foundation::inspect::Inspect for Veiled {
    fn kind(&self) -> &'static str {
        "Veiled"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderSliver for Veiled {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, SliverPhysicalParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        ctx.layout_child(0, constraints)
    }

    fn pinned_before_child(&self, _: usize, _: Option<&SliverPhysicalParentData>) -> PinnedBefore {
        PinnedBefore::Extent(self.0)
    }
}

fn row(content: TreeNode) -> TreeNode {
    sliver_node(RenderSliverToBoxAdapter::new()).child(content)
}

fn group(slivers: impl IntoIterator<Item = TreeNode>) -> TreeNode {
    let group = sliver_node(RenderSliverMainAxisGroup::new());
    slivers.into_iter().fold(group, TreeNode::child)
}

/// A viewport shows a target in what the headers pinned before it leave free. A header after the
/// target covers none of it, and one in a group leaves with the group.
#[test]
fn a_viewport_shows_a_target_beside_the_headers_pinned_before_it() {
    let target = || box_node(RenderColoredBox::red(100.0, 48.0)).label("target");
    let half = Matrix4::scaling(0.5, 0.5, 1.0);
    let cases = [
        ("no header", scroll_view([row(target())]), 48.0),
        (
            "after a header",
            scroll_view([pinned(60.0), row(target())]),
            40.0,
        ),
        (
            "before a header",
            scroll_view([row(target()), pinned(60.0)]),
            48.0,
        ),
        (
            "in a group, after its header",
            scroll_view([group([pinned(60.0), row(target())])]),
            40.0,
        ),
        (
            "after a group with a header",
            scroll_view([group([pinned(60.0)]), row(target())]),
            48.0,
        ),
        (
            "after two headers, one in its group",
            scroll_view([pinned(30.0), group([pinned(25.0), row(target())])]),
            45.0,
        ),
        (
            "after a group of tracks with a header",
            scroll_view([
                sliver_node(RenderSliverCrossAxisGroup::new()).child(pinned(60.0)),
                row(target()),
            ]),
            48.0,
        ),
        (
            "after a header in a padding",
            scroll_view([
                sliver_node(RenderSliverPadding::all(5.0)).child(pinned(60.0)),
                row(target()),
            ]),
            40.0,
        ),
        (
            "in a sliver of an application that covers it",
            scroll_view([sliver_node(Veiled(60.0)).child(row(target()))]),
            40.0,
        ),
        (
            "in a scroll view of its own under the header",
            scroll_view([pinned(60.0), row(scroll_view([row(target())]))]),
            40.0,
        ),
        (
            "at half the scale",
            box_node(Mounted::new(RenderTransform::new(half)))
                .child(scroll_view([pinned(60.0), row(target())])),
            20.0,
        ),
    ];
    for (name, tree, height) in cases {
        let run = page([tree]);
        let owner = run.owner();
        let id = run.id("target");
        let to_window =
            (owner.transform_to(id, run.id("root"))).unwrap_or_else(|| panic!("{name}: laid out"));
        let rect = to_window.transform_rect(&Rect::from_ltrb(0.0, 0.0, 100.0, 48.0));
        let shown = owner.revealed_size(id, rect).expect("it is presented");
        assert!(
            (shown.height - height).abs() < 1e-9,
            "{name}: {shown:?}, not {height} px high"
        );
    }
}

/// What has no finite place, or stands in a subtree of no window, has no size to judge.
#[test]
fn a_rect_or_a_node_without_a_place_has_no_revealed_size() {
    let mut run = page([box_node(RenderColoredBox::red(40.0, 40.0)).label("target")]);
    let id = run.id("target");
    let whole = Rect::from_ltrb(0.0, 0.0, 40.0, 40.0);
    assert_eq!(
        run.owner().revealed_size(id, whole),
        Some(Size::new(40.0, 40.0))
    );
    for edge in [f64::NAN, f64::INFINITY] {
        let rect = Rect::from_ltrb(0.0, 0.0, edge, 40.0);
        assert_eq!(run.owner().revealed_size(id, rect), None, "{edge}");
    }
    let detached = run
        .owner_mut()
        .insert(Box::new(RenderColoredBox::red(40.0, 40.0)) as Box<dyn RenderObject<BoxProtocol>>);
    assert_eq!(run.owner().revealed_size(detached, whole), None);
}

/// What a sliver of an application answers is held to what a covered length can be.
#[test]
fn an_answer_that_is_no_length_covers_nothing() {
    for (answer, covered) in [
        (60.0, 60.0),
        (-60.0, 0.0),
        (f64::NAN, 0.0),
        (f64::INFINITY, 0.0),
    ] {
        let row = row(box_node(RenderColoredBox::red(100.0, 48.0))).label("row");
        let run = page([scroll_view([sliver_node(Veiled(answer)).child(row)])]);
        assert_eq!(
            run.owner().pinned_before(run.id("row")),
            covered,
            "{answer}"
        );
    }
}
