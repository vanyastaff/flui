//! A box under two transforms that each turn it out of the plane: what the pipeline answers of
//! its place is where it is drawn. Each layer is drawn on the plane of the one around it, so two
//! turns of 45° about Y show the box at half its width, where the product of the two matrices, a
//! turn of 90°, leaves none of it (ADR-0437).

use std::rc::Rc;

use flui_foundation::geometry::{Matrix4, Offset, Point, Rect, Size};
use flui_objects::{RenderColoredBox, RenderFlow, RenderTransform};
use flui_painting::styling::Color;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::delegates::{FlowDelegate, FlowPaintingContext};
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{FrameRun, Probe, TreeNode, box_node, inspect};

use crate::kept_semantics::{page, published};
use crate::semantics_assembly::SemanticsContainer;

const CARD: Color = Color::RED;

/// Turns its child by 45° about Y: a matrix of the object itself, or one it paints the child
/// through.
type Turn = fn(TreeNode) -> TreeNode;

const TURNS: [(&str, Turn); 2] = [
    ("its own", |child| {
        box_node(Mounted::new(RenderTransform::new(turn()))).child(child)
    }),
    ("a child's", |child| {
        box_node(RenderFlow::new(Rc::new(Turned))).child(child)
    }),
];

fn turn() -> Matrix4 {
    Matrix4::rotation_y(std::f64::consts::FRAC_PI_4)
}

/// Paints each child turned.
#[derive(Debug)]
struct Turned;

impl FlowDelegate for Turned {
    fn size(&self, constraints: BoxConstraints) -> Size {
        constraints.biggest()
    }

    fn constraints_for_child(&self, _index: usize, constraints: BoxConstraints) -> BoxConstraints {
        BoxConstraints::loose(constraints.biggest())
    }

    fn paint_children(&self, ctx: &mut FlowPaintingContext<'_, '_>) {
        for index in 0..ctx.child_count() {
            ctx.paint_child(index, turn());
        }
    }

    fn should_relayout(&self, _old: &dyn FlowDelegate) -> bool {
        false
    }

    fn should_repaint(&self, _old: &dyn FlowDelegate) -> bool {
        true
    }
}

/// A 20 px card 100 px right of the axis of two turns, one inside the other.
fn turned_twice(turned: Turn) -> FrameRun {
    let card = box_node(
        SemanticsContainer::default()
            .with_boundary()
            .with_side(20.0),
    )
    .label("card")
    .child(box_node(RenderColoredBox::red(20.0, 20.0)));
    let placed = box_node(SemanticsContainer::default().with_child_offset(100.0, 40.0)).child(card);
    page([turned(turned(placed))])
}

/// Where it is drawn: x at half, y as it is.
fn drawn() -> Rect<f64> {
    Rect::from_ltrb(50.0, 40.0, 60.0, 60.0)
}

#[track_caller]
fn assert_near(read: Rect<f64>, case: &str, what: &str) {
    let near = [
        (read.left(), drawn().left()),
        (read.top(), drawn().top()),
        (read.right(), drawn().right()),
        (read.bottom(), drawn().bottom()),
    ]
    .iter()
    .all(|(read, drawn)| (read - drawn).abs() < 1e-9);
    assert!(
        near,
        "{case}, {what}: {read:?}, and it is drawn at {:?}",
        drawn()
    );
}

/// The mapping of coordinate queries, the placement an inspector outlines and the rect a screen
/// reader does agree with the drawing.
#[test]
fn a_box_under_two_turns_is_answered_where_it_is_drawn() {
    for (case, turned) in TURNS {
        let run = turned_twice(turned);
        let owner = run.owner();
        let (root, card) = (run.id("root"), run.id("card"));
        let local = Rect::from_origin_size(Point::ZERO, Size::new(20.0, 20.0));

        let painted = run.draw_list().rects_of(CARD);
        let [painted] = painted.as_slice() else {
            panic!("{case}: the card is drawn once: {painted:?}");
        };
        assert_near(*painted, case, "the draw list");

        let to_root = owner
            .transform_to(card, root)
            .expect("the root is above it");
        assert_near(to_root.transform_rect(&local), case, "transform_to");
        let placement = owner.presented_placement(card).expect("it is presented");
        assert_near(
            placement.transform.transform_rect(&local),
            case,
            "presented_placement",
        );
        let nodes = owner.presented_nodes(flui_layer::TrackTime::REST);
        let node = nodes
            .iter()
            .find(|node| node.id == card)
            .expect("it is presented");
        assert_near(node.rect, case, "presented_nodes");
        let (_, announced) = published(&run, "card");
        assert_near(announced, case, "semantics");
    }
}

/// The transform a hit records takes the pointer to the point of the box drawn under it, which a
/// gesture there reads as its local position.
#[test]
fn a_hit_under_two_turns_reads_the_point_drawn_there() {
    for (case, turned) in TURNS {
        let run = turned_twice(turned);
        let card = run.id("card");
        let (x, y) = (52.5, 44.0);
        let path = run.hit_with_transforms(x, y);
        let (_, transform) = path
            .iter()
            .find(|(id, _)| *id == card)
            .unwrap_or_else(|| panic!("{case}: the card is under the pointer"));
        let local = inspect::localize_hit_point(transform.expect("a recorded transform"), x, y)
            .expect("an invertible transform");
        let expected = Offset::new(5.0, 4.0);
        assert!(
            (local.dx - expected.dx).abs() < 1e-9 && (local.dy - expected.dy).abs() < 1e-9,
            "{case}: {local:?}, not {expected:?}"
        );
    }
}
