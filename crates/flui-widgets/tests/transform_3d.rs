//! `Transform3d`: a card turned in perspective keeps its live subtree, so a pointer reaches the
//! button and the field where they are drawn (ADR-0436 §1).
//!
//! The screen points are projected through the matrix the pipeline composed for the button
//! (`RenderGeometry::to_window`), not through the widget's own `matrix`, so a hit walk that
//! inverted another matrix than the one painted would miss them.

use std::cell::Cell;
use std::f64::consts::PI;
use std::rc::Rc;

use flui_foundation::geometry::{Matrix4, Size};
use flui_interaction::focus::FocusNode;
use flui_objects::{RenderEditable, RenderInteractive};
use flui_protocol::geometry::LogicalPoint;
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{Tester, find};
use flui_widgets::{
    Center, EditableText, Positioned, RawButton, Semantics, SizedBox, Stack, Text,
    TextEditingController, Transform3d,
};

/// The card: a 300 × 200 stack with a 120 × 48 button at (20, 20) and a 260 × 48 field at
/// (20, 110), turned by `turn` about Y under a camera 800 px away, centred in a 640 × 480 window.
fn mount(turn: f64, presses: &Rc<Cell<u32>>) -> (Tester, TextEditingController, Rc<FocusNode>) {
    let controller = TextEditingController::with_text("");
    let focus = FocusNode::with_debug_label("card field");
    let count = Rc::clone(presses);
    let card = Stack::new((
        Positioned::new(
            RawButton::new(Text::new("Press")).on_pressed(move |_ctx| count.set(count.get() + 1)),
        )
        .left(20.0)
        .top(20.0)
        .width(120.0)
        .height(48.0),
        Positioned::new(
            Semantics::new()
                .label("Field")
                .child(EditableText::new(controller.clone(), Rc::clone(&focus))),
        )
        .left(20.0)
        .top(110.0)
        .width(260.0)
        .height(48.0),
    ));
    let t = Tester::mount(
        Constrain::tight(Size::new(640.0, 480.0)).child(
            Center::new().child(
                SizedBox::new(300.0, 200.0).child(
                    Transform3d::new()
                        .rotation_y(turn)
                        .perspective(800.0)
                        .child(card),
                ),
            ),
        ),
    );
    (t, controller, focus)
}

/// A local point of the plane `to_window` maps, projected into the window.
fn project(to_window: &Matrix4, x: f64, y: f64) -> (f64, f64) {
    to_window
        .project_plane_point(x, y)
        .expect("the card stands in front of the camera")
}

/// The button's matrix into the window and its size, as the pipeline composed them.
fn button(t: &mut Tester) -> (Matrix4, Size) {
    let geometry = t
        .frame()
        .geometry::<Mounted<RenderInteractive>>(&find::button("Press"))
        .expect("one interactive node forms the button");
    (
        geometry.to_window.expect("the button is laid out"),
        geometry.size.expect("the button is a laid-out box"),
    )
}

fn click(t: &mut Tester, (x, y): (f64, f64)) {
    t.perform(
        &Gesture::new()
            .pointer(Pointer::mouse(LogicalPoint::new(x, y)).down().up())
            .build(),
    );
}

/// The window point `distance` logical pixels from the projected vertical edge of the button
/// at local `x`, toward the side its local `outward` direction (+1 or -1 along x) projects to;
/// a negative `distance` stands inside.
fn beside_edge(to_window: &Matrix4, size: Size, x: f64, outward: f64, distance: f64) -> (f64, f64) {
    let middle = project(to_window, x, size.height / 2.0);
    let top = project(to_window, x, 0.0);
    let bottom = project(to_window, x, size.height);
    let along = (bottom.0 - top.0, bottom.1 - top.1);
    let length = along.0.hypot(along.1);
    let mut normal = (along.1 / length, -along.0 / length);
    let toward = project(to_window, x + outward, size.height / 2.0);
    if normal.0 * (toward.0 - middle.0) + normal.1 * (toward.1 - middle.1) < 0.0 {
        normal = (-normal.0, -normal.1);
    }
    (
        middle.0 + normal.0 * distance,
        middle.1 + normal.1 * distance,
    )
}

/// Turned 55° about Y under a camera 800 px away, the button is pressed where its centre is
/// drawn, and a click stands on the button 0.4 px inside each projected vertical edge and off it
/// 0.6 px and 1 px outside: the inverse mapping errs by less than half a logical pixel. The
/// field takes focus from a click where it is drawn and receives the committed text.
#[test]
fn a_turned_card_is_hit_where_its_live_children_are_drawn() {
    let presses = Rc::new(Cell::new(0));
    let (mut t, controller, focus) = mount(55.0_f64.to_radians(), &presses);

    assert!(
        t.frame()
            .transforms()
            .iter()
            .any(|matrix| matrix.m[11] != 0.0),
        "the card is painted under a transform layer with a perspective row: {:?}",
        t.frame().transforms()
    );
    let (to_window, size) = button(&mut t);
    let near = project(&to_window, 0.0, 0.0).1 - project(&to_window, 0.0, size.height).1;
    let far =
        project(&to_window, size.width, 0.0).1 - project(&to_window, size.width, size.height).1;
    assert!(
        (near.abs() - far.abs()).abs() > 1.0,
        "the edge turned away is drawn shorter than the edge turned near: {near} against {far}"
    );

    click(
        &mut t,
        project(&to_window, size.width / 2.0, size.height / 2.0),
    );
    assert_eq!(
        presses.get(),
        1,
        "a click on the drawn centre presses the button once"
    );

    for (x, outward) in [(size.width, 1.0), (0.0, -1.0)] {
        let before = presses.get();
        click(&mut t, beside_edge(&to_window, size, x, outward, -0.4));
        assert_eq!(
            presses.get(),
            before + 1,
            "0.4 px inside the drawn edge at local x = {x} is the button"
        );
        click(&mut t, beside_edge(&to_window, size, x, outward, 0.6));
        click(&mut t, beside_edge(&to_window, size, x, outward, 1.0));
        assert_eq!(
            presses.get(),
            before + 1,
            "0.6 px and 1 px outside the drawn edge at local x = {x} miss the button"
        );
    }

    let field = t
        .frame()
        .only::<RenderEditable>()
        .expect("the card holds one field");
    let field_to_window = field.to_window.expect("the field is laid out");
    let field_size = field.size.expect("the field is a laid-out box");
    click(
        &mut t,
        project(
            &field_to_window,
            field_size.width / 2.0,
            field_size.height / 2.0,
        ),
    );
    assert!(
        focus.has_focus(),
        "a click where the field is drawn focuses it"
    );
    t.perform(&Gesture::new().text("tilted").build());
    assert_eq!(controller.text(), "tilted");
    t.finish();
}

/// Turned 160° about Y, the card shows its back, mirrored: a click where the button's centre is
/// drawn still presses it (`backface-visibility: visible`).
#[test]
fn a_card_turned_past_a_quarter_turn_is_hit_on_its_mirrored_back() {
    let presses = Rc::new(Cell::new(0));
    let (mut t, _controller, _focus) = mount(PI * 160.0 / 180.0, &presses);
    let (to_window, size) = button(&mut t);
    let left = project(&to_window, 0.0, size.height / 2.0).0;
    let right = project(&to_window, size.width, size.height / 2.0).0;
    assert!(
        left > right,
        "the back is mirrored: the button's left edge is drawn to the right"
    );
    click(
        &mut t,
        project(&to_window, size.width / 2.0, size.height / 2.0),
    );
    assert_eq!(presses.get(), 1);
    t.finish();
}
