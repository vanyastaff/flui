//! Flutter's numbers for viewports, beside [`flutter_corpus`](super::flutter_corpus)'s for boxes:
//! each case of `tests/fixtures/flutter-3.50.4/viewports.json` is a list of slivers in a viewport
//! 300 wide and 200 high, scrolled by `offset`, and `viewport_layout.json` holds what Flutter
//! 3.50.4 answers.
//!
//! The answers list, in the order the case does, a sliver and then what it holds:
//!
//! - a sliver has its place from the viewport's top left corner, then its scroll and paint extents,
//!   paint origin, layout extent, hit test extent and cache extent; the place of one that paints
//!   nothing is `0, 0`;
//! - a box has its place and size, and an item of a list or a grid its index before them. One that
//!   is not on the screen has no row: how much is laid out beyond it is each framework's own.
//!
//! A case that FLUI keeps apart from Flutter on purpose says why in `departs` (ADR-0027).

use std::num::NonZeroU32;
use std::rc::Rc;

use flui_foundation::geometry::{Axis, Offset, Rect, Size};
use flui_interaction::pointer::HitTestBehavior;
use flui_objects::{
    HeaderFrameRecord, ItemExtentDelegate, ItemExtentDimensions, RenderConstrainedBox,
    RenderListener, RenderPinnedHeaderSliver, RenderSliverConstrainedCrossAxis,
    RenderSliverCrossAxisGroup, RenderSliverFillRemaining, RenderSliverFillRemainingWithScrollable,
    RenderSliverFillViewport, RenderSliverFixedExtentList, RenderSliverGrid, RenderSliverList,
    RenderSliverMainAxisGroup, RenderSliverPadding, RenderSliverToBoxAdapter,
    RenderSliverVariedExtentList, RenderViewport,
};
use flui_rendering::constraints::{AxisDirection, BoxConstraints};
use flui_rendering::delegates::{
    SliverGridDelegateWithFixedCrossAxisCount, SliverGridDelegateWithMaxCrossAxisExtent,
};
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::{
    SliverCrossAxisAllocation, SliverCrossAxisParentData, SliverMultiBoxAdaptorParentData,
};
use flui_rendering::testing::{
    LayoutRun, ParentDataSeed, RenderTester, TreeNode, box_node, inspect, sliver_node,
};
use flui_rendering::view::ScrollPosition;
use serde_json::Value;

use super::flutter_corpus::{
    assert_names_each_case_once, assert_parts_only_where_it_says, cases, edges, maybe, number,
    slots, text,
};
use super::flutter_hit_corpus::{OtherLayouts, assert_hits_as_flutter_does, path_of};

/// The cases, as the generator reads them.
const CASES: &str = include_str!("../fixtures/flutter-3.50.4/viewports.json");

/// Where the generator writes Flutter's answers, below the crate's directory.
const ANSWERS: &str = "tests/fixtures/flutter-3.50.4/viewport_layout.json";

/// Where the generator writes what a grid of points hits, below the crate's directory.
const HITS: &str = "tests/fixtures/flutter-3.50.4/viewport_hits.json";

/// The fewest cases the corpus holds, a floor on the count.
const FEWEST: usize = 38;

/// The size of every case's viewport.
const SCREEN: Size = Size::new(300.0, 200.0);

/// The extents a varied list is given.
#[derive(Debug)]
struct Extents(Vec<f64>);

impl ItemExtentDelegate for Extents {
    fn extent(&self, index: usize, _: &ItemExtentDimensions) -> f64 {
        self.0[index]
    }

    fn should_relayout(&self, _: &dyn ItemExtentDelegate) -> bool {
        true
    }
}

/// A box `extent` long on `axis`, or as long as it is let, and as wide as it is let, that takes every
/// point in it.
fn extent_box(extent: Option<f64>, axis: Axis) -> TreeNode {
    let sized = RenderConstrainedBox::new(match axis {
        Axis::Horizontal => BoxConstraints::tight_for(extent, None),
        Axis::Vertical => BoxConstraints::tight_for(None, extent),
    });
    box_node(Mounted::new(RenderListener::new(HitTestBehavior::Opaque)))
        .child(box_node(Mounted::new(sized)))
}

/// The box a sliver of one box holds.
fn only_box(node: &Value, axis: Axis) -> TreeNode {
    extent_box(Some(number(node, "extent")), axis)
}

/// The whole number `field` of `node`.
fn count(node: &Value, field: &str) -> usize {
    node[field]
        .as_u64()
        .and_then(|count| usize::try_from(count).ok())
        .unwrap_or_else(|| panic!("{field} is a count in {node}"))
}

