use flui::geometry::{Matrix4, Size};
use flui::painting::paint::Image;
use flui::painting::scene3d::{
    Animation3d, Camera3d, EnvironmentLight3d, EnvironmentMap, Mesh3d, MeshInstance3d, Model3d,
    ModelPose3d, PbrMaterial, PointLight3d, Scene3d,
};
use flui::prelude::*;
use flui::widgets::{
    AnimatedLerp, Center, ColoredBox, DragSlot, GestureDetector, MotionBuilder, Padding, Semantics,
};

use crate::page::{Page, Story};
use crate::pages::{motion, stage, swatch};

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

/// A cube whose front faces show a live counter, a 160 × 160 child laid on the cube's material:
/// a tap on the face's button counts, and the count repaints on the mesh in the frame that
/// changes it.
#[derive(Clone, StatefulView)]
struct Surface;

struct SurfaceState {
    count: Signal<u32>,
}

impl StatefulView for Surface {
    type State = SurfaceState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        SurfaceState {
            count: ctx.signal(0),
        }
    }
}

impl ViewState<Surface> for SurfaceState {
    fn build(&self, _view: &Surface, ctx: &dyn BuildContext) -> impl IntoView {
        let count = self.count;
        let face = ColoredBox::new(swatch::OTHER).child(
            Center::new().child(
                RawButton::new(ColoredBox::new(swatch::SUBJECT).child(
                    Padding::all(12.0).child(Text::new(format!("Tapped {}", count.get(ctx)))),
                ))
                .on_pressed(move |ctx| count.update(ctx, |count| *count += 1)),
            ),
        );
        stage::ground(
            220.0,
            Scene3dView::new(scene()).surface(0, Size::new(160.0, 160.0), face),
        )
    }
}

/// The turn that takes a quad facing the camera to each side of a cube, in degrees about X and Y.
const FACES: [(f64, f64); 6] = [
    (0.0, 0.0),
    (0.0, 90.0),
    (0.0, 180.0),
    (0.0, 270.0),
    (-90.0, 0.0),
    (90.0, 0.0),
];

/// A cube of six quads, instance 0 to 5 in the order of [`FACES`], turned by `turn` radians about
/// its upright axis and tipped towards the camera.
fn cube_of_cards(turn: f64) -> Scene3d {
    let scene = Scene3d::new(Camera3d::perspective(
        [0.0, 0.0, 5.0],
        [0.0, 0.0, 0.0],
        std::f64::consts::FRAC_PI_4,
    ))
    .punctual_light(PointLight3d::new([1.5, 2.0, 5.0], [1.0, 1.0, 1.0], 90.0));
    let cube = Matrix4::rotation_x(0.45) * Matrix4::rotation_y(turn);
    FACES.iter().fold(scene, |scene, (x, y)| {
        scene.with_instance(MeshInstance3d::new(
            Mesh3d::quad(1.8, 1.8),
            PbrMaterial::from_color(Color::WHITE, 0.6),
            cube * Matrix4::rotation_x(x.to_radians())
                * Matrix4::rotation_y(y.to_radians())
                * Matrix4::translation(0.0, 0.0, 0.9),
        ))
    })
}

/// A face of the cube: a counter of its own, which keeps its count as the cube turns.
#[derive(Clone, StatefulView)]
struct Face {
    index: usize,
}

struct FaceState {
    count: Signal<u32>,
}

impl StatefulView for Face {
    type State = FaceState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        FaceState {
            count: ctx.signal(0),
        }
    }
}

impl ViewState<Face> for FaceState {
    fn build(&self, view: &Face, ctx: &dyn BuildContext) -> impl IntoView {
        let count = self.count;
        let ground = if view.index.is_multiple_of(2) {
            swatch::SUBJECT
        } else {
            swatch::OTHER
        };
        RawButton::new(
            ColoredBox::new(ground).child(Center::new().child(Text::new(format!(
                "Face {}: {}",
                view.index + 1,
                count.get(ctx)
            )))),
        )
        .on_pressed(move |ctx| count.update(ctx, |count| *count += 1))
    }
}

/// How far one "Turn left" or "Turn right" turns the cube, in radians.
const STEP: f64 = std::f64::consts::FRAC_PI_8;

/// The cube of cards, turned by a horizontal drag.
#[derive(Clone, StatefulView)]
struct CubeOfCards;

struct CubeOfCardsState {
    turn: Signal<f64>,
}

