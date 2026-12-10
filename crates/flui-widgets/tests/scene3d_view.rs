//! `Scene3dView`: a tap on a mesh reports that mesh, and a tap on the empty background reaches
//! what lies behind the view (ADR-0436 §2).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::{Matrix4, Size};
use flui_interaction::pointer::HitTestBehavior;
use flui_painting::scene3d::{
    Camera3d, Mesh3d, MeshInstance3d, PbrMaterial, PointLight3d, Scene3d, SceneHit,
};
use flui_painting::styling::Color;
use flui_protocol::geometry::LogicalPoint;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_widgets::{GestureDetector, Scene3dView, SizedBox, Stack};

/// A sphere to the left (instance 0) and a unit cube in the middle (instance 1), seen from four
/// units in front, lit by a point light: the corners of a square viewport show neither.
fn scene() -> Scene3d {
    Scene3d::new(Camera3d::perspective(
        [0.0, 0.0, 4.0],
        [0.0, 0.0, 0.0],
        std::f64::consts::FRAC_PI_4,
    ))
    .with_instance(MeshInstance3d::new(
        Mesh3d::uv_sphere(0.3, 16, 8),
        PbrMaterial::from_color(Color::RED, 0.4),
        Matrix4::translation(-1.2, 0.0, 0.0),
    ))
    .with_instance(MeshInstance3d::new(
        Mesh3d::cube(1.0),
        PbrMaterial::from_color(Color::BLUE, 0.5),
        Matrix4::rotation_y(0.4),
    ))
    .punctual_light(PointLight3d::new([2.0, 2.0, 3.0], [1.0, 1.0, 1.0], 20.0))
}

fn click(t: &mut Tester, x: f64, y: f64) {
    t.perform(
        &Gesture::new()
            .pointer(Pointer::mouse(LogicalPoint::new(x, y)).down().up())
            .build(),
    );
}

/// In a 400 × 400 window, a click on the middle reports the cube, instance 1, and does not reach
/// the detector behind the view; a click on the empty corner reports nothing and reaches it.
#[test]
fn a_tap_on_a_mesh_picks_it_and_a_tap_beside_it_reaches_behind() {
    let picks: Rc<RefCell<Vec<SceneHit>>> = Rc::new(RefCell::new(Vec::new()));
    let behind = Rc::new(Cell::new(0_u32));
    let picked = Rc::clone(&picks);
    let tapped = Rc::clone(&behind);
    let mut t = Tester::mount(
        Constrain::tight(Size::new(400.0, 400.0)).child(Stack::new((
            GestureDetector::new()
                .behavior(HitTestBehavior::Opaque)
                .on_tap(move |_ctx| tapped.set(tapped.get() + 1))
                .child(SizedBox::expand()),
            Scene3dView::new(scene()).on_pick(move |_ctx, hit| picked.borrow_mut().push(hit)),
        ))),
    );

    click(&mut t, 200.0, 200.0);
    {
        let picks = picks.borrow();
        assert_eq!(picks.len(), 1, "a click on the cube picks once: {picks:?}");
        assert_eq!(
            picks[0].instance_index, 1,
            "the middle of the view is the cube"
        );
    }
    assert_eq!(
        behind.get(),
        0,
        "the cube takes the tap from what lies behind"
    );

    click(&mut t, 8.0, 8.0);
    assert_eq!(picks.borrow().len(), 1, "the empty corner picks nothing");
    assert_eq!(
        behind.get(),
        1,
        "the empty corner reaches the detector behind the view"
    );
    t.finish();
}
