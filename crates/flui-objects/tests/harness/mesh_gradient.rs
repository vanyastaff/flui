//! Rows of `RenderMeshGradient`: it fills its box behind its child, cut at the box, and another mesh
//! paints again and lays nothing out.

use flui_foundation::geometry::{Point, Rect, Size};
use flui_objects::{RenderColoredBox, RenderMeshGradient, RenderRepaintBoundary};
use flui_painting::DrawOp;
use flui_painting::styling::{Color, MeshGradient};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{FrameRun, Probe, RenderTester, box_node, update_render_object};

fn even() -> MeshGradient {
    let row = [Color::RED, Color::BLUE, Color::WHITE];
    MeshGradient::try_even(3, [row; 3].as_flattened().to_vec()).expect("a grid of 3 by 3")
}

/// The mesh over a box of 40 by 30.
fn mounted(mesh: MeshGradient) -> FrameRun {
    RenderTester::mount(
        box_node(Mounted::new(RenderRepaintBoundary)).child(
            box_node(Mounted::new(RenderMeshGradient::new(mesh)))
                .label("mesh")
                .child(box_node(RenderColoredBox::green(40.0, 30.0)).label("child")),
        ),
    )
    .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
    .run_frame()
}

/// The kinds of the commands of the last frame, and the rects the meshes among them fill.
fn drawn(run: &FrameRun) -> (Vec<&'static str>, Vec<Rect<f64>>) {
    let draws = run.draw_commands(run.root());
    let mut rects = Vec::new();
    let kinds = draws.commands().iter().map(|command| match &command.op {
        DrawOp::MeshGradient { rect, .. } => {
            rects.push(*rect);
            "mesh"
        }
        DrawOp::ClipRect { .. } => "clip",
        DrawOp::Rect { .. } => "rect",
        _ => "other",
    });
    (kinds.collect(), rects)
}

pub(super) fn harness_mesh_gradient_fills_its_box_behind_its_child() {
    let run = mounted(even());
    let whole = Rect::from_origin_size(Point::ZERO, Size::new(40.0, 30.0));
    assert_eq!(drawn(&run), (vec!["mesh", "rect"], vec![whole]));
    let mesh = run.id("mesh");
    assert_eq!(run.box_geometry(mesh), Size::new(40.0, 30.0));
    assert!(run.hit(20.0, 15.0).contains(&mesh));
    assert!(!run.hit(41.0, 15.0).contains(&mesh));
}

pub(super) fn harness_mesh_gradient_is_cut_at_its_box() {
    let past = even().with_point_at(1, 0, Point::new(0.5, -0.2));
    let (kinds, _) = drawn(&mounted(past));
    let clip = kinds.iter().position(|kind| *kind == "clip");
    let mesh = kinds.iter().position(|kind| *kind == "mesh");
    assert!(clip.is_some() && clip < mesh, "{kinds:?}");
}

pub(super) fn harness_mesh_gradient_paints_again_for_another_mesh() {
    let mut run = mounted(even());
    let mut update = |mesh: MeshGradient| {
        let id = run.id("mesh");
        let mut asked = RenderUpdateImpact::NONE;
        update_render_object::<Mounted<RenderMeshGradient>>(run.owner_mut(), id, |node| {
            asked = node.update(&mut RenderMeshGradient::new(mesh.clone()));
            asked
        });
        run.pump();
        asked
    };
    let moved = even().with_point_at(1, 1, Point::new(0.4, 0.4));
    assert_eq!(update(even()), RenderUpdateImpact::NONE);
    assert_eq!(update(moved), RenderUpdateImpact::PAINT);
}
