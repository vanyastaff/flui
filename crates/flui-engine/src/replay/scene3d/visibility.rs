//! Which live surfaces of a scene its camera sees.
//!
//! A surface costs a pass for its texels and one for each of its levels, so one that every instance
//! naming it turns away, or that stands beside the view, is not drawn. The test errs towards seen:
//! what it calls hidden covers no pixel of the scene.

use flui_foundation::geometry::Matrix4;
use flui_painting::scene3d::{MeshInstance3d, Scene3d};
use smallvec::SmallVec;

use super::materials::is_translucent;

/// The most triangles of an instance that are looked at. A mesh of more is seen: a live surface that
/// can turn away whole is on a face of a few, and a closed solid never does.
const MOST_TRIANGLES: usize = 64;

/// The least cosine between a triangle's face and the way to the camera that counts as away from
/// it: a triangle nearer to edge-on may round to either side on the device.
const TURNED_AWAY: f64 = -1e-3;

/// Whether each of `count` surfaces is seen: an instance that names it in `instance_surfaces` has
/// a triangle the camera of `scene`, whose view is `aspect` wide for its height, may draw.
pub(super) fn surfaces_seen(
    scene: &Scene3d,
    instance_surfaces: &[Option<u16>],
    count: usize,
    aspect: f64,
) -> SmallVec<[bool; 16]> {
    let mut seen: SmallVec<[bool; 16]> = smallvec::smallvec![false; count];
    if count == 0 {
        return seen;
    }
    let camera = Camera {
        view: scene.camera().view_matrix(),
        projection: scene.camera().projection_matrix(aspect),
    };
    for (instance, surface) in scene.instances().iter().zip(instance_surfaces) {
        let Some(seen) = surface.and_then(|surface| seen.get_mut(usize::from(surface))) else {
            continue;
        };
        *seen = *seen || camera.may_see(instance);
    }
    seen
}

struct Camera {
    view: Matrix4,
    projection: Matrix4,
}

impl Camera {
    fn may_see(&self, instance: &MeshInstance3d) -> bool {
        let indices = instance.mesh.indices();
        if indices.len() > 3 * MOST_TRIANGLES {
            return true;
        }
        let vertices = instance.mesh.vertices();
        let to_view = self.view * instance.transform;
        let culls = !instance.material.double_sided && !is_translucent(&instance.material);
        // The sides of the view that every corner so far stands beyond.
        let mut beyond = [true; 4];
        let mut faces = false;
        for triangle in indices.as_chunks::<3>().0 {
            let corners = [0, 1, 2].map(|corner| {
                let [x, y, z] = vertices[triangle[corner] as usize].position.map(f64::from);
                transform(&to_view, [x, y, z, 1.0])
            });
            for corner in corners {
                let [x, y, _, w] = transform(&self.projection, corner);
                for (beyond, is_beyond) in beyond.iter_mut().zip([x < -w, x > w, y < -w, y > w]) {
                    *beyond &= is_beyond;
                }
            }
            faces |= !culls || !self.is_behind(corners);
            if faces && beyond == [false; 4] {
                return true;
            }
        }
        // What is not a number is beyond no side and turned no way, so it is seen.
        faces && beyond == [false; 4]
    }

    /// Whether the camera sees the back of a triangle at `corners` of the camera's space, counterclockwise from
    /// the front.
    fn is_behind(&self, [a, b, c]: [[f64; 4]; 3]) -> bool {
        let side = |to: [f64; 4]| [to[0] - a[0], to[1] - a[1], to[2] - a[2]];
        let normal = cross(side(b), side(c));
        // From the triangle to the camera: at the origin of its space, or endlessly far behind
        // it where the projection keeps parallels.
        let is_perspective = self.projection.m[11] != 0.0;
        let to_camera = if is_perspective {
            [-a[0], -a[1], -a[2]]
        } else {
            [0.0, 0.0, 1.0]
        };
        let lengths = dot(normal, normal).sqrt() * dot(to_camera, to_camera).sqrt();
        dot(normal, to_camera) < TURNED_AWAY * lengths
    }
}