impl StatefulView for CubeOfCards {
    type State = CubeOfCardsState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        CubeOfCardsState {
            turn: ctx.signal(0.6),
        }
    }
}

impl ViewState<CubeOfCards> for CubeOfCardsState {
    fn build(&self, _view: &CubeOfCards, ctx: &dyn BuildContext) -> impl IntoView {
        let turn = self.turn;
        let cube = Scene3dView::new(cube_of_cards(turn.get(ctx)));
        let cube = (0..FACES.len()).fold(cube, |cube, index| {
            cube.surface(index, Size::new(120.0, 120.0), Face { index })
        });
        stage::ground(
            260.0,
            GestureDetector::new()
                .drag(DragSlot::horizontal().on_update(move |ctx, details| {
                    turn.update(ctx, |turn| *turn += details.delta.dx * 0.01)
                }))
                .child(
                    Semantics::new()
                        .container(true)
                        .custom_action("Turn left", move |ctx| {
                            turn.update(ctx, |turn| *turn -= STEP)
                        })
                        .custom_action("Turn right", move |ctx| {
                            turn.update(ctx, |turn| *turn += STEP)
                        })
                        .child(cube),
                ),
        )
    }
}

/// A room as a panorama: a dark floor, pale walls, and three windows of daylight.
fn room() -> Image {
    let (width, height) = (256_u32, 128_u32);
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for row in 0..height {
        for column in 0..width {
            let window = column % 85 > 45 && (30..60).contains(&row);
            pixels.extend(match row {
                _ if window => [255, 250, 235, 255],
                0..75 => [92, 98, 110, 255],
                _ => [46, 36, 30, 255],
            });
        }
    }
    Image::from_rgba8(width, height, pixels)
}

/// Three brass spheres in one room, polished, satin and matt: the first shows its windows, the
/// last their light alone.
#[derive(Clone, StatefulView)]
struct Polished;

struct PolishedState {
    scene: Scene3d,
}

impl StatefulView for Polished {
    type State = PolishedState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        let camera = Camera3d::perspective(
            [0.0, 0.0, 5.0],
            [0.0, 0.0, 0.0],
            std::f64::consts::FRAC_PI_4,
        );
        let scene = Scene3d::new(camera).with_lights(Vec::new());
        // A panorama this small is filtered with the page. A photograph of a room belongs on a
        // worker (`EnvironmentMap`).
        let room = EnvironmentMap::try_from_equirect(&room())
            .expect("BUG: a painted panorama has its pixels");
        let scene = scene.with_environment(EnvironmentLight3d::from_map(room, 1.0));
        let sphere = Mesh3d::uv_sphere(0.6, 64, 32);
        let brass = Color::rgb(214, 170, 92);
        let scene = [(-1.5, 0.05), (0.0, 0.3), (1.5, 0.8)].into_iter().fold(
            scene,
            |scene, (x, roughness)| {
                scene.with_instance(MeshInstance3d::new(
                    sphere.clone(),
                    PbrMaterial::from_color(brass, roughness).metallic(1.0),
                    Matrix4::translation(x, 0.0, 0.0),
                ))
            },
        );
        PolishedState { scene }
    }
}

impl ViewState<Polished> for PolishedState {
    fn build(&self, _view: &Polished, _ctx: &dyn BuildContext) -> impl IntoView {
        stage::ground(220.0, Scene3dView::new(self.scene.clone()))
    }
}

/// A lamp on a floor among four blocks, seen from above: the shadow of each falls away from the
/// lamp.
fn lamp_among_blocks() -> Scene3d {
    let camera = Camera3d::perspective(
        [0.0, 4.2, 3.4],
        [0.0, 0.0, 0.0],
        std::f64::consts::FRAC_PI_4,
    );
    let floor = MeshInstance3d::new(
        Mesh3d::quad(8.0, 6.0),
        PbrMaterial::from_color(Color::WHITE, 0.9),
        Matrix4::rotation_x(-std::f64::consts::FRAC_PI_2),
    );
    let lamp = MeshInstance3d::new(
        Mesh3d::uv_sphere(0.12, 24, 12),
        PbrMaterial::from_color(Color::WHITE, 0.5).emissive([4.0, 3.2, 2.0]),
        Matrix4::translation(0.0, 0.8, 0.0),
    );
    let block = Mesh3d::cube(0.5);
    let scene = Scene3d::new(camera)
        .with_lights(Vec::new())
        .with_environment(EnvironmentLight3d::new([0.5, 0.6, 0.8], [0.3; 3], 0.4))
        .punctual_light(PointLight3d::new([0.0, 0.8, 0.0], [1.0, 0.85, 0.6], 5.0).shadows(true))
        .with_instance(floor)
        .with_instance(lamp);
    let places = [(-1.1, -0.5), (0.9, -0.9), (1.2, 0.5), (-0.6, 0.8)];
    places.into_iter().fold(scene, |scene, (x, z)| {
        scene.with_instance(MeshInstance3d::new(
            block.clone(),
            PbrMaterial::from_color(swatch::SUBJECT, 0.6),
            Matrix4::translation(x, 0.25, z) * Matrix4::rotation_y(x),
        ))
    })
}

