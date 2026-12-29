//! How much of a node a pointer reaches once every viewport above has scrolled it into view.

use flui_foundation::geometry::{Matrix4, Rect, Size};
use flui_objects::RenderTransform;
use flui_rendering::testing::{Probe, TreeNode, box_node};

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
    box_node(RenderTransform::new(Matrix4::translation(x, y, 0.0))).child(child)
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
            box_node(RenderTransform::new(turned)).child(list(50.0, at(30.0, 45.0, target()))),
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
        let to_window = (owner.transform_to(id, run.id("root"))).expect("it is laid out");
        let rect = to_window.transform_rect(&Rect::from_ltrb(0.0, 0.0, 40.0, 40.0));
        let shown = owner.revealed_size(id, rect).expect("it is presented");
        let wanted = Size::new(width, height);
        assert!(
            (shown.width - width).abs() < 1e-9 && (shown.height - height).abs() < 1e-9,
            "{name}: {shown:?}, not {wanted:?}"
        );
    }
}
