//! [`MeshGradientBox`] as an application mounts it: around its child, and moved from one gradient to
//! another by [`AnimatedLerp`].

use std::time::Duration;

use flui_foundation::geometry::{Point, Size};
use flui_objects::RenderMeshGradient;
use flui_painting::styling::{Color, MeshGradient};
use flui_rendering::layout::Mounted;
use flui_testing::scenario::Tester;
use flui_widgets::{AnimatedLerp, Center, MeshGradientBox, MotionBuilder, SizedBox};

fn mesh(middle: Point<f64>) -> MeshGradient {
    MeshGradient::try_even(3, [Color::RED; 9])
        .expect("a grid of 3 by 3")
        .with_point_at(1, 1, middle)
}

/// The size of the box, and where the middle point of its gradient stands.
fn shown(t: &mut Tester) -> (Option<Size>, Point<f64>) {
    let boxes = t
        .frame()
        .read_all::<Mounted<RenderMeshGradient>, _>(|node| {
            node.configuration().mesh().points()[4].at
        });
    let [(geometry, middle)] = &boxes[..] else {
        panic!("one gradient is mounted");
    };
    (geometry.size, *middle)
}

#[test]
fn a_mesh_gradient_moves_around_its_child() {
    let at = |middle: Point<f64>| {
        let moved = AnimatedLerp::new(mesh(middle), |mesh: &MeshGradient| {
            MeshGradientBox::new(mesh.clone()).child(SizedBox::new(40.0, 20.0))
        });
        Center::new().child(moved.duration(Duration::from_millis(100)))
    };
    let (from, to) = (Point::new(0.25, 0.5), Point::new(0.75, 0.5));
    let size = Some(Size::new(40.0, 20.0));
    let mut t = Tester::mount(at(from));
    assert_eq!(shown(&mut t), (size, from));

    t.replace_root(at(to));
    t.pump_for(Duration::from_millis(16));
    t.pump_for(Duration::from_millis(50));
    let (_, middle) = shown(&mut t);
    assert!(from.x < middle.x && middle.x < to.x, "{middle:?}");
    t.pump_for(Duration::from_millis(200));
    assert_eq!(shown(&mut t), (size, to));
    t.finish();
}
