use flui::geometry::Matrix4;
use flui::painting::scene3d::{
    Camera3d, Mesh3d, MeshInstance3d, PbrMaterial, PointLight3d, Scene3d,
};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Scene3dView);

/// A cube turned to show three faces, beside a sphere, lit by a warm point light above and to
/// the right, seen from five units in front.
fn scene() -> Scene3d {
    Scene3d::new(Camera3d::perspective(
        [0.0, 0.6, 5.0],
        [0.0, 0.0, 0.0],
        std::f64::consts::FRAC_PI_4,
    ))
    .with_instance(MeshInstance3d::new(
        Mesh3d::cube(1.2),
        PbrMaterial::from_color(swatch::SUBJECT, 0.45),
        Matrix4::rotation_x(0.5) * Matrix4::rotation_y(0.7),
    ))
    .with_instance(MeshInstance3d::new(
        Mesh3d::uv_sphere(0.45, 32, 16),
        PbrMaterial::from_color(swatch::OTHER, 0.3),
        Matrix4::translation(1.6, -0.2, 0.0),
    ))
    .punctual_light(PointLight3d::new([2.5, 3.0, 3.0], [1.0, 0.92, 0.8], 40.0))
}

/// The name of an instance of [`scene`].
fn instance_name(index: usize) -> &'static str {
    match index {
        0 => "the cube",
        1 => "the sphere",
        _ => "another mesh",
    }
}

/// The scene over a ground, with a line naming the mesh the last tap picked; a tap on the
/// background picks nothing and leaves the line as it was.
#[derive(Clone, StatefulView)]
struct Picking;

struct PickingState {
    picked: Signal<String>,
}

impl StatefulView for Picking {
    type State = PickingState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        PickingState {
            picked: ctx.signal(String::from("nothing yet")),
        }
    }
}

impl ViewState<Picking> for PickingState {
    fn build(&self, _view: &Picking, ctx: &dyn BuildContext) -> impl IntoView {
        let picked = self.picked;
        Column::new((
            stage::ground(
                220.0,
                Scene3dView::new(scene()).on_pick(move |ctx, hit| {
                    picked.set(ctx, String::from(instance_name(hit.instance_index)))
                }),
            ),
            Text::new(format!("Picked: {}", self.picked.get(ctx))),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .spacing(4.0)
    }
}

pub(super) const PAGE: Page = Page {
    slug: "scene3d-view",
    title: "Scene3dView",
    summary: "Paints a lit 3D scene over its box and reports the mesh a tap lands on.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A lit cube and sphere",
            build: || stage::ground(220.0, Scene3dView::new(scene())),
        },
        Story {
            name: "A tap names the mesh it picked",
            build: || Picking.boxed(),
        },
    ],
};
