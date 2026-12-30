//! GPU readbacks of meshes that bend at their joints, against the same meshes made where they are bent
//! (ADR-0592).

use flui_foundation::geometry::{Matrix4, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    scene3d::{
        AlphaMode, Camera3d, DirectionalLight3d, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d,
        SkinPose3d, VertexJoints,
    },
    styling::Color,
};

use super::scene3d_readback::{pixel_at, render_160x100, unlit};

/// A cube whose upper half follows joint 1 and whose lower one follows joint 0.
fn cube() -> Mesh3d {
    let cube = Mesh3d::cube(0.6);
    let joints = cube.vertices().iter();
    let joints = joints.map(|vertex| VertexJoints::whole(u16::from(vertex.position[1] > 0.0)));
    let joints = joints.collect();
    cube.with_joints(joints).expect("an entry for each vertex")
}

/// `instance` with a mesh made of its bent vertices, and nothing left to bend.
fn made_bent(instance: MeshInstance3d) -> MeshInstance3d {
    let Some(vertices) = instance.bent_vertices().map(Iterator::collect) else {
        return instance;
    };
    let mesh = Mesh3d::try_new(vertices, instance.mesh.indices().to_vec()).expect("a bent cube");
    MeshInstance3d::new(mesh, instance.material, instance.transform)
}

fn scene(instances: impl IntoIterator<Item = MeshInstance3d>) -> Scene3d {
    let camera = Camera3d::orthographic([0.0, 0.0, 3.0], [0.0; 3], 1.0).with_clip_planes(0.1, 10.0);
    let sun = DirectionalLight3d::new([-0.5, -0.6, -1.0], [1.0; 3], 2.0).shadows(true);
    let wall = PbrMaterial::from_color(Color::WHITE, 1.0);
    let wall = MeshInstance3d::new(
        Mesh3d::quad(3.4, 2.2),
        wall,
        Matrix4::translation(0.0, 0.0, -0.5),
    );
    let scene = unlit(camera).with_lights(vec![sun]).with_instance(wall);
    instances.into_iter().fold(scene, Scene3d::with_instance)
}

/// Three instances of one mesh, two of them bent each its own way and the one between as it was made, draw
/// what three meshes made so do, to the bit: the colour, the depth and the shadow, whatever the way a
/// surface is drawn.
///
/// Red-check: every instance is drawn with the vertices of the mesh
/// ```diff
/// src/replay/scene3d/bent.rs
/// -            bent: instance.bent_vertices().is_some().then(index),
/// +            bent: instance.bent_vertices().is_none().then(index).filter(|_| false),
/// ```
///
/// Red-check: the instances of a mesh share the vertices of the first
/// ```diff
/// src/replay/scene3d/bent.rs
/// -        Some((region.buffer.clone(), byte(run.start)..byte(run.end)))
/// +        Some((region.buffer.clone(), byte(0)..byte(run.end)))
/// ```
///
/// Red-check: a shadow is looked for where the mesh was made
/// ```diff
/// src/replay/scene3d/shadows.rs
/// -        let (low, high) = instance.bounds();
/// +        let (low, high) = instance.mesh.bounds();
/// ```
#[test]
fn a_bent_mesh_is_drawn_as_one_made_so() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mesh = cube();
    let still = Matrix4::IDENTITY;
    // Far to the left with its head turned, and to the right with its foot drawn out.
    let away = Matrix4::translation(-1.1, 0.2, 0.0);
    let turned = away * Matrix4::rotation_z(0.6) * Matrix4::rotation_y(0.4);
    let poses = [
        Some(SkinPose3d::new([away, turned])),
        None,
        Some(SkinPose3d::new([
            Matrix4::translation(0.9, -0.3, 0.2) * Matrix4::scaling(1.4, 0.5, 1.0),
            Matrix4::translation(0.9, 0.0, 0.0),
        ])),
    ];
    for (case, mode, alpha) in [
        ("opaque", AlphaMode::Opaque, 255),
        ("blended", AlphaMode::Blend, 128),
        ("cut out", AlphaMode::Cutout { cutoff: 0.5 }, 255),
    ] {
        let material = PbrMaterial::from_color(Color::rgba(220, 120, 40, alpha), 0.6);
        let material = material.alpha_mode(mode);
        let instances = poses.iter().map(|pose| {
            let instance = MeshInstance3d::new(mesh.clone(), material.clone(), still);
            match pose {
                Some(pose) => instance.posed(pose.clone()),
                None => instance,
            }
        });
        let bent = render_160x100(&renderer, scene(instances.clone()));
        let made = render_160x100(&renderer, scene(instances.map(made_bent)));
        let wall = pixel_at(&bent, 160, 80, 95);
        // Each of the three is somewhere the others are not.
        for (x, y) in [(20, 40), (80, 50), (125, 62)] {
            assert_ne!(pixel_at(&bent, 160, x, y), wall, "{case}: ({x}, {y})");
        }
        let apart = bent.iter().zip(&made).filter(|(a, b)| a != b).count();
        assert_eq!(apart, 0, "{case}: bytes that are not alike");
    }
}

/// The scenes of one frame share the buffer of bent vertices, and each draws its own: what one alone draws, at
/// a place further in, and in a buffer that has grown while the others name the one before.
///
/// Red-check: every scene reads from the start
/// ```diff
/// src/replay/scene3d/bent.rs
/// -        let byte = |vertex: usize| region.offset + (vertex * size_of::<GpuVertex3d>()) as u64;
/// +        let byte = |vertex: usize| (vertex * size_of::<GpuVertex3d>()) as u64;
/// ```
#[test]
fn the_scenes_of_one_frame_each_draw_their_own_bent_meshes() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let material = PbrMaterial::from_color(Color::rgb(220, 120, 40), 0.6);
    let posed = |mesh: Mesh3d, joints: [Matrix4; 2]| {
        let instance = MeshInstance3d::new(mesh, material.clone(), Matrix4::IDENTITY);
        scene([instance.posed(SkinPose3d::new(joints))])
    };
    let left = Matrix4::translation(-0.9, 0.0, 0.0);
    let right = Matrix4::translation(0.9, 0.2, 0.0);
    // More vertices than the first buffer has room for.
    let ball = Mesh3d::uv_sphere(0.4, 64, 32);
    let whole = vec![VertexJoints::whole(1); ball.vertices().len()];
    let ball = ball.with_joints(whole).expect("a joint for each vertex");
    let scenes = [
        posed(cube(), [left, left * Matrix4::rotation_y(0.5)]),
        posed(cube(), [right, right * Matrix4::rotation_z(0.5)]),
        posed(ball, [left, right]),
        posed(cube(), [left, right]),
    ];
    let mut canvas = Canvas::new();
    for (at, scene) in scenes.iter().enumerate() {
        let place = Rect::from_xywh(0.0, 100.0 * at as f64, 160.0, 100.0);
        canvas.draw_scene3d(place, scene.clone());
    }
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let together = renderer
        .render_scene(&builder.build(), (160, 400))
        .expect("the scenes render");
    for ((at, scene), drawn) in scenes
        .into_iter()
        .enumerate()
        .zip(together.chunks(160 * 100 * 4))
    {
        let alone = render_160x100(&renderer, scene);
        let apart = alone.iter().zip(drawn).filter(|(a, b)| a != b).count();
        assert_eq!(apart, 0, "scene {at}: bytes that are not alike");
    }
}