/// `sliver` with an item for each of `extents`.
fn with_items(
    sliver: TreeNode,
    axis: Axis,
    extents: impl IntoIterator<Item = Option<f64>>,
) -> TreeNode {
    sliver.children(extents.into_iter().enumerate().map(|(index, extent)| {
        extent_box(extent, axis).with_parent_data_seed(ParentDataSeed::SliverMultiBoxAdaptor(
            SliverMultiBoxAdaptorParentData::new(index),
        ))
    }))
}

/// The extents of a list's items.
fn extents(node: &Value) -> Vec<f64> {
    node["extents"]
        .as_array()
        .expect("a list names the extents of its items")
        .iter()
        .map(|extent| extent.as_f64().expect("an extent is a number"))
        .collect()
}

/// The grid of `node`, of so many tiles across or of tiles so wide.
fn grid(node: &Value) -> RenderSliverGrid {
    let main = number(node, "mainAxisSpacing");
    let cross = number(node, "crossAxisSpacing");
    let ratio = maybe(node, "childAspectRatio").unwrap_or(1.0);
    let extent = maybe(node, "mainAxisExtent");
    let tiles = count(node, "count");
    if node.get("crossAxisCount").is_some() {
        let mut delegate =
            SliverGridDelegateWithFixedCrossAxisCount::new(count(node, "crossAxisCount"))
                .with_main_axis_spacing(main)
                .with_cross_axis_spacing(cross)
                .with_child_aspect_ratio(ratio);
        if let Some(extent) = extent {
            delegate = delegate.with_main_axis_extent(extent);
        }
        RenderSliverGrid::new(delegate, tiles)
    } else {
        let mut delegate =
            SliverGridDelegateWithMaxCrossAxisExtent::new(number(node, "maxCrossAxisExtent"))
                .with_main_axis_spacing(main)
                .with_cross_axis_spacing(cross)
                .with_child_aspect_ratio(ratio);
        if let Some(extent) = extent {
            delegate = delegate.with_main_axis_extent(extent);
        }
        RenderSliverGrid::new(delegate, tiles)
    }
}

/// A track of a cross axis group: a sliver no wider than `maxExtent`, or one that shares what is
/// left by its `flex`.
fn track(slot: &Value, axis: Axis) -> TreeNode {
    let child = sliver(&slot["child"], axis);
    let (track, allocation) = if let Some(most) = maybe(slot, "maxExtent") {
        let limit = RenderSliverConstrainedCrossAxis::try_new(most)
            .expect("a track's extent is finite and not negative");
        (
            sliver_node(limit).child(child),
            SliverCrossAxisAllocation::Content,
        )
    } else {
        let flex = slot.get("flex").map_or(1, |_| count(slot, "flex"));
        let flex = u32::try_from(flex).ok().and_then(NonZeroU32::new);
        let flex = flex.expect("a track's flex factor is a positive u32");
        (child, SliverCrossAxisAllocation::Flex(flex))
    };
    track.with_parent_data_seed(ParentDataSeed::SliverCrossAxis(
        SliverCrossAxisParentData::new(allocation),
    ))
}

/// The sliver of `node` with its subtree, in a viewport that scrolls along `axis`.
fn sliver(node: &Value, axis: Axis) -> TreeNode {
    match text(node, "kind") {
        "Adapter" => sliver_node(RenderSliverToBoxAdapter::new()).child(only_box(node, axis)),
        "Pinned" => sliver_node(RenderPinnedHeaderSliver::new(HeaderFrameRecord::new()))
            .child(only_box(node, axis)),
        "FillRemaining" => match node["hasScrollBody"].as_bool() {
            Some(true) => sliver_node(RenderSliverFillRemainingWithScrollable::new()),
            Some(false) => sliver_node(RenderSliverFillRemaining::new()),
            None => panic!("hasScrollBody is a bool in {node}"),
        }
        .child(only_box(node, axis)),
        "Padding" => {
            sliver_node(RenderSliverPadding::new(edges(node))).child(sliver(&node["child"], axis))
        }
        "MainAxisGroup" => sliver_node(RenderSliverMainAxisGroup::new())
            .children(slots(node).iter().map(|child| sliver(child, axis))),
        "CrossAxisGroup" => sliver_node(RenderSliverCrossAxisGroup::new())
            .children(slots(node).iter().map(|slot| track(slot, axis))),
        "FixedExtentList" => {
            let items = count(node, "count");
            let list = RenderSliverFixedExtentList::new(number(node, "extent"), items);
            with_items(sliver_node(list), axis, vec![None; items])
        }
        "FillViewport" => {
            let pages = RenderSliverFillViewport::new(number(node, "fraction"));
            sliver_node(pages).children((0..count(node, "count")).map(|_| extent_box(None, axis)))
        }
        "List" => {
            let extents = extents(node);
            let list = RenderSliverList::new(extents.len(), 50.0);
            with_items(sliver_node(list), axis, extents.into_iter().map(Some))
        }
        "VariedExtentList" => {
            let extents = extents(node);
            let items = extents.len();
            let list = RenderSliverVariedExtentList::new(Rc::new(Extents(extents)), items);
            with_items(sliver_node(list), axis, vec![None; items])
        }
        "Grid" => with_items(
            sliver_node(grid(node)),
            axis,
            vec![None; count(node, "count")],
        ),
        other => panic!("no sliver for a node of kind {other}"),
    }
}