/// A model whose file moves it by an animation, each written for this page.
struct Playing {
    file: &'static [u8],
    animation: &'static str,
    /// Whether it goes from its rest into the animation and out of it to its rest.
    fades: bool,
    /// The part of the model that plays it, the rest at its rest. All of it where there is none.
    part: Option<&'static str>,
    eye: [f64; 3],
    target: [f64; 3],
}

/// Its sails and its head turn, no more than cubes.
const WINDMILL: Playing = Playing {
    file: include_bytes!("../../../../assets/windmill.glb"),
    animation: "Turn",
    fades: false,
    part: None,
    eye: [0.0, 0.6, 4.1],
    target: [0.0; 3],
};

/// One mesh that bends at the eight joints of its skin.
const DANCER: Playing = Playing {
    file: include_bytes!("../../../../assets/tube-dancer.glb"),
    animation: "Dance",
    fades: true,
    part: None,
    eye: [0.0, 1.5, 4.6],
    target: [0.0, 1.1, 0.0],
};

/// The dancer who stands, and waves one arm as in the dance.
const WAVING: Playing = Playing {
    part: Some("left arm"),
    ..DANCER
};

impl Playing {
    /// The model, which plays its animation once for each of `presses`.
    fn played(&'static self, presses: u64) -> BoxedView {
        let model = Model3d::from_glb_bytes(self.file).expect("BUG: a file of this page is valid");
        let length = self.moves(&model).duration();
        let played = AnimatedLerp::new(presses as f64, move |plays: &f64| {
            let moves = self.moves(&model);
            let part = plays.fract();
            let shown = moves.pose_at(moves.duration().mul_f64(part));
            let share = if self.fades {
                (part.min(1.0 - part) * 6.0).min(1.0)
            } else {
                1.0
            };
            let rest = model.pose();
            let pose = match self.part {
                Some(name) => {
                    let part = model.part(name);
                    let part = part.expect("BUG: a file of this page has its part");
                    ModelPose3d::lerp_part(&rest, &shown, part, share)
                }
                None => ModelPose3d::lerp(&rest, &shown, share),
            };
            let scene = pose.expect("BUG: two poses of one model").scene();
            let camera = Camera3d::perspective(self.eye, self.target, std::f64::consts::FRAC_PI_4);
            Scene3dView::new(scene.with_camera(camera))
        });
        stage::ground(
            260.0,
            played
                .duration(length)
                .curve(flui::animation::curves::LINEAR),
        )
        .boxed()
    }

    fn moves<'a>(&self, model: &'a Model3d) -> Animation3d<'a> {
        let moves = model.animation(self.animation);
        moves.expect("BUG: a file of this page has its animation")
    }
}

pub(super) const PAGE: Page = Page {
    slug: "scene3d-view",
    title: "Scene3dView",
    summary: "Paints a lit 3D scene over its box, reports the mesh a tap lands on, and shows live children on its meshes.",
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
        Story {
            name: "A counter drawn on the cube's faces",
            build: || Surface.boxed(),
        },
        Story {
            name: "A cube of six live cards, turned by a drag",
            build: || CubeOfCards.boxed(),
        },
        Story {
            name: "Polished, satin and matt brass in one room",
            build: || Polished.boxed(),
        },
        Story {
            name: "A lamp among blocks, which throw their shadows from it",
            build: || stage::ground(260.0, Scene3dView::new(lamp_among_blocks())),
        },
        Story {
            name: "A windmill that plays the animation of its .glb file",
            build: || motion::on_press(|presses| WINDMILL.played(presses)),
        },
        Story {
            name: "A dancer whose skin bends at its joints, from its rest and back to it",
            build: || motion::on_press(|presses| DANCER.played(presses)),
        },
        Story {
            name: "The same dancer at rest, one arm in the dance",
            build: || motion::on_press(|presses| WAVING.played(presses)),
        },
    ],
};
