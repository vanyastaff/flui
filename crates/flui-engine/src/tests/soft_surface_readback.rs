//! What shows through a texel of a live surface that covers a pixel in part.

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Rect};
use flui_painting::{
    Canvas,
    paint::Paint,
    scene3d::{DirectionalLight3d, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d},
    styling::Color,
};

use super::scene3d_readback::{front_orthographic, pixel_at, render_160x100};

/// A white face at `placed` that shows `ground` over its whole surface.
fn face(mesh: Mesh3d, ground: Color, placed: Matrix4) -> MeshInstance3d {
    let mut canvas = Canvas::new();
    canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 8.0, 8.0), &Paint::fill(ground));
    let material = PbrMaterial::from_color(Color::WHITE, 0.9)
        .try_live_2d_surface(Arc::new(canvas.finish()), 8, 8, Color::TRANSPARENT)
        .expect("a surface of one depth");
    MeshInstance3d::new(mesh, material, placed)
}

/// Through a half red face show the green one behind its right half and the untextured blue one
/// behind its left, whatever the order of the meshes and of the instances: an opaque material writes
/// the depth of a pixel it covers in part, so one drawn before what is behind it would show the
/// background.
///
/// Red-check: the painted batches from the nearest
/// ```diff
/// src/replay/scene3d/recording.rs
/// -            (distance(b).total_cmp(&distance(a))).then(a.instances.start.cmp(&b.instances.start))
/// +            (distance(a).total_cmp(&distance(b))).then(a.instances.start.cmp(&b.instances.start))
/// ```
#[test]
fn a_soft_surface_shows_the_face_behind_it() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let at = |z| Matrix4::translation(0.0, 0.0, z);
    let right_half = Matrix4::translation(0.24, 0.0, 0.0) * Matrix4::scaling(0.5, 1.0, 1.0);
    // Batches are laid out by the id of their mesh, so each face has each mesh once.
    let meshes = [(); 3].map(|()| Mesh3d::quad(0.96, 0.96));
    for [near, middle, far] in [[0, 1, 2], [2, 0, 1], [1, 2, 0]] {
        let mut instances = [
            face(meshes[near].clone(), Color::rgba(255, 0, 0, 128), at(0.4)),
            face(meshes[middle].clone(), Color::rgb(0, 255, 0), right_half),
            MeshInstance3d::new(
                meshes[far].clone(),
                PbrMaterial::from_color(Color::BLUE, 0.9),
                at(-0.4),
            ),
        ];
        for turned_round in [false, true] {
            let scene =
                Scene3d::new(front_orthographic()).with_lights(vec![DirectionalLight3d::new(
                    [0.0, 0.0, -1.0],
                    [1.0, 1.0, 1.0],
                    3.0,
                )]);
            let scene = (instances.iter().cloned()).fold(scene, Scene3d::with_instance);
            let pixels = render_160x100(&renderer, scene);
            let [left, right] = [68, 92].map(|x| pixel_at(&pixels, 160, x, 50));
            let order = [near, middle, far];
            assert!(
                right[0] > 60 && right[1] > 60 && right[2] < 40,
                "half red over green, not {right:?}, with {order:?}, {turned_round}"
            );
            assert!(
                left[0] > 60 && left[2] > 60 && left[1] < 40,
                "half red over blue, not {left:?}, with {order:?}, {turned_round}"
            );
            instances.reverse();
        }
    }
}