/// Whether the children of a sliver of `node`'s kind are items, laid out as they come in sight.
fn holds_items(node: &Value) -> bool {
    matches!(
        node.get("kind").and_then(Value::as_str),
        Some("FixedExtentList" | "FillViewport" | "List" | "VariedExtentList" | "Grid")
    )
}

/// The rows of a case: what a sliver holds is listed under it.
struct Rows<'a> {
    run: &'a LayoutRun,
    rows: Vec<Vec<f64>>,
}

impl Rows<'_> {
    /// The row of box `id` in a sliver at `parent`, after its `index` where it is an item. A box
    /// that is not on the screen, or was not laid out, has none.
    fn push_box(&mut self, id: flui_foundation::RenderId, parent: Offset, index: Option<usize>) {
        let owner = self.run.owner();
        let (Some(offset), Some(size)) = (
            inspect::render_offset(owner, id),
            inspect::box_geometry(owner, id),
        ) else {
            return;
        };
        let at = parent + offset;
        let shown = Rect::from_origin_size(at.to_point(), size);
        let screen = Rect::from_origin_size(Offset::ZERO.to_point(), SCREEN);
        if shown.right() > screen.left()
            && shown.left() < screen.right()
            && shown.bottom() > screen.top()
            && shown.top() < screen.bottom()
        {
            let index = index.map(|index| index as f64);
            self.rows.push(
                index
                    .into_iter()
                    .chain([at.dx, at.dy, size.width, size.height])
                    .collect(),
            );
        }
    }

    /// The rows of sliver `id`, built from `node`, in a parent at `parent`. A track of a group that
    /// has an extent of its own is a sliver around its child, and one that shares is its child.
    fn push_sliver(&mut self, id: flui_foundation::RenderId, node: &Value, parent: Offset) {
        let owner = self.run.owner();
        let at = parent + inspect::render_offset(owner, id).expect("a laid-out sliver is placed");
        let answer = inspect::sliver_geometry(owner, id).expect("a laid-out sliver has geometry");
        let shown = if answer.paint_extent > 0.0 {
            at
        } else {
            Offset::ZERO
        };
        self.rows.push(vec![
            shown.dx,
            shown.dy,
            answer.scroll_extent,
            answer.paint_extent,
            answer.paint_origin,
            answer.layout_extent,
            answer.hit_test_extent,
            answer.cache_extent,
        ]);
        let children = owner.render_tree().children(id).to_vec();
        if holds_items(node) {
            for (index, &child) in children.iter().enumerate() {
                self.push_box(child, at, Some(index));
            }
        } else if node.get("extent").is_some() {
            self.push_box(children[0], at, None);
        } else if let Some(child) = node.get("child") {
            self.push_sliver(children[0], child, at);
        } else {
            for (&child, slot) in children.iter().zip(slots(node)) {
                let shares = slot.get("kind").is_none() && slot.get("maxExtent").is_none();
                self.push_sliver(child, if shares { &slot["child"] } else { slot }, at);
            }
        }
    }
}

/// The slivers of a case.
fn slivers(case: &Value) -> &[Value] {
    case["slivers"]
        .as_array()
        .expect("a case lists its slivers")
}

