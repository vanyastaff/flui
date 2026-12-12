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
    CrossAxisAlignment, MainAxisAlignment, MainAxisSize, RenderColoredBox, RenderContainer,
    RenderFlex, RenderFractionalTranslation, RenderHitSlop, RenderPadding, RenderTransform,
    TranslationFraction, VerticalDirection,
};
use flui_rendering::RenderResult;
use flui_rendering::context::{BoxLayoutContext, PaintContext};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::testing::{LayoutRun, Probe, RenderTester, TreeNode, box_node};
use flui_rendering::traits::RenderBox;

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

/// The nodes one mouse hit test at `(x, y)` enters.
fn nodes_visited(owner: &PipelineOwner, x: f64, y: f64) -> u64 {
    let before = owner.probes();
    let mut result = HitTestResult::new();
    owner.hit_test(Offset::new(x, y), PointerKind::Mouse, &mut result);
    owner.probes().since(before).hit_test_nodes_visited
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

/// The children's labels, `c0` to `c49`.
const LABELS: [&str; CHILDREN] = [
    "c0", "c1", "c2", "c3", "c4", "c5", "c6", "c7", "c8", "c9", "c10", "c11", "c12", "c13", "c14",
    "c15", "c16", "c17", "c18", "c19", "c20", "c21", "c22", "c23", "c24", "c25", "c26", "c27",
    "c28", "c29", "c30", "c31", "c32", "c33", "c34", "c35", "c36", "c37", "c38", "c39", "c40",
    "c41", "c42", "c43", "c44", "c45", "c46", "c47", "c48", "c49",
];
const MAIN: f64 = 1000.0;
const CROSS: f64 = 80.0;

/// Child `index`'s size: main extents of 0 to 11 (zero for every twelfth child), cross extents
/// of 10 to 39, laid out along `horizontal` or not.
fn child_size(index: usize, horizontal: bool) -> Size {
    let main = ((index * 7) % 12) as f64;
    let cross = 10.0 + ((index * 5) % 30) as f64;
    if horizontal {
        Size::new(main, cross)
    } else {
        Size::new(cross, main)
    }
}

/// A flex of [`CHILDREN`] children labelled `c0`, `c1`, …; with `undeclared`, child 0 is an
/// [`UndeclaredLeaf`] of the same size, which turns the search off and changes nothing else.
fn flex_of_children(flex: RenderFlex, horizontal: bool, undeclared: bool) -> LayoutRun {
    let mut node: TreeNode = box_node(flex).label("flex");
    for (index, label) in LABELS.into_iter().enumerate() {
        let size = child_size(index, horizontal);
        let child = if undeclared && index == 0 {
            box_node(UndeclaredLeaf(size))
        } else {
            box_node(RenderColoredBox::red(size.width, size.height))
        };
        node = node.child(child.label(label));
    }
    let size = if horizontal {
        Size::new(MAIN, CROSS)
    } else {
        Size::new(CROSS, MAIN)
    };
    RenderTester::mount(node).with_size(size).run_layout()
}

fn labels_of(run: &LayoutRun) -> Vec<(RenderId, String)> {
    std::iter::once("flex".to_owned())
        .chain((0..CHILDREN).map(|index| format!("c{index}")))
        .map(|label| (run.id(&label), label))
        .collect()
}

/// On every axis, direction, alignment and spacing, a flex that searches its children's rects
/// hits what the same flex testing its children one by one hits, at the start, middle and end of
/// every child (zero-extent ones included) and just before each, across the cross axis; and it
/// enters at most one child per point, while the twin enters more.
///
/// Fails if the search picks a different child than the linear scan anywhere, misses an edge the
/// walk's half-open size test admits, or the twin did not fall back to the linear scan.
pub fn harness_flex_hit_search_matches_the_linear_scan() {
    let alignments = [
        MainAxisAlignment::Start,
        MainAxisAlignment::End,
        MainAxisAlignment::SpaceBetween,
    ];
    let mut configurations = 0;
    for horizontal in [true, false] {
        for text_direction in [TextDirection::Ltr, TextDirection::Rtl] {
            for vertical_direction in [VerticalDirection::Down, VerticalDirection::Up] {
                for alignment in alignments {
                    for spacing in [0.0, 8.0] {
                        let flex = || {
                            if horizontal {
                                RenderFlex::row()
                            } else {
                                RenderFlex::column()
                            }
                            .with_text_direction(text_direction)
                            .with_vertical_direction(vertical_direction)
                            .with_main_axis_alignment(alignment)
                            .with_spacing(spacing)
                        };
                        let context = format!(
                            "horizontal {horizontal}, {text_direction:?}, \
                             {vertical_direction:?}, {alignment:?}, spacing {spacing}"
                        );
                        let searched = flex_of_children(flex(), horizontal, false);
                        let linear = flex_of_children(flex(), horizontal, true);
                        assert_same_hits(&searched, &linear, horizontal, &context);
                        configurations += 1;
                    }
                }
            }
        }
    }
    assert_eq!(configurations, 48);
}

fn assert_same_hits(searched: &LayoutRun, linear: &LayoutRun, horizontal: bool, context: &str) {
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
        let mains = [
            start - 0.25,
            start,
            start + extent / 2.0,
            start + extent - 0.25,
            start + extent,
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
    points.extend([(-1.0, -1.0), (MAIN - 0.25, CROSS - 0.25), (MAIN, CROSS)]);

    let (mut searched_visits, mut linear_visits) = (0, 0);
    let mut hits = 0;
    for (x, y) in points {
        let expected = named_path(linear, &linear_labels, x, y);
        assert_eq!(
            named_path(searched, &searched_labels, x, y),
            expected,
            "{context}: at ({x}, {y})"
        );
        hits += usize::from(!expected.is_empty());
        let visits = nodes_visited(searched.owner(), x, y);
        assert!(
            visits <= 2,
            "{context}: at ({x}, {y}) the search entered {visits} nodes"
        );
        searched_visits += visits;
        linear_visits += nodes_visited(linear.owner(), x, y);
    }
    assert!(hits > CHILDREN, "{context}: the points hit children");
    assert!(
        linear_visits > 10 * searched_visits,
        "{context}: the twin tested its children one by one \
         ({linear_visits} visits against {searched_visits})"
    );
}

/// Negative spacing pulls each child back over the one before it, so the flex tests its children
/// one by one from the last: a point over all three, where the two later ones hit nothing, falls
/// through to the first. The search would stop at the two it reads first and miss it.
///
/// Fails if a flex with negative spacing searches its children's rects.
pub fn harness_flex_hit_with_negative_spacing_tests_every_child() {
    let mut run = RenderTester::mount(
        box_node(RenderFlex::row())
            .label("flex")
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("first"))
            .child(box_node(RenderPadding::all(20.0)).label("second"))
            .child(box_node(RenderPadding::all(20.0)).label("third")),
    )
    .with_size(Size::new(300.0, 80.0))
    .run_layout();
    assert_eq!(run.hit_first(35.0, 20.0), Some(run.id("first")), "premise");

    let flex = run.id("flex");
    run.update::<RenderFlex>(flex, |flex| {
        let _ = flex.update_layout_configuration(
            MainAxisAlignment::Start,
            MainAxisSize::Max,
            CrossAxisAlignment::Center,
            -30.0,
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
            box_node(RenderTransform::translate(-40.0, 0.0))
                .child(box_node(RenderColoredBox::green(40.0, 40.0)).label("target"))
        }),
        ("fractional translation", || {
            box_node(RenderFractionalTranslation::new(
                TranslationFraction::new(-1.0, 0.0),
                true,
            ))
            .child(box_node(RenderColoredBox::green(40.0, 40.0)).label("target"))
        }),
        ("hit slop", || {
            box_node(RenderHitSlop::new(EdgeInsets::only_left(40.0), 0.0))
                .child(box_node(RenderColoredBox::green(40.0, 40.0)).label("target"))
        }),
        ("container transform", || {
            box_node(RenderContainer::new().with_transform(Matrix4::translation(-40.0, 0.0, 0.0)))
                .child(box_node(RenderColoredBox::green(40.0, 40.0)).label("target"))
        }),
    ];
    for (name, mover) in movers {
        let run = RenderTester::mount(
            box_node(RenderFlex::row())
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
    let mut node = box_node(RenderFlex::row()).label("flex");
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
