//! Rows of `RenderFlex` hit testing (`crates/flui-objects/src/layout/flex.rs`) by the search of
//! its children's laid-out rects (ADR-0440). A flex whose children all declare
//! `HIT_TEST_STAYS_IN_SIZE` finds the child under the point by a binary search of their rects and
//! enters only that child; a flex that cannot count on its children's order or sizes tests them
//! one by one from the last painted, as before. Each row checks that the two agree: on every
//! configuration of axis, direction and alignment, against a twin that is forced to test one by
//! one, and on the cases the search must leave alone (negative spacing, a child that hits outside
//! its size, children reordered since the last layout).

use flui_foundation::geometry::{EdgeInsets, Matrix4, Offset, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::{Leaf, RenderId, TextDirection};
use flui_interaction::events::PointerKind;
use flui_interaction::pointer::HitTestResult;
use flui_objects::{
    CrossAxisAlignment, GridParentData, MainAxisAlignment, RenderColoredBox, RenderContainer,
    RenderFlex, RenderFractionalTranslation, RenderGrid, RenderHitSlop, RenderListBody,
    RenderPadding, RenderTable, RenderTransform, RenderWrap, TrackSize, TranslationFraction,
    VerticalDirection, WrapAlignment, WrapCrossAlignment,
};
use flui_rendering::constraints::{AxisDirection, BoxConstraints};
use flui_rendering::context::{BoxLayoutContext, PaintContext};
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::{BoxParentData, TableCellVerticalAlignment};
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::storage::RenderNode;
use flui_rendering::testing::{LayoutRun, PipelineProbes, Probe, RenderTester, TreeNode, box_node};
use flui_rendering::traits::{PaintTransform, RenderBox};
use flui_rendering::{RenderObject, RenderResult};

use super::configuration::{ROWS, constraints};

/// A fixed-size leaf that is hit inside its size, like `RenderColoredBox`, but does not declare
/// `HIT_TEST_STAYS_IN_SIZE`, so a flex holding one tests its children one by one.
#[derive(Debug)]
struct UndeclaredLeaf(Size);

impl Inspect for UndeclaredLeaf {
    fn kind(&self) -> &'static str {
        "UndeclaredLeaf"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for UndeclaredLeaf {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> RenderResult<Size> {
        Ok(ctx.constraints().constrain(self.0))
    }

    fn paint(&self, _ctx: &mut PaintContext<'_, Self::Arity>) {}
}

/// The work one mouse hit test at `(x, y)` does: the nodes it enters and the rects it reads.
fn probes_at(owner: &PipelineOwner, x: f64, y: f64) -> PipelineProbes {
    let before = owner.probes();
    let mut result = HitTestResult::new();
    owner.hit_test(Offset::new(x, y), PointerKind::Mouse, &mut result);
    owner.probes().since(before)
}

/// The nodes one mouse hit test at `(x, y)` enters.
fn nodes_visited(owner: &PipelineOwner, x: f64, y: f64) -> u64 {
    probes_at(owner, x, y).hit_test_nodes_visited
}

/// The hit path at `(x, y)`, each entry named by its label in `labels`.
fn named_path(run: &LayoutRun, labels: &[(RenderId, String)], x: f64, y: f64) -> Vec<String> {
    run.hit(x, y)
        .into_iter()
        .map(|id| {
            labels
                .iter()
                .find(|(labelled, _)| *labelled == id)
                .map_or_else(|| format!("{id:?}"), |(_, label)| label.clone())
        })
        .collect()
}

const CHILDREN: usize = 50;
/// The most rect reads one search of [`CHILDREN`] makes: the first and the last child, which give
/// the order; six for the binary search over 50; and the read-back to the second child that is
/// not empty, past at most one empty child, since no two of them are adjacent. A read of a child
/// the search read before counts again.
const MOST_RECTS_READ: u64 = 2 + 6 + 3;

/// The children's labels, `c0` to `c49`.
const LABELS: [&str; CHILDREN] = [
    "c0", "c1", "c2", "c3", "c4", "c5", "c6", "c7", "c8", "c9", "c10", "c11", "c12", "c13", "c14",
    "c15", "c16", "c17", "c18", "c19", "c20", "c21", "c22", "c23", "c24", "c25", "c26", "c27",
    "c28", "c29", "c30", "c31", "c32", "c33", "c34", "c35", "c36", "c37", "c38", "c39", "c40",
    "c41", "c42", "c43", "c44", "c45", "c46", "c47", "c48", "c49",
];
const CROSS: f64 = 80.0;

/// The children's sizes and the room the flex lays them out in.
#[derive(Debug, Clone, Copy)]
enum Room {
    /// Whole main extents in a flex long enough to hold them, with room to spare.
    Whole,
    /// Fractional main extents, whose offsets carry rounding, in the same long flex.
    Fractional,
    /// Fractional main extents in a flex shorter than the children, which overflow its end.
    Overflowing,
}

impl Room {
    /// The flex's main extent.
    fn main(self) -> f64 {
        match self {
            Room::Whole | Room::Fractional => 1000.0,
            Room::Overflowing => 150.0,
        }
    }

    /// Child `index`'s size: main extents of 0 to about 12 (zero for every twelfth child), cross
    /// extents of 10 to 39, laid out along `horizontal` or not.
    fn child_size(self, index: usize, horizontal: bool) -> Size {
        let step = ((index * 7) % 12) as f64;
        let main = match self {
            Room::Whole => step,
            Room::Fractional | Room::Overflowing if step == 0.0 => 0.0,
            Room::Fractional | Room::Overflowing => step * 1.1 + 1.0 / 3.0,
        };
        let cross = 10.0 + ((index * 5) % 30) as f64;
        if horizontal {
            Size::new(main, cross)
        } else {
            Size::new(cross, main)
        }
    }

    /// The flex's size along `horizontal` or not.
    fn flex_size(self, horizontal: bool) -> Size {
        if horizontal {
            Size::new(self.main(), CROSS)
        } else {
            Size::new(CROSS, self.main())
        }
    }
}

/// A flex of [`CHILDREN`] children labelled `c0`, `c1`, …, sized by `room`; with `undeclared`,
/// child 0 is an [`UndeclaredLeaf`] of the same size, which turns the search off and changes
/// nothing else.
fn flex_of_children(flex: RenderFlex, room: Room, horizontal: bool, undeclared: bool) -> LayoutRun {
    let mut node: TreeNode = box_node(Mounted::new(flex)).label("flex");
    for (index, label) in LABELS.into_iter().enumerate() {
        let size = room.child_size(index, horizontal);
        let child = if undeclared && index == 0 {
            box_node(UndeclaredLeaf(size))
        } else {
            box_node(RenderColoredBox::red(size.width, size.height))
        };
        node = node.child(child.label(label));
    }
    RenderTester::mount(node)
        .with_size(room.flex_size(horizontal))
        .run_layout()
}

fn labels_of(run: &LayoutRun) -> Vec<(RenderId, String)> {
    std::iter::once("flex".to_owned())
        .chain((0..CHILDREN).map(|index| format!("c{index}")))
        .map(|label| (run.id(&label), label))
        .collect()
}

/// On every axis, direction, main and cross alignment and spacing, with whole and fractional
/// sizes and with children overflowing the flex, a flex that searches its children's rects hits
/// what the same flex testing its children one by one hits: at the start, middle and end of
/// every child (zero-extent ones included), a quarter and one rounding step before each edge,
/// across the cross axis; and it enters at most one child and makes at most [`MOST_RECTS_READ`]
/// rect reads per point, while the twin is lent none and enters more.
///
/// Fails if the search picks a different child than the linear scan anywhere, misses an edge the
/// walk's half-open size test admits, reads back too few children to cover a rounding step at a
/// boundary, makes more rect reads than a binary search and that read-back need (or the bound
/// stops being reached), or the twin did not fall back to the linear scan.
pub fn harness_flex_hit_search_matches_the_linear_scan() {
    let main_alignments = [
        MainAxisAlignment::Start,
        MainAxisAlignment::End,
        MainAxisAlignment::Center,
        MainAxisAlignment::SpaceBetween,
        MainAxisAlignment::SpaceAround,
        MainAxisAlignment::SpaceEvenly,
    ];
    let cross_alignments = [
        CrossAxisAlignment::Start,
        CrossAxisAlignment::Center,
        CrossAxisAlignment::End,
    ];
    let (mut configurations, mut most_read) = (0, 0);
    for horizontal in [true, false] {
        for text_direction in [TextDirection::Ltr, TextDirection::Rtl] {
            for vertical_direction in [VerticalDirection::Down, VerticalDirection::Up] {
                for main_alignment in main_alignments {
                    for cross_alignment in cross_alignments {
                        for spacing in [0.0, 8.0] {
                            for room in [Room::Whole, Room::Fractional, Room::Overflowing] {
                                let flex = || {
                                    if horizontal {
                                        RenderFlex::row()
                                    } else {
                                        RenderFlex::column()
                                    }
                                    .with_text_direction(text_direction)
                                    .with_vertical_direction(vertical_direction)
                                    .with_main_axis_alignment(main_alignment)
                                    .with_cross_axis_alignment(cross_alignment)
                                    .with_spacing(spacing)
                                };
                                let context = format!(
                                    "horizontal {horizontal}, {text_direction:?}, \
                                     {vertical_direction:?}, {main_alignment:?}, \
                                     {cross_alignment:?}, spacing {spacing}, {room:?}"
                                );
                                let searched = flex_of_children(flex(), room, horizontal, false);
                                let linear = flex_of_children(flex(), room, horizontal, true);
                                most_read = most_read.max(assert_same_hits(
                                    &searched, &linear, room, horizontal, &context,
                                ));
                                configurations += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(configurations, 864);
    assert_eq!(
        most_read, MOST_RECTS_READ,
        "some point needs every read the bound allows, so the bound is the tightest"
    );
}

fn assert_same_hits(
    searched: &LayoutRun,
    linear: &LayoutRun,
    room: Room,
    horizontal: bool,
    context: &str,
) -> u64 {
    let searched_labels = labels_of(searched);
    let linear_labels = labels_of(linear);
    let mut points = Vec::new();
    for label in LABELS {
        let id = linear.id(label);
        let offset = linear.offset(id);
        let size = linear.box_geometry(id);
        assert_eq!(
            offset,
            searched.offset(searched.id(label)),
            "{context}: the twin lays {label} out where the searched flex does"
        );
        let (start, extent, cross_start, cross_extent) = if horizontal {
            (offset.dx, size.width, offset.dy, size.height)
        } else {
            (offset.dy, size.height, offset.dx, size.width)
        };
        let end = start + extent;
        let mains = [
            start - 0.25,
            start.next_down(),
            start,
            start + extent / 2.0,
            end - 0.25,
            end.next_down(),
            end,
        ];
        let crosses = [
            0.0,
            CROSS / 2.0,
            CROSS - 0.25,
            cross_start - 0.25,
            cross_start,
            cross_start + cross_extent - 0.25,
            cross_start + cross_extent,
        ];
        for main in mains {
            for cross in crosses {
                points.push(if horizontal {
                    (main, cross)
                } else {
                    (cross, main)
                });
            }
        }
    }
    let far = room.flex_size(horizontal);
    points.extend([
        (-1.0, -1.0),
        (far.width - 0.25, far.height - 0.25),
        (far.width, far.height),
    ]);

    let (mut searched_visits, mut linear_visits) = (0, 0);
    let (mut hits, mut rects_read, mut most_read) = (0, 0, 0);
    for (x, y) in points {
        let expected = named_path(linear, &linear_labels, x, y);
        assert_eq!(
            named_path(searched, &searched_labels, x, y),
            expected,
            "{context}: at ({x}, {y})"
        );
        hits += usize::from(!expected.is_empty());
        let probes = probes_at(searched.owner(), x, y);
        let visits = probes.hit_test_nodes_visited;
        assert!(
            visits <= 2,
            "{context}: at ({x}, {y}) the search entered {visits} nodes"
        );
        let read = probes.hit_test_child_rects_read;
        assert!(
            read <= MOST_RECTS_READ,
            "{context}: at ({x}, {y}) the search made {read} rect reads"
        );
        searched_visits += visits;
        rects_read += read;
        most_read = most_read.max(read);
        let linear_probes = probes_at(linear.owner(), x, y);
        assert_eq!(
            linear_probes.hit_test_child_rects_read, 0,
            "{context}: at ({x}, {y}) the twin was lent rects"
        );
        linear_visits += linear_probes.hit_test_nodes_visited;
    }
    assert!(
        rects_read > 0,
        "{context}: the flex searched its children's rects"
    );
    // Children past an overflowing flex's end are never hit, and points over them enter nothing.
    let (least_hits, least_ratio) = match room {
        Room::Whole | Room::Fractional => (CHILDREN, 10),
        Room::Overflowing => (10, 5),
    };
    assert!(hits > least_hits, "{context}: the points hit children");
    assert!(
        linear_visits > least_ratio * searched_visits,
        "{context}: the twin tested its children one by one \
         ({linear_visits} visits against {searched_visits})"
    );
    most_read
}

/// Negative spacing pulls each child back over the one before it, so the flex tests its children
/// one by one from the last: a point over all three, where the two later ones hit nothing, falls
/// through to the first. The search would stop at the two it reads first and miss it.
///
/// Fails if a flex with negative spacing searches its children's rects, or claims a point past
/// them.
pub fn harness_flex_hit_with_negative_spacing_tests_every_child() {
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderFlex::row()))
            .label("flex")
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("first"))
            .child(box_node(Mounted::new(RenderPadding::all(20.0))).label("second"))
            .child(box_node(Mounted::new(RenderPadding::all(20.0))).label("third")),
    )
    .with_size(Size::new(300.0, 80.0))
    .run_layout();
    assert_eq!(run.hit_first(35.0, 20.0), Some(run.id("first")), "premise");

    let flex = run.id("flex");
    run.update::<Mounted<RenderFlex>>(flex, |flex| {
        let _ = flex.update(
            &mut RenderFlex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_spacing(-30.0),
        );
    });
    run.relayout();
    let offsets = ["first", "second", "third"].map(|label| run.offset(run.id(label)).dx);
    assert_eq!(offsets, [0.0, 10.0, 20.0], "premise: the children overlap");

    assert_eq!(run.hit_first(35.0, 20.0), Some(run.id("first")));
    assert_eq!(
        nodes_visited(run.owner(), 35.0, 20.0),
        4,
        "the flex and all three children"
    );
    assert_eq!(
        probes_at(run.owner(), 35.0, 20.0).hit_test_child_rects_read,
        0,
        "no rect is read: the flex is not searching"
    );
    assert_eq!(
        run.hit(100.0, 20.0),
        Vec::<RenderId>::new(),
        "past the children nothing is hit, the flex included"
    );
}

/// A named way to build a child that hits outside its size.
type Mover = (&'static str, fn() -> TreeNode);

/// A child that hits outside its size, moved into the slot of the first child, is still hit
/// there: it does not declare `HIT_TEST_STAYS_IN_SIZE`, so the flex tests its children one by one
/// from the last, as a search of the laid-out rects would not.
///
/// Fails if a flex searches its children's rects while one of them hits outside its size.
pub fn harness_flex_hit_reaches_a_child_moved_out_of_its_slot() {
    let movers: [Mover; 4] = [
        ("transform", || {
            box_node(Mounted::new(RenderTransform::translate(-40.0, 0.0)))
                .child(box_node(RenderColoredBox::green(40.0, 40.0)).label("target"))
        }),
        ("fractional translation", || {
            box_node(Mounted::new(RenderFractionalTranslation::new(
                TranslationFraction::new(-1.0, 0.0),
                true,
            )))
            .child(box_node(RenderColoredBox::green(40.0, 40.0)).label("target"))
        }),
        ("hit slop", || {
            box_node(Mounted::new(RenderHitSlop::new(
                EdgeInsets::only_left(40.0),
                0.0,
            )))
            .child(box_node(RenderColoredBox::green(40.0, 40.0)).label("target"))
        }),
        ("container transform", || {
            box_node(Mounted::new(RenderContainer::new().with_transform(
                PaintTransform::at_rest(Matrix4::translation(-40.0, 0.0, 0.0)),
            )))
            .child(box_node(RenderColoredBox::green(40.0, 40.0)).label("target"))
        }),
    ];
    for (name, mover) in movers {
        let run = RenderTester::mount(
            box_node(Mounted::new(RenderFlex::row()))
                .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("first"))
                .child(mover().label("mover")),
        )
        .with_size(Size::new(300.0, 40.0))
        .run_layout();
        assert_eq!(
            run.offset(run.id("mover")).dx,
            40.0,
            "{name}: premise: laid out in the second slot"
        );
        assert_eq!(
            run.hit_first(20.0, 20.0),
            Some(run.id("target")),
            "{name}: moved over the first child"
        );
    }
}

/// Children reordered since the flex last laid them out still sit where that layout put them,
/// now out of order: the flex is marked for layout and tests them one by one, so each point hits
/// the child it lies in.
///
/// Fails if a flex searches its children's rects while it waits for layout.
pub fn harness_flex_hit_after_a_reorder_tests_every_child() {
    let labels = ["a", "b", "c", "d"];
    let mut node = box_node(Mounted::new(RenderFlex::row())).label("flex");
    for label in labels {
        node = node.child(box_node(RenderColoredBox::red(10.0, 10.0)).label(label));
    }
    let mut run = RenderTester::mount(node)
        .with_size(Size::new(100.0, 10.0))
        .run_layout();
    let [a, b, c, d] = labels.map(|label| run.id(label));
    let flex = run.id("flex");
    assert!(run.owner_mut().set_render_children(flex, &[d, a, b, c]));

    for (x, child) in [(5.0, a), (15.0, b), (25.0, c), (35.0, d)] {
        assert_eq!(run.hit_first(x, 5.0), Some(child), "at x {x}");
    }
    assert_eq!(
        nodes_visited(run.owner(), 35.0, 5.0),
        5,
        "the flex and every child, from the last"
    );
}

/// A row whose children all declare `HIT_TEST_STAYS_IN_SIZE` searches their rects; once a child
/// that hits outside its size joins it and the row lays out again, the row tests its children one
/// by one from the last. A transform placed fourth and shifted back over the first child is hit
/// there, though the search would read only the first few slots and stop at the first child.
///
/// Fails if a layout that places a child which does not declare leaves the row searching, which
/// is the flag set by the layout before it never being cleared.
pub fn harness_flex_hit_stops_searching_once_a_child_stops_declaring() {
    let mut node = box_node(Mounted::new(RenderFlex::row())).label("flex");
    for label in &LABELS[..20] {
        node = node.child(box_node(RenderColoredBox::red(10.0, 10.0)).label(label));
    }
    let mut run = RenderTester::mount(node)
        .with_size(Size::new(300.0, 10.0))
        .run_layout();
    assert_eq!(
        nodes_visited(run.owner(), 5.0, 5.0),
        2,
        "premise: the row searches its children"
    );

    let flex = run.id("flex");
    let owner = run.owner_mut();
    let mover = owner
        .insert_child_render_object::<flui_rendering::protocol::BoxProtocol>(
            flex,
            Box::new(Mounted::new(RenderTransform::translate(-30.0, 0.0))),
        )
        .expect("the transform joins the row");
    let target = owner
        .insert_child_render_object(mover, Box::new(RenderColoredBox::green(10.0, 10.0)))
        .expect("the transform holds a box");
    let mut order: Vec<RenderId> = LABELS[..20].iter().map(|label| run.id(label)).collect();
    order.insert(3, mover);
    assert!(run.owner_mut().set_render_children(flex, &order));
    run.relayout();
    assert_eq!(
        run.offset(mover).dx,
        30.0,
        "premise: laid out in the fourth slot"
    );

    assert_eq!(
        run.hit_first(5.0, 5.0),
        Some(target),
        "shifted over the first child"
    );
}

/// A parent that places ten-wide children at `offsets` along the main axis and asks for the
/// search, whatever the order.
#[derive(Debug)]
struct PlacedRow {
    offsets: Vec<f64>,
}

impl Inspect for PlacedRow {
    fn kind(&self) -> &'static str {
        "PlacedRow"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for PlacedRow {
    type Arity = flui_foundation::Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> RenderResult<Size> {
        for (index, &offset) in self.offsets.iter().enumerate() {
            ctx.layout_child(
                index,
                flui_rendering::constraints::BoxConstraints::tight(Size::new(10.0, 10.0)),
            )?;
            ctx.position_child(index, Offset::new(offset, 0.0));
        }
        Ok(ctx.constraints().biggest())
    }

    fn paint(&self, _ctx: &mut PaintContext<'_, Self::Arity>) {}

    fn hit_test(
        &self,
        ctx: &mut flui_rendering::context::BoxHitTestContext<'_, Self::Arity, Self::ParentData>,
    ) -> bool {
        ctx.is_within_own_size()
            && ctx.hit_test_children_in_sequence(flui_foundation::geometry::Axis::Horizontal)
    }
}

/// `hit_test_children_in_sequence` trusts its caller to have placed the children in sequence; a
/// debug build checks the children the search reads back and names a parent that did not. Placed
/// at 0, 20, 10 and 30, the search for x 25 reads the third child, then the second, which starts
/// after it.
///
/// Fails if a debug build searches children out of sequence without saying so.
pub fn harness_flex_hit_search_out_of_sequence_is_a_debug_assertion() {
    let mut node = box_node(PlacedRow {
        offsets: vec![0.0, 20.0, 10.0, 30.0],
    })
    .label("row");
    for label in ["a", "b", "c", "d"] {
        node = node.child(box_node(RenderColoredBox::red(10.0, 10.0)).label(label));
    }
    let run = RenderTester::mount(node)
        .with_size(Size::new(100.0, 10.0))
        .run_layout();

    let outcome =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run.hit_first(25.0, 5.0)));
    if cfg!(debug_assertions) {
        let payload = outcome.expect_err("a debug build asserts against the order");
        let message = payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| {
                payload
                    .downcast_ref::<&str>()
                    .map(|text| (*text).to_owned())
            })
            .unwrap_or_default();
        assert!(
            message.contains("not in sequence"),
            "unexpected panic: {message}"
        );
    } else {
        assert!(outcome.is_ok(), "a release build does not assert");
    }
}

/// A caller outside the walk asks a node through `RenderObject::hit_test_raw`, which lends no
/// rects: a flex asked there tests each of the children it is told it has, from the last, and
/// no other index.
///
/// Fails if the box bridge from `hit_test_raw` to the rects-lending entry passes the flex another
/// child count.
pub fn harness_flex_hit_raw_tests_each_child_from_the_last() {
    let flex = Mounted::new(RenderFlex::row());
    let mut asked = Vec::new();
    let outcome = RenderObject::<BoxProtocol>::hit_test_raw(
        &flex,
        Offset::new(5.0, 5.0),
        3,
        Size::new(100.0, 40.0),
        &mut |index, _, _| {
            asked.push(index);
            false
        },
    );
    assert_eq!(asked, [2, 1, 0]);
    assert!(
        !outcome.add_self,
        "no child was hit, so neither is the flex"
    );
}

/// `RenderListBody` searches its children's laid-out rects along its main axis
/// in every direction (`TopToBottom`, `BottomToTop`, `LeftToRight`, `RightToLeft`)
/// and agrees with the linear scan at every child's interior and edges while
/// staying within O(log n) rect reads and O(1) children entered. When a child
/// does not declare `HIT_TEST_STAYS_IN_SIZE`, it falls back to scanning and
/// hits a child moved outside its slot.
#[test]
fn harness_list_body_hit_search_matches_the_linear_scan() {
    let directions = [
        AxisDirection::TopToBottom,
        AxisDirection::BottomToTop,
        AxisDirection::LeftToRight,
        AxisDirection::RightToLeft,
    ];
    for direction in directions {
        let horizontal = matches!(
            direction,
            AxisDirection::LeftToRight | AxisDirection::RightToLeft
        );
        let constraints = if horizontal {
            BoxConstraints::new(0.0, f64::INFINITY, 0.0, CROSS)
        } else {
            BoxConstraints::new(0.0, CROSS, 0.0, f64::INFINITY)
        };
        let build = |force_scan: bool| {
            let mut node = box_node(RenderListBody::with_axis_direction(direction)).label("list");
            for (index, label) in LABELS.iter().enumerate() {
                let size = Room::Fractional.child_size(index, horizontal);
                let child = if force_scan && index == CHILDREN - 1 {
                    box_node(UndeclaredLeaf(size)).label(label)
                } else {
                    box_node(RenderColoredBox::red(size.width, size.height)).label(label)
                };
                node = node.child(child);
            }
            let run = RenderTester::mount(node)
                .with_constraints(constraints)
                .run_layout();
            let labels: Vec<(RenderId, String)> = std::iter::once((run.id("list"), "list".into()))
                .chain(LABELS.iter().map(|l| (run.id(l), (*l).into())))
                .collect();
            (run, labels)
        };
        let (searched, searched_labels) = build(false);
        let (scanned, scanned_labels) = build(true);

        let mut max_rects_read = 0_u64;
        for label in LABELS {
            let id = searched.id(label);
            let offset = searched.offset(id);
            let size = searched.box_geometry(id);
            let (start, extent) = if horizontal {
                (offset.dx, size.width)
            } else {
                (offset.dy, size.height)
            };
            let cross_mid = CROSS * 0.5;
            let probes = [
                start - 0.25,
                start,
                start + extent * 0.5,
                (start + extent).next_down(),
                start + extent,
            ];
            for along in probes {
                let (x, y) = if horizontal {
                    (along, cross_mid)
                } else {
                    (cross_mid, along)
                };
                let got = named_path(&searched, &searched_labels, x, y);
                let expected = named_path(&scanned, &scanned_labels, x, y);
                assert_eq!(
                    got, expected,
                    "direction={direction:?}, point=({x}, {y}) disagreed with linear scan"
                );
                let counts = probes_at(searched.owner(), x, y);
                assert!(
                    counts.hit_test_nodes_visited <= 2,
                    "direction={direction:?}, point=({x}, {y}): visited {} nodes (expected <= 2)",
                    counts.hit_test_nodes_visited,
                );
                assert!(
                    counts.hit_test_child_rects_read <= MOST_RECTS_READ,
                    "direction={direction:?}, point=({x}, {y}): read {} rects (expected <= {MOST_RECTS_READ})",
                    counts.hit_test_child_rects_read,
                );
                max_rects_read = max_rects_read.max(counts.hit_test_child_rects_read);
            }
        }
        assert!(
            max_rects_read > 0,
            "direction={direction:?}: search must have read child rects instead of scanning"
        );
    }

    // Fallback: a child moved out of its slot by RenderTransform into an
    // earlier child's slot is still hit because RenderTransform does not
    // declare HIT_TEST_STAYS_IN_SIZE.
    let run = RenderTester::mount(
        box_node(RenderListBody::with_axis_direction(
            AxisDirection::TopToBottom,
        ))
        .label("list")
        .child(box_node(RenderColoredBox::red(40.0, 20.0)).label("first"))
        .child(
            box_node(Mounted::new(RenderTransform::new(Matrix4::translation(
                0.0, -15.0, 0.0,
            ))))
            .child(box_node(RenderColoredBox::red(40.0, 20.0)).label("shifted")),
        ),
    )
    .with_constraints(BoxConstraints::new(0.0, 40.0, 0.0, f64::INFINITY))
    .run_layout();
    assert_eq!(
        run.hit_first(10.0, 10.0),
        Some(run.id("shifted")),
        "shifted (slot [20, 40) moved up to [5, 25)) sits on top of first at y=10 and must be hit"
    );
    assert_eq!(
        run.hit_first(10.0, 2.0),
        Some(run.id("first")),
        "first is still hit above shifted's translated bounds"
    );
}

/// A `RenderTable` whose children all declare `HIT_TEST_STAYS_IN_SIZE` finds the cell under a
/// point by searching its row tops and then binary-searching the row's laid-out rects, entering
/// at most the table and one cell per hit test. Compares against a twin forced to scan across
/// `Ltr` and `Rtl`, empty rows, empty columns, fractional widths, vertical alignments, and
/// checks fallback when a child is a `RenderTransform` shifted into another row.
#[test]
#[expect(
    clippy::disallowed_types,
    reason = "`RenderTable::with_column_widths` takes the std map its column indices are authored in"
)]
fn harness_table_hit_search_matches_the_linear_scan() {
    use std::collections::HashMap;

    const ROWS: usize = 8;
    const COLS: usize = 6;
    // Per searched row (at most 2 non-empty rows, past at most 1 empty row): 2 endpoints + 3
    // binary-search steps over 6 columns + 3 read-back steps = 8 per row, up to 3 rows = 24.
    const MOST_TABLE_RECTS_READ: u64 = 24;

    let column_widths = || {
        HashMap::from([
            (0, TrackSize::Fixed(17.25)),
            (1, TrackSize::Fixed(0.0)),
            (2, TrackSize::Fixed(23.75)),
            (3, TrackSize::Fixed(11.5)),
            (4, TrackSize::Fixed(19.0)),
            (5, TrackSize::Fixed(13.5)),
        ])
    };
    let row_height_for = |row: usize| -> f64 {
        if row == 3 {
            0.0
        } else {
            9.0 + f64::from((row * 5) as u32 % 13) + 0.25
        }
    };

    for text_direction in [TextDirection::Ltr, TextDirection::Rtl] {
        for alignment in [
            TableCellVerticalAlignment::Top,
            TableCellVerticalAlignment::Middle,
            TableCellVerticalAlignment::Bottom,
            TableCellVerticalAlignment::IntrinsicHeight,
        ] {
            let cell_labels = &LABELS[..ROWS * COLS];
            let build = |force_scan: bool| {
                let mut node = box_node(
                    RenderTable::new(COLS)
                        .with_column_widths(column_widths())
                        .with_text_direction(text_direction)
                        .with_default_vertical_alignment(alignment),
                )
                .label("table");
                for row in 0..ROWS {
                    let row_h = row_height_for(row);
                    for col in 0..COLS {
                        let idx = row * COLS + col;
                        let label = cell_labels[idx];
                        let cell_h = if row_h == 0.0 {
                            0.0
                        } else if col % 2 == 0 {
                            row_h
                        } else {
                            (row_h * 0.5).max(1.0)
                        };
                        let child = if force_scan && idx == ROWS * COLS - 1 {
                            box_node(UndeclaredLeaf(Size::new(10.0, cell_h))).label(label)
                        } else {
                            box_node(RenderColoredBox::red(10.0, cell_h)).label(label)
                        };
                        node = node.child(child);
                    }
                }
                let run = RenderTester::mount(node)
                    .with_constraints(BoxConstraints::loose(Size::new(200.0, 2000.0)))
                    .run_layout();
                let labels: Vec<(RenderId, String)> =
                    std::iter::once((run.id("table"), "table".into()))
                        .chain(cell_labels.iter().map(|l| (run.id(l), (*l).into())))
                        .collect();
                (run, labels)
            };

            let (searched, searched_labels) = build(false);
            let (scanned, scanned_labels) = build(true);

            let mut max_rects_read = 0_u64;
            for &label in cell_labels {
                let id = searched.id(label);
                let offset = searched.offset(id);
                let size = searched.box_geometry(id);
                let xs = [
                    offset.dx - 0.25,
                    offset.dx,
                    offset.dx + size.width * 0.5,
                    (offset.dx + size.width).next_down(),
                    offset.dx + size.width,
                ];
                let ys = [
                    offset.dy,
                    offset.dy + size.height * 0.5,
                    (offset.dy + size.height).next_down(),
                ];
                for x in xs {
                    for y in ys {
                        let got = named_path(&searched, &searched_labels, x, y);
                        let expected = named_path(&scanned, &scanned_labels, x, y);
                        assert_eq!(
                            got, expected,
                            "dir={text_direction:?}, align={alignment:?}, cell={label}, point=({x}, {y}) disagreed with linear scan"
                        );
                        let counts = probes_at(searched.owner(), x, y);
                        assert!(
                            counts.hit_test_nodes_visited <= 2,
                            "dir={text_direction:?}, align={alignment:?}, cell={label}, point=({x}, {y}): visited {} nodes (expected <= 2)",
                            counts.hit_test_nodes_visited,
                        );
                        assert!(
                            counts.hit_test_child_rects_read <= MOST_TABLE_RECTS_READ,
                            "dir={text_direction:?}, align={alignment:?}, cell={label}, point=({x}, {y}): read {} rects (expected <= {MOST_TABLE_RECTS_READ})",
                            counts.hit_test_child_rects_read,
                        );
                        max_rects_read = max_rects_read.max(counts.hit_test_child_rects_read);
                    }
                }
            }
            assert!(
                max_rects_read > 0,
                "dir={text_direction:?}, align={alignment:?}: search must have read child rects instead of scanning"
            );
        }
    }

    // Fallback: a cell moved into an earlier row's slot by RenderTransform is still hit
    // because RenderTransform does not declare HIT_TEST_STAYS_IN_SIZE.
    let run = RenderTester::mount(
        box_node(RenderTable::new(2).with_column_widths(HashMap::from([
            (0, TrackSize::Fixed(40.0)),
            (1, TrackSize::Fixed(40.0)),
        ])))
        .label("table")
        .child(box_node(RenderColoredBox::red(40.0, 20.0)).label("r0c0"))
        .child(box_node(RenderColoredBox::red(40.0, 20.0)).label("r0c1"))
        .child(
            box_node(Mounted::new(RenderTransform::new(Matrix4::translation(
                0.0, -15.0, 0.0,
            ))))
            .child(box_node(RenderColoredBox::green(40.0, 20.0)).label("shifted")),
        )
        .child(box_node(RenderColoredBox::red(40.0, 20.0)).label("r1c1")),
    )
    .with_constraints(BoxConstraints::loose(Size::new(100.0, 100.0)))
    .run_layout();
    assert_eq!(
        run.hit_first(10.0, 10.0),
        Some(run.id("shifted")),
        "shifted cell (row 1 moved up into row 0) must be hit on top of r0c0"
    );
    assert_eq!(
        run.hit_first(10.0, 2.0),
        Some(run.id("r0c0")),
        "r0c0 is still hit above shifted's translated bounds"
    );

    // A Column of RenderTables searches its tables because RenderTable declares
    // HIT_TEST_STAYS_IN_SIZE.
    let mut col = box_node(Mounted::new(RenderFlex::column())).label("col");
    for i in 0..12 {
        col = col.child(
            box_node(
                RenderTable::new(1)
                    .with_column_widths(HashMap::from([(0, TrackSize::Fixed(40.0))])),
            )
            .label(LABELS[i])
            .child(box_node(RenderColoredBox::red(40.0, 10.0)).label(LABELS[12 + i])),
        );
    }
    let col_run = RenderTester::mount(col)
        .with_size(Size::new(40.0, 120.0))
        .run_layout();
    let counts = probes_at(col_run.owner(), 10.0, 5.0);
    assert!(
        counts.hit_test_nodes_visited <= 3,
        "Column -> RenderTable -> cell should visit <= 3 nodes, got {}",
        counts.hit_test_nodes_visited
    );
}

/// A `RenderWrap` whose children all declare `HIT_TEST_STAYS_IN_SIZE` and whose spacing and
/// run_spacing are non-negative finds the child under a point by binary-searching its runs on the
/// cross axis and then binary-searching each candidate run along the main axis, entering at most
/// the wrap and one child per hit test. Compares against a twin forced to scan across both axes,
/// text/vertical directions, alignments, fractional sizes and empty children, and pins fallbacks
/// for negative spacing and a shifted `RenderTransform` child.
#[test]
fn harness_wrap_hit_search_matches_the_linear_scan() {
    use flui_foundation::geometry::Axis;

    // 48 children wrapped into ~8 runs of ~6 children: at most 2 non-empty runs (plus 1 empty)
    // * (2 endpoints + 4 binary search steps + 3 read-back steps) = 27.
    const WRAP_CHILDREN: usize = 48;
    const MOST_WRAP_RECTS_READ: u64 = 32;

    let child_size = |i: usize, horizontal: bool| -> Size {
        let main = if i % 11 == 5 {
            0.0
        } else {
            13.25 + f64::from((i * 7) as u32 % 17)
        };
        let cross = if i % 13 == 6 {
            0.0
        } else {
            8.5 + f64::from((i * 3) as u32 % 11)
        };
        if horizontal {
            Size::new(main, cross)
        } else {
            Size::new(cross, main)
        }
    };

    for direction in [Axis::Horizontal, Axis::Vertical] {
        let horizontal = direction == Axis::Horizontal;
        for text_direction in [TextDirection::Ltr, TextDirection::Rtl] {
            for vertical_direction in [VerticalDirection::Down, VerticalDirection::Up] {
                for (alignment, run_alignment, cross_alignment) in [
                    (
                        WrapAlignment::Start,
                        WrapAlignment::Start,
                        WrapCrossAlignment::Start,
                    ),
                    (
                        WrapAlignment::Center,
                        WrapAlignment::Center,
                        WrapCrossAlignment::Center,
                    ),
                    (
                        WrapAlignment::End,
                        WrapAlignment::End,
                        WrapCrossAlignment::End,
                    ),
                    (
                        WrapAlignment::SpaceBetween,
                        WrapAlignment::SpaceEvenly,
                        WrapCrossAlignment::Center,
                    ),
                ] {
                    let cell_labels = &LABELS[..WRAP_CHILDREN];
                    let build = |force_scan: bool| {
                        let mut node = box_node(Mounted::new(
                            RenderWrap::new()
                                .with_direction(direction)
                                .with_text_direction(text_direction)
                                .with_vertical_direction(vertical_direction)
                                .with_alignment(alignment)
                                .with_run_alignment(run_alignment)
                                .with_cross_axis_alignment(cross_alignment)
                                .with_spacing(3.5)
                                .with_run_spacing(4.25),
                        ))
                        .label("wrap");
                        for (idx, &label) in cell_labels.iter().enumerate() {
                            let size = child_size(idx, horizontal);
                            let child = if force_scan && idx == WRAP_CHILDREN - 1 {
                                box_node(UndeclaredLeaf(size)).label(label)
                            } else {
                                box_node(RenderColoredBox::red(size.width, size.height))
                                    .label(label)
                            };
                            node = node.child(child);
                        }
                        let run = RenderTester::mount(node)
                            .with_size(if horizontal {
                                Size::new(140.0, 400.0)
                            } else {
                                Size::new(400.0, 140.0)
                            })
                            .run_layout();
                        let labels: Vec<(RenderId, String)> =
                            std::iter::once((run.id("wrap"), "wrap".into()))
                                .chain(cell_labels.iter().map(|l| (run.id(l), (*l).into())))
                                .collect();
                        (run, labels)
                    };

                    let (searched, searched_labels) = build(false);
                    let (scanned, scanned_labels) = build(true);

                    let mut max_rects_read = 0_u64;
                    for &label in cell_labels {
                        let id = searched.id(label);
                        let offset = searched.offset(id);
                        let size = searched.box_geometry(id);
                        let xs = [
                            offset.dx - 0.25,
                            offset.dx,
                            offset.dx + size.width * 0.5,
                            (offset.dx + size.width).next_down(),
                            offset.dx + size.width,
                        ];
                        let ys = [
                            offset.dy,
                            offset.dy + size.height * 0.5,
                            (offset.dy + size.height).next_down(),
                        ];
                        for x in xs {
                            for y in ys {
                                let got = named_path(&searched, &searched_labels, x, y);
                                let expected = named_path(&scanned, &scanned_labels, x, y);
                                assert_eq!(
                                    got, expected,
                                    "dir={direction:?}, td={text_direction:?}, vd={vertical_direction:?}, align={alignment:?}, run_align={run_alignment:?}, cell={label}, point=({x}, {y}) disagreed with linear scan"
                                );
                                let counts = probes_at(searched.owner(), x, y);
                                assert!(
                                    counts.hit_test_nodes_visited <= 2,
                                    "dir={direction:?}, td={text_direction:?}, vd={vertical_direction:?}, cell={label}, point=({x}, {y}): visited {} nodes (expected <= 2)",
                                    counts.hit_test_nodes_visited,
                                );
                                assert!(
                                    counts.hit_test_child_rects_read <= MOST_WRAP_RECTS_READ,
                                    "dir={direction:?}, cell={label}, point=({x}, {y}): read {} rects (expected <= {MOST_WRAP_RECTS_READ})",
                                    counts.hit_test_child_rects_read,
                                );
                                max_rects_read =
                                    max_rects_read.max(counts.hit_test_child_rects_read);
                            }
                        }
                    }
                    assert!(
                        max_rects_read > 0,
                        "dir={direction:?}, td={text_direction:?}, vd={vertical_direction:?}: search must have read child rects instead of scanning"
                    );
                }
            }
        }
    }

    // Overflow indicator with max_runs: the indicator and shown children are hit, hidden children
    // are not.
    let ind_run = RenderTester::mount(
        box_node(Mounted::new(
            RenderWrap::new()
                .with_max_runs(std::num::NonZeroUsize::new(1))
                .with_indicator(true),
        ))
        .label("wrap")
        .child(box_node(RenderColoredBox::red(30.0, 20.0)).label("c0"))
        .child(box_node(RenderColoredBox::red(30.0, 20.0)).label("c1"))
        .child(box_node(RenderColoredBox::red(30.0, 20.0)).label("c2"))
        .child(box_node(RenderColoredBox::green(20.0, 20.0)).label("ind")),
    )
    .with_size(Size::new(60.0, 40.0))
    .run_layout();
    assert_eq!(
        ind_run.hit_first(10.0, 10.0),
        Some(ind_run.id("c0")),
        "shown child c0 is hit"
    );
    assert_eq!(
        ind_run.hit_first(40.0, 10.0),
        Some(ind_run.id("ind")),
        "overflow indicator is hit in the remaining room of run 0"
    );

    // Fallback: a child shifted into an earlier run by RenderTransform is still hit.
    let shifted_run = RenderTester::mount(
        box_node(Mounted::new(RenderWrap::new()))
            .label("wrap")
            .child(box_node(RenderColoredBox::red(60.0, 20.0)).label("first"))
            .child(
                box_node(Mounted::new(RenderTransform::new(Matrix4::translation(
                    0.0, -15.0, 0.0,
                ))))
                .child(box_node(RenderColoredBox::green(60.0, 20.0)).label("shifted")),
            ),
    )
    .with_size(Size::new(80.0, 60.0))
    .run_layout();
    assert_eq!(
        shifted_run.hit_first(10.0, 10.0),
        Some(shifted_run.id("shifted")),
        "shifted child from run 1 moved into run 0 must be hit on top of first"
    );

    // A Column of RenderWraps searches its wraps because RenderWrap declares
    // HIT_TEST_STAYS_IN_SIZE.
    let mut col = box_node(Mounted::new(RenderFlex::column())).label("col");
    for i in 0..12 {
        col = col.child(
            box_node(Mounted::new(RenderWrap::new()))
                .label(LABELS[i])
                .child(box_node(RenderColoredBox::red(40.0, 10.0)).label(LABELS[12 + i])),
        );
    }
    let col_run = RenderTester::mount(col)
        .with_size(Size::new(40.0, 120.0))
        .run_layout();
    let counts = probes_at(col_run.owner(), 10.0, 5.0);
    assert!(
        counts.hit_test_nodes_visited <= 3,
        "Column -> RenderWrap -> child should visit <= 3 nodes, got {}",
        counts.hit_test_nodes_visited
    );
}

/// A search of a wrap's runs finds the child that testing each one finds, whatever the runs are:
/// children without an extent along or across them, hidden ones, an indicator that ends the last run,
/// a wrap that overflows, and every direction and alignment.
#[test]
fn a_wrap_of_any_runs_finds_the_child_that_a_scan_finds() {
    use flui_foundation::geometry::Axis;

    let mut seed = 0x9E37_79B9_u32;
    let mut below = |most: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed % most
    };
    let alignments = [
        WrapAlignment::Start,
        WrapAlignment::End,
        WrapAlignment::Center,
        WrapAlignment::SpaceBetween,
        WrapAlignment::SpaceAround,
        WrapAlignment::SpaceEvenly,
    ];
    let across = [
        WrapCrossAlignment::Start,
        WrapCrossAlignment::End,
        WrapCrossAlignment::Center,
    ];
    let mut searched = 0;
    for case in 0..400 {
        let mut extent = || match below(6) {
            0 => 0.0,
            _ => 5.0 + f64::from(below(300)) / 10.0,
        };
        let sizes: Vec<Size> = std::iter::repeat_with(|| Size::new(extent(), extent()))
            .take(1 + case % 30)
            .collect();
        let mut one_of = |count: usize| below(count as u32) as usize;
        let wrap = RenderWrap::new()
            .with_direction([Axis::Horizontal, Axis::Vertical][one_of(2)])
            .with_text_direction([TextDirection::Ltr, TextDirection::Rtl][one_of(2)])
            .with_vertical_direction([VerticalDirection::Down, VerticalDirection::Up][one_of(2)])
            .with_alignment(alignments[one_of(6)])
            .with_run_alignment(alignments[one_of(6)])
            .with_cross_axis_alignment(across[one_of(3)])
            .with_spacing([0.0, 0.1, 3.5][one_of(3)])
            .with_run_spacing([0.0, 0.1, 4.25][one_of(3)])
            .with_max_runs(std::num::NonZeroUsize::new(one_of(5)))
            .with_indicator(one_of(2) == 0);
        let room = BoxConstraints::loose(Size::new(
            60.0 + one_of(80) as f64,
            60.0 + one_of(80) as f64,
        ));
        let mount = |is_scanned: bool| {
            let children = sizes.iter().map(|&size| {
                if is_scanned {
                    box_node(UndeclaredLeaf(size))
                } else {
                    box_node(RenderColoredBox::red(size.width, size.height))
                }
            });
            RenderTester::mount(
                box_node(Mounted::new(wrap.clone()))
                    .label("wrap")
                    .children(children),
            )
            .with_constraints(room)
            .run_layout()
        };
        let (search, scan) = (mount(false), mount(true));
        // The slots hit, the topmost first.
        let hit = |run: &LayoutRun, x: f64, y: f64| -> Vec<usize> {
            let tree = run.owner().render_tree();
            let children = tree.get(run.id("wrap")).expect("it is mounted").children();
            run.hit(x, y)
                .into_iter()
                .filter_map(|id| children.iter().position(|&child| child == id))
                .collect()
        };
        let slots = search
            .owner()
            .render_tree()
            .get(search.id("wrap"))
            .expect("it is mounted")
            .children()
            .to_vec();
        for &child in &slots {
            let (at, size) = (search.offset(child), search.box_geometry(child));
            for x in [at.dx, at.dx + size.width / 2.0, at.dx + size.width] {
                for y in [at.dy, at.dy + size.height / 2.0, at.dy + size.height] {
                    for (x, y) in [(x, y), (x.next_down(), y), (x, y.next_down())] {
                        assert_eq!(
                            hit(&search, x, y),
                            hit(&scan, x, y),
                            "case {case} at ({x}, {y}): {wrap:?} over {sizes:?}"
                        );
                    }
                }
            }
        }
        let size = search.box_geometry(search.id("wrap"));
        let reads = probes_at(search.owner(), size.width / 2.0, size.height / 2.0)
            .hit_test_child_rects_read;
        searched += usize::from(reads > 0);
    }
    assert!(searched > 300, "premise: the search ran: {searched}");
}

/// A `RenderGrid` whose children stay in their cells, have single-row spans in row-major order,
/// and all declare `HIT_TEST_STAYS_IN_SIZE` finds the child under a point by binary-searching
/// its committed row intervals and then binary-searching each candidate row along the horizontal
/// axis, entering at most the grid and one child per hit test. Compares against a twin forced to
/// scan across `Ltr`/`Rtl`, alignments, gaps, fractional tracks, empty tracks, and column spans,
/// and pins fallbacks for multi-row spans, alignment beyond `-1..=1`, and a shifted
/// `RenderTransform` child.
#[test]
fn harness_grid_hit_search_matches_the_linear_scan() {
    use flui_painting::{Alignment, AlignmentDirectional, AlignmentGeometry};

    const ROWS: usize = 8;
    const COLS: usize = 6;
    // At most 2 non-empty rows (+ 1 empty) * (2 endpoints + 3 binary search steps + 3 read-back) = 24.
    const MOST_GRID_RECTS_READ: u64 = 24;

    let columns = || {
        vec![
            TrackSize::Fixed(17.25),
            TrackSize::Fixed(0.0),
            TrackSize::Fixed(23.75),
            TrackSize::Fixed(11.5),
            TrackSize::Fixed(19.0),
            TrackSize::Fixed(13.5),
        ]
    };
    let rows = || {
        (0..ROWS)
            .map(|r| {
                if r == 3 {
                    TrackSize::Fixed(0.0)
                } else {
                    TrackSize::Fixed(11.0 + f64::from((r * 5) as u32 % 13) + 0.25)
                }
            })
            .collect::<Vec<_>>()
    };

    for text_direction in [TextDirection::Ltr, TextDirection::Rtl] {
        for alignment in [
            AlignmentGeometry::Directional(AlignmentDirectional::TOP_START),
            AlignmentGeometry::Absolute(Alignment::CENTER),
            AlignmentGeometry::Directional(AlignmentDirectional::BOTTOM_END),
        ] {
            let cell_labels = &LABELS[..ROWS * COLS];
            let build = |force_scan: bool| {
                let mut node = box_node(
                    RenderGrid::new()
                        .with_columns(columns())
                        .with_rows(rows())
                        .with_column_gap(3.25)
                        .with_row_gap(4.5)
                        .with_text_direction(text_direction)
                        .with_alignment(alignment),
                )
                .label("grid");
                for (idx, &label) in cell_labels.iter().enumerate() {
                    let row = idx / COLS;
                    let col = idx % COLS;
                    let w = if col == 1 { 0.0 } else { 8.0 };
                    let h = if row == 3 { 0.0 } else { 7.0 };
                    let child = if force_scan && idx == ROWS * COLS - 1 {
                        box_node(UndeclaredLeaf(Size::new(w, h))).label(label)
                    } else {
                        box_node(RenderColoredBox::red(w, h)).label(label)
                    };
                    node = node.child(child);
                }
                let run = RenderTester::mount(node)
                    .with_constraints(BoxConstraints::loose(Size::new(200.0, 2000.0)))
                    .run_layout();
                let labels: Vec<(RenderId, String)> =
                    std::iter::once((run.id("grid"), "grid".into()))
                        .chain(cell_labels.iter().map(|l| (run.id(l), (*l).into())))
                        .collect();
                (run, labels)
            };

            let (searched, searched_labels) = build(false);
            let (scanned, scanned_labels) = build(true);

            let mut max_rects_read = 0_u64;
            for &label in cell_labels {
                let id = searched.id(label);
                let offset = searched.offset(id);
                let size = searched.box_geometry(id);
                let xs = [
                    offset.dx - 0.25,
                    offset.dx,
                    offset.dx + size.width * 0.5,
                    (offset.dx + size.width).next_down(),
                    offset.dx + size.width,
                ];
                let ys = [
                    offset.dy,
                    offset.dy + size.height * 0.5,
                    (offset.dy + size.height).next_down(),
                ];
                for x in xs {
                    for y in ys {
                        let got = named_path(&searched, &searched_labels, x, y);
                        let expected = named_path(&scanned, &scanned_labels, x, y);
                        assert_eq!(
                            got, expected,
                            "dir={text_direction:?}, align={alignment:?}, cell={label}, point=({x}, {y}) disagreed with linear scan"
                        );
                        let counts = probes_at(searched.owner(), x, y);
                        assert!(
                            counts.hit_test_nodes_visited <= 2,
                            "dir={text_direction:?}, align={alignment:?}, cell={label}, point=({x}, {y}): visited {} nodes (expected <= 2)",
                            counts.hit_test_nodes_visited,
                        );
                        assert!(
                            counts.hit_test_child_rects_read <= MOST_GRID_RECTS_READ,
                            "dir={text_direction:?}, align={alignment:?}, cell={label}, point=({x}, {y}): read {} rects (expected <= {MOST_GRID_RECTS_READ})",
                            counts.hit_test_child_rects_read,
                        );
                        max_rects_read = max_rects_read.max(counts.hit_test_child_rects_read);
                    }
                }
            }
            assert!(
                max_rects_read > 0,
                "dir={text_direction:?}, align={alignment:?}: search must have read child rects instead of scanning"
            );
        }
    }

    // Fallback: multi-row span falls back to scanning and hits the spanning child in row 1.
    let mut span_run = RenderTester::mount(
        box_node(
            RenderGrid::new()
                .with_columns(vec![TrackSize::Fixed(40.0), TrackSize::Fixed(40.0)])
                .with_rows(vec![TrackSize::Fixed(20.0), TrackSize::Fixed(20.0)]),
        )
        .label("grid")
        .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("tall"))
        .child(box_node(RenderColoredBox::green(40.0, 20.0)).label("r0c1"))
        .child(box_node(RenderColoredBox::green(40.0, 20.0)).label("r1c1")),
    )
    .with_size(Size::new(80.0, 40.0))
    .run_layout();
    let tall = span_run.id("tall");
    span_run.owner_mut().update_parent_data(tall, |slot| {
        slot.set(Box::new(GridParentData::new().row_span(2)));
        flui_rendering::RenderUpdateImpact::LAYOUT
    });
    span_run.relayout();
    assert_eq!(
        span_run.hit_first(10.0, 30.0),
        Some(tall),
        "multi-row spanning child must be hit in its second row"
    );

    // Fallback: alignment beyond -1..=1 protrudes into an earlier cell and must still be hit.
    let mut protruded_run = RenderTester::mount(
        box_node(
            RenderGrid::new()
                .with_columns(vec![TrackSize::Fixed(40.0), TrackSize::Fixed(40.0)])
                .with_rows(vec![TrackSize::Fixed(20.0)]),
        )
        .label("grid")
        .child(box_node(RenderColoredBox::red(40.0, 20.0)).label("left"))
        .child(box_node(RenderColoredBox::green(20.0, 20.0)).label("protruded")),
    )
    .with_size(Size::new(80.0, 20.0))
    .run_layout();
    let protruded = protruded_run.id("protruded");
    protruded_run
        .owner_mut()
        .update_parent_data(protruded, |slot| {
            slot.set(Box::new(GridParentData::new().alignment(
                AlignmentGeometry::Absolute(Alignment::new(-3.0, 0.0)),
            )));
            flui_rendering::RenderUpdateImpact::LAYOUT
        });
    protruded_run.relayout();
    assert_eq!(
        protruded_run.hit_first(25.0, 10.0),
        Some(protruded),
        "child aligned past its cell's left edge must be hit over the earlier cell"
    );

    // Fallback: a child shifted into an earlier row by RenderTransform is still hit.
    let shifted_run = RenderTester::mount(
        box_node(
            RenderGrid::new()
                .with_columns(vec![TrackSize::Fixed(40.0)])
                .with_rows(vec![TrackSize::Fixed(20.0), TrackSize::Fixed(20.0)]),
        )
        .label("grid")
        .child(box_node(RenderColoredBox::red(40.0, 20.0)).label("r0"))
        .child(
            box_node(Mounted::new(RenderTransform::new(Matrix4::translation(
                0.0, -15.0, 0.0,
            ))))
            .child(box_node(RenderColoredBox::green(40.0, 20.0)).label("shifted")),
        ),
    )
    .with_size(Size::new(40.0, 40.0))
    .run_layout();
    assert_eq!(
        shifted_run.hit_first(10.0, 10.0),
        Some(shifted_run.id("shifted")),
        "shifted child from row 1 moved into row 0 must be hit on top of r0"
    );

    // A Column of RenderGrids searches its grids because RenderGrid declares
    // HIT_TEST_STAYS_IN_SIZE.
    let mut col = box_node(Mounted::new(RenderFlex::column())).label("col");
    for i in 0..12 {
        col = col.child(
            box_node(
                RenderGrid::new()
                    .with_columns(vec![TrackSize::Fixed(40.0)])
                    .with_rows(vec![TrackSize::Fixed(10.0)]),
            )
            .label(LABELS[i])
            .child(box_node(RenderColoredBox::red(40.0, 10.0)).label(LABELS[12 + i])),
        );
    }
    let col_run = RenderTester::mount(col)
        .with_size(Size::new(40.0, 120.0))
        .run_layout();
    let counts = probes_at(col_run.owner(), 10.0, 5.0);
    assert!(
        counts.hit_test_nodes_visited <= 3,
        "Column -> RenderGrid -> child should visit <= 3 nodes, got {}",
        counts.hit_test_nodes_visited
    );
}

/// The boxes that can be hit outside their own size, or that test a child before their size: a
/// parent holding one tests its children one by one.
const HIT_OUTSIDE_THEIR_SIZE: [&str; 10] = [
    // A paint transform that hits follow.
    "RenderAnimatedTransform",
    "RenderContainer",
    "RenderFractionalTranslation",
    "RenderSpace3d",
    "RenderTransform",
    // The leader's place, resolved by the last composite.
    "RenderFollowerLayer",
    // An area wider than the box.
    "RenderHitSlop",
    // The child is tested first, wherever it lies.
    "RenderFirstThatFits",
    "RenderSubtreeAnchor",
    "RenderTapRegion",
];

/// The name of a node's type, without its parameters.
fn kind_of(node: &RenderNode) -> &'static str {
    let kind = match (node.as_box(), node.as_sliver()) {
        (Some(entry), _) => entry.render_object().kind(),
        (None, Some(entry)) => entry.render_object().kind(),
        (None, None) => unreachable!("a node is a box or a sliver"),
    };
    kind.split('<').next().unwrap_or(kind)
}

/// Every other box declares `HIT_TEST_STAYS_IN_SIZE`: one that does not costs each parent it
/// stands in the search of its children's rects, and nothing else reports it.
///
/// Fails if a box that misses outside its size does not declare it, or one of the list does.
#[test]
fn each_box_says_whether_it_is_hit_outside_its_size() {
    let [constraints, _] = constraints();
    let mut undeclared = Vec::new();
    for (name, tree) in ROWS {
        let run = RenderTester::mount(tree())
            .with_constraints(constraints)
            .run_layout();
        let node = run
            .owner()
            .render_tree()
            .nodes()
            .find(|node| kind_of(node) == *name)
            .unwrap_or_else(|| panic!("the row of {name} holds a node of that type"));
        if node
            .as_box()
            .is_some_and(|entry| !entry.render_object().hit_test_stays_in_size())
        {
            undeclared.push(*name);
        }
    }
    undeclared.sort_unstable();
    let mut expected = HIT_OUTSIDE_THEIR_SIZE.to_vec();
    expected.sort_unstable();
    assert_eq!(undeclared, expected);
}