/// `case`, laid out.
fn mount(case: &Value) -> LayoutRun {
    let direction = match text(case, "direction") {
        "up" => AxisDirection::BottomToTop,
        "down" => AxisDirection::TopToBottom,
        "left" => AxisDirection::RightToLeft,
        "right" => AxisDirection::LeftToRight,
        other => panic!("no axis direction {other}"),
    };
    let (axis, across) = match direction {
        AxisDirection::BottomToTop | AxisDirection::TopToBottom => {
            (Axis::Vertical, AxisDirection::LeftToRight)
        }
        AxisDirection::LeftToRight | AxisDirection::RightToLeft => {
            (Axis::Horizontal, AxisDirection::TopToBottom)
        }
    };
    let slivers = slivers(case);
    let mut viewport = RenderViewport::with_offset(
        direction,
        across,
        ScrollPosition::fixed(number(case, "offset")),
    );
    if case.get("center").is_some() {
        let _changed = viewport.set_center(Some(count(case, "center")));
    }
    RenderTester::mount(box_node(viewport).children(slivers.iter().map(|node| sliver(node, axis))))
        .with_constraints(BoxConstraints::tight(SCREEN))
        .run_layout()
}

/// FLUI's answers for `case`.
fn lay_out(case: &Value) -> Vec<Vec<f64>> {
    let run = mount(case);
    let slivers = slivers(case);
    let ids = run.owner().render_tree().children(run.root()).to_vec();
    assert_eq!(ids.len(), slivers.len(), "a render object for each sliver");
    let mut rows = Rows {
        run: &run,
        rows: Vec::new(),
    };
    for (id, node) in ids.into_iter().zip(slivers) {
        rows.push_sliver(id, node, Offset::ZERO);
    }
    rows.rows
}

/// Every case of the corpus lays out as Flutter 3.50.4 does; a case that departs from Flutter on
/// purpose names why, and still departs.
///
/// Fails naming each case and row that differ from Flutter's, or a case listed as departing whose
/// layout now agrees.
#[test]
fn every_viewport_of_the_corpus_lays_out_as_flutter_does() {
    let asked: Value = serde_json::from_str(CASES).expect("viewports.json is JSON");
    assert_names_each_case_once(cases(&asked), FEWEST);
    assert_parts_only_where_it_says(&asked, ANSWERS, lay_out);
}

/// The boxes of a case that a point may find: the place of the sliver or of its one box in the
/// order the case lists them, and the index of an item or -1.
#[derive(Default)]
struct Boxes {
    placed: usize,
    boxes: Vec<(flui_foundation::RenderId, [f64; 2])>,
}

impl Boxes {
    /// The place of the next node.
    fn next(&mut self) -> f64 {
        self.placed += 1;
        (self.placed - 1) as f64
    }

    /// Adds what sliver `id`, built from `node`, holds.
    fn push_sliver(&mut self, run: &LayoutRun, id: flui_foundation::RenderId, node: &Value) {
        let place = self.next();
        let children = run.owner().render_tree().children(id).to_vec();
        if holds_items(node) {
            for (index, &child) in children.iter().enumerate() {
                self.boxes.push((child, [place, index as f64]));
            }
        } else if node.get("extent").is_some() {
            let place = self.next();
            self.boxes.push((children[0], [place, -1.0]));
        } else if let Some(child) = node.get("child") {
            self.push_sliver(run, children[0], child);
        } else {
            for (&child, slot) in children.iter().zip(slots(node)) {
                let shares = slot.get("kind").is_none() && slot.get("maxExtent").is_none();
                self.push_sliver(run, child, if shares { &slot["child"] } else { slot });
            }
        }
    }
}

/// `case` laid out, asked for each point: the boxes of its slivers the point finds, each with its
/// place, its index and the point as the box sees it.
fn hits(case: &Value) -> impl Fn([f64; 2]) -> Vec<Vec<f64>> + use<> {
    let run = mount(case);
    let mut boxes = Boxes::default();
    let ids = run.owner().render_tree().children(run.root()).to_vec();
    for (id, node) in ids.into_iter().zip(slivers(case)) {
        boxes.push_sliver(&run, id, node);
    }
    move |point| {
        path_of(run.owner(), point)
            .into_iter()
            .filter_map(|(id, seen)| {
                let (_, [place, index]) = boxes.boxes.iter().find(|(placed, _)| *placed == id)?;
                Some(vec![*place, *index, seen.x, seen.y])
            })
            .collect()
    }
}

/// Every point of a grid over every viewport of the corpus finds the box Flutter 3.50.4 finds
/// there, at the same point of the box, where Flutter lays the case out as FLUI does and hits a box
/// where it paints it.
///
/// Fails naming each case and point that differ.
#[test]
fn every_point_of_a_viewport_hits_what_it_hits_in_flutter() {
    let asked: Value = serde_json::from_str(CASES).expect("viewports.json is JSON");
    let compared = assert_hits_as_flutter_does(&asked, HITS, OtherLayouts::Skipped, hits);
    assert!(
        compared >= 1000,
        "{compared} points compared, at least 1000"
    );
}
