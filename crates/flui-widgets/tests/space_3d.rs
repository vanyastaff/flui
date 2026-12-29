//! `Space3d` (ADR-0586): the planes are live widgets, a pointer reaches the nearest where it is drawn,
//! a hidden side is out of reach, and a turn paints one node.

use std::cell::Cell;
use std::f64::consts::PI;
use std::rc::Rc;

use flui_foundation::ValueKey;
use flui_foundation::geometry::{Matrix4, Size};
use flui_protocol::geometry::LogicalPoint;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{Tester, find};
use flui_view::prelude::*;
use flui_widgets::{Center, Plane3d, RawButton, SizedBox, Space3d, Text};

type Presses = Rc<Cell<u32>>;

fn side(name: &'static str, presses: &Presses) -> SizedBox {
    let count = Rc::clone(presses);
    let button = RawButton::new(Text::new(name)).on_pressed(move |_ctx| count.set(count.get() + 1));
    SizedBox::new(200.0, 120.0).child(button)
}

/// A card with a button on each side, turned.
fn card(presses: &[Presses; 2], turned: f64) -> Constrain {
    let front = Plane3d::new(side("Front", &presses[0])).hidden_from_behind();
    let back = Plane3d::new(side("Back", &presses[1]))
        .pose(Matrix4::rotation_y(PI))
        .hidden_from_behind();
    let space = Space3d::new([front, back])
        .perspective(800.0)
        .pose(Matrix4::rotation_y(turned));
    Constrain::tight(Size::new(640.0, 480.0)).child(Center::new().child(space))
}

fn buttons(t: &mut Tester, name: &str) -> usize {
    t.find_all(&find::button(name).all()).len()
}

fn click(t: &mut Tester) {
    let middle = LogicalPoint::new(320.0, 240.0);
    t.perform(
        &Gesture::new()
            .pointer(Pointer::mouse(middle).down().up())
            .build(),
    );
}

#[test]
fn a_card_with_two_sides_is_pressed_on_the_one_that_shows() {
    let presses: [Presses; 2] = Default::default();
    let mut t = Tester::mount(card(&presses, 0.4));
    let pressed = || presses.each_ref().map(|count| count.get());
    click(&mut t);
    assert_eq!(pressed(), [1, 0]);
    assert_eq!(buttons(&mut t, "Front"), 1);
    assert_eq!(buttons(&mut t, "Back"), 0, "it is not spoken");

    t.replace_root(card(&presses, PI - 0.4));
    click(&mut t);
    assert_eq!(pressed(), [1, 1]);
    assert_eq!(buttons(&mut t, "Front"), 0);
    assert_eq!(buttons(&mut t, "Back"), 1);
    t.finish();
}

#[test]
fn a_turn_of_a_space_paints_one_node() {
    let presses: [Presses; 2] = Default::default();
    let mut t = Tester::mount(card(&presses, 0.2));
    t.replace_root(card(&presses, 0.3));
    let made = t.frame().report().pipeline;
    assert_eq!((made.nodes_painted, made.nodes_laid_out), (1, 0));
    t.finish();
}

/// A widget with a key.
#[derive(Clone, Debug, StatelessView)]
struct Named {
    #[view(key)]
    key: ValueKey<&'static str>,
}

impl StatelessView for Named {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(200.0, 120.0)
    }
}

/// A plane with a key keeps its state as it moves in the list.
#[test]
fn a_plane_is_followed_by_the_key_of_its_child() {
    let space = |names: [&'static str; 2]| {
        let planes =
            names.map(|name| Plane3d::new(Named { key: ValueKey::new(name) }));
        Constrain::tight(Size::new(640.0, 480.0)).child(Center::new().child(Space3d::new(planes)))
    };
    let mut t = Tester::mount(space(["a", "b"]));
    t.replace_root(space(["b", "a"]));
    assert_eq!(t.frame().report().build.elements_built, 0);
    t.finish();
}