/// `point` by `matrix`, without the division by the last.
fn transform(matrix: &Matrix4, point: [f64; 4]) -> [f64; 4] {
    [0, 1, 2, 3].map(|row| {
        (0..4)
            .map(|column| matrix.m[column * 4 + row] * point[column])
            .sum()
    })
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;

    use flui_painting::{
        scene3d::{Camera3d, Mesh3d, PbrMaterial},
        styling::Color,
    };

    use super::*;

    /// Whether the surface of each of `faces`, quads a unit wide, is seen by `camera`.
    fn seen(camera: Camera3d, faces: &[(PbrMaterial, Matrix4)]) -> Vec<bool> {
        let quad = Mesh3d::quad(1.0, 1.0);
        let scene = faces
            .iter()
            .fold(Scene3d::new(camera), |scene, (material, transform)| {
                scene.with_instance(MeshInstance3d::new(
                    quad.clone(),
                    material.clone(),
                    *transform,
                ))
            });
        let surfaces: Vec<Option<u16>> = (0_u16..).take(faces.len()).map(Some).collect();
        surfaces_seen(&scene, &surfaces, faces.len(), 1.0).to_vec()
    }

    /// A face is seen but where it is turned away and culled or stands beside the view, with a
    /// camera of either projection.
    ///
    /// Red-check: answer `false` from `is_behind`, or leave `beyond` false.
    #[test]
    fn a_face_turned_away_or_beside_the_view_is_not_seen() {
        let plain = || PbrMaterial::from_color(Color::WHITE, 0.5);
        let away = Matrix4::rotation_y(PI);
        let beside = |x, y| Matrix4::translation(x, y, 0.0);
        let faces = [
            (plain(), Matrix4::IDENTITY, true),
            (plain(), Matrix4::rotation_y(1.0), true),
            (plain(), away, false),
            (plain().double_sided(true), away, true),
            (plain().alpha_blend(true), away, true),
            // A mirror turns the winding, so the face that is drawn is the other one.
            (plain(), away * Matrix4::scaling(-1.0, 1.0, 1.0), true),
            (plain(), Matrix4::scaling(-1.0, 1.0, 1.0), false),
            (plain(), beside(5.0, 0.0), false),
            (plain(), beside(-5.0, 0.0), false),
            (plain(), beside(0.0, 5.0), false),
            (plain(), beside(0.0, -5.0), false),
            // Partly in the view.
            (plain(), beside(1.2, 0.0), true),
            (plain(), Matrix4::scaling(f64::NAN, 1.0, 1.0), true),
        ];
        let expected: Vec<bool> = faces.iter().map(|(_, _, seen)| *seen).collect();
        let faces: Vec<_> = faces
            .into_iter()
            .map(|(material, transform, _)| (material, transform))
            .collect();
        for camera in [
            Camera3d::perspective([0.0, 0.0, 3.0], [0.0; 3], 0.6),
            Camera3d::orthographic([0.0, 0.0, 3.0], [0.0; 3], 1.0),
        ] {
            assert_eq!(seen(camera, &faces), expected);
        }
    }

    /// A surface two instances share is seen if either is, and one no instance names is not.
    #[test]
    fn a_shared_surface_is_seen_by_any_of_its_instances() {
        let quad = |turn| {
            MeshInstance3d::new(
                Mesh3d::quad(1.0, 1.0),
                PbrMaterial::default(),
                Matrix4::rotation_y(turn),
            )
        };
        let scene = Scene3d::new(Camera3d::perspective([0.0, 0.0, 3.0], [0.0; 3], 0.6))
            .with_instance(quad(PI))
            .with_instance(quad(0.0))
            .with_instance(quad(PI));
        let seen = surfaces_seen(&scene, &[Some(0), Some(0), Some(1)], 3, 1.0);
        assert_eq!(seen[..], [true, false, false]);
    }
}
