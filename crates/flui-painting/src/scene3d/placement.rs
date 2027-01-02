//! Where an instance of a scene stands in its view: whether the view shows it, and where the flat
//! surface on its mesh lands.

use std::borrow::Cow;

use flui_foundation::geometry::{Matrix4, Rect, Size};

use super::{
    bvh::SceneHit,
    mesh::Vertex3d,
    scene::{MeshInstance3d, Scene3d},
    shown::ShownPart,
};

/// The most triangles of an instance that [`Scene3d::may_show`] looks at. A mesh of more is shown: the
/// walk ends at the first triangles that are seen, so only a mesh turned away or beside the view costs
/// all of them.
const MOST_TRIANGLES: usize = 1024;

/// About the most triangles of an instance that [`Scene3d::surface_zoom`] looks at, which it does in
/// each paint of the scene.
const SAMPLED_TRIANGLES: usize = 256;

/// The least determinant in `is_behind`, by the lengths it is made of, that counts as away from the
/// camera: a triangle nearer to edge-on may round to either side on the device.
const TURNED_AWAY: f64 = -1e-3;

/// How far from the plane of its texture coordinates a vertex of a flat mesh may lie, by the
/// greatest side of the mesh.
const FLATNESS: f64 = 1e-4;

/// How far past a side of the view a corner stands to be beyond it, by its `w`: one nearer may round
/// to either side on the device.
const PAST_A_SIDE: f64 = 1e-4;

impl Scene3d {
    /// Whether the instance at `instance` may cover a pixel of a view `aspect` wide for its height:
    /// some triangle of it is not culled, and not all of it stands beyond one side of the view.
    ///
    /// It errs towards shown: `false` promises that no pixel shows the instance, and `true` says
    /// nothing of another mesh in front of it. A mesh of more than 1024 triangles is not looked at
    /// and counts as shown. An index past the instances is not shown.
    #[must_use]
    pub fn may_show(&self, instance: usize, aspect: f64) -> bool {
        let camera = self.camera().view_projection_matrix(aspect);
        (self.instances().get(instance)).is_some_and(|instance| instance.may_be_seen(&camera))
    }

    /// Where `viewport` shows a flat surface of `size` on the mesh of the instance at `instance`:
    /// the map of a point of the surface, `uv * size`, to that of the view that shows it, which a
    /// mesh in front of it may cover.
    ///
    /// The map is exact for a mesh whose positions follow its texture coordinates in a plane, as a
    /// quad's do. No matrix maps a curved mesh or one of several faces, and none maps to a box in the
    /// view a surface that reaches behind the camera: there the surface takes the box around the mesh,
    /// or the whole view. [`Self::surface_transform_at`] is exact at a point of any.
    ///
    /// `None` where no surface is shown: no instance is there, or `size` or `viewport` has no area
    /// or is not finite.
    #[must_use]
    pub fn surface_transform(
        &self,
        instance: usize,
        size: Size,
        viewport: Rect<f64>,
    ) -> Option<Matrix4> {
        let placed_mesh = PlacedMesh::of(self.instances().get(instance)?);
        let to_viewport = self.to_viewport(instance, size, viewport)?;
        let on_plane = (0..placed_mesh.triangles.len())
            .find_map(|triangle| placed_mesh.plane_of(triangle, size))
            .filter(|plane| placed_mesh.is_all_on(plane, size))
            .map(|plane| to_viewport * plane)
            .filter(|placed| is_before_the_camera(placed, size));
        finite(match on_plane {
            Some(placed) => placed.flattened(),
            None => onto_box(size, box_of(placed_mesh.bounds, &to_viewport, viewport)),
        })
    }

    /// Where `viewport` shows a flat surface of `size` around the point of `hit`, a hit of this
    /// scene: the map of [`Self::surface_transform`], of the plane of the triangle hit and, on a mesh that shows the
    /// surface again and again, of the copy hit. It is exact
    /// over that triangle, and over a flat face it is a part of.
    ///
    /// `None` where [`Self::surface_transform`] answers it, and for a triangle whose texture
    /// coordinates lie on one line.
    #[must_use]
    pub fn surface_transform_at(
        &self,
        hit: &SceneHit,
        size: Size,
        viewport: Rect<f64>,
    ) -> Option<Matrix4> {
        let to_viewport = self.to_viewport(hit.instance_index, size, viewport)?;
        let placed_mesh = PlacedMesh::of(&self.instances()[hit.instance_index]);
        let plane = placed_mesh.plane_of(hit.triangle_index as usize, size)?;
        let tile = (self.instances()[hit.instance_index].material).tile_of_surface(hit.uv, size);
        finite((to_viewport * plane * tile).flattened())
    }

    /// How many times its size, on each axis, an offscreen of a flat surface of `size` on the mesh of
    /// the instance at `instance` has to be for a texel at each point of `viewport` that shows it.
    ///
    /// It is one at least, and a [step](ShownPart::step), so that it stays while the camera moves a
    /// little. The whole surface has at most [`ShownPart::TEXELS_A_PIXEL`] texels for each point of
    /// `viewport`, or its own size: one that overfills the view by more is softer than the view. Of a
    /// mesh of more than 256 triangles so many are looked at, spread over it.
    #[must_use]
    pub fn surface_zoom(&self, instance: usize, size: Size, viewport: Size) -> [f64; 2] {
        let has_area = |size: Size| size.is_finite() && size.width > 0.0 && size.height > 0.0;
        let instance = self.instances().get(instance);
        let (Some(instance), true) = (instance, has_area(size) && has_area(viewport)) else {
            return [1.0; 2];
        };
        let camera = (self.camera()).view_projection_matrix(viewport.width / viewport.height);
        let [across, down] =
            (instance.surface_density(&(camera * instance.transform), size, viewport))
                .map(|density| ShownPart::step(density.max(1.0)));
        let own = size.width * size.height;
        let allowed = (ShownPart::TEXELS_A_PIXEL * viewport.width * viewport.height / own).max(1.0);
        if across * down <= allowed {
            return [across, down];
        }
        // Both axes go down alike, and one that comes to its own size leaves the rest to the other.
        let share = (allowed / (across * down)).sqrt();
        let [even_across, even_down] = [across, down].map(|zoom| (zoom * share).max(1.0));
        [(across, even_down), (down, even_across)]
            .map(|(zoom, other)| ShownPart::step_down(zoom.min(allowed / other)).max(1.0))
    }

    /// The map from the mesh of the instance at `instance` to the points of `viewport`, for a
    /// surface of `size`; `None` where there is no such instance, or no area.
    fn to_viewport(&self, instance: usize, size: Size, viewport: Rect<f64>) -> Option<Matrix4> {
        let instance = self.instances().get(instance)?;
        let has_area = |size: Size| size.is_finite() && size.width > 0.0 && size.height > 0.0;
        (has_area(size) && has_area(viewport.size())).then(|| {
            let aspect = viewport.width() / viewport.height();
            from_clip(viewport) * self.camera().view_projection_matrix(aspect) * instance.transform
        })
    }
}

/// `matrix`, if each of its values is finite.
fn finite(matrix: Matrix4) -> Option<Matrix4> {
    matrix
        .m
        .iter()
        .all(|value| value.is_finite())
        .then_some(matrix)
}

impl MeshInstance3d {
    /// Whether a triangle may cover a pixel of the view that `camera` takes the world to.
    fn may_be_seen(&self, camera: &Matrix4) -> bool {
        let indices = self.mesh.indices();
        if indices.len() > 3 * MOST_TRIANGLES {
            return true;
        }
        let vertices = self.vertices();
        let to_clip = *camera * self.transform;
        let culls = self.material.culls_backs();
        let is_mirrored = self.is_mirrored();
        // The sides of the view that every corner so far stands beyond.
        let mut beyond = [true; 4];
        let mut faces = false;
        for triangle in indices.as_chunks::<3>().0 {
            let corners = [0, 1, 2].map(|corner| {
                let [x, y, z] = vertices[triangle[corner] as usize].position.map(f64::from);
                transform(&to_clip, [x, y, z, 1.0])
            });
            for [x, y, _, w] in corners {
                let side = w + PAST_A_SIDE * w.abs();
                for (beyond, is_beyond) in
                    beyond
                        .iter_mut()
                        .zip([x < -side, x > side, y < -side, y > side])
                {
                    *beyond &= is_beyond;
                }
            }
            faces |= !culls || !is_behind(corners, is_mirrored);
            if faces && beyond == [false; 4] {
                return true;
            }
        }
        // What is not a number is beyond no side and turned no way, so it is seen.
        faces && beyond == [false; 4]
    }
}

impl MeshInstance3d {
    /// The most points of a view of `viewport` that a unit along each axis of a surface of `size`
    /// covers where the view shows it, under `to_clip`, the map of the mesh to clip space.
    ///
    /// A triangle is taken by the box around its texture coordinates, so one of a curved mesh counts
    /// a little more of its own plane than it covers. Coordinates past the surface may show it again.
    fn surface_density(&self, to_clip: &Matrix4, size: Size, viewport: Size) -> [f64; 2] {
        let culls = self.material.culls_backs();
        let is_mirrored = self.is_mirrored();
        let placed_mesh = PlacedMesh::of(self);
        let triangles = placed_mesh.triangles;
        let mut most = [0.0_f64; 2];
        // All of them, or one of each of so many equal runs, at another place in each: no row of a
        // dense mesh is missed whole.
        let samples = triangles.len().clamp(1, SAMPLED_TRIANGLES);
        let (run, over) = (triangles.len() / samples, triangles.len() % samples);
        for sample in 0..samples.min(triangles.len()) {
            let index = sample * run + sample * over / samples + sample * 31 % run;
            let corners = triangles[index].map(|vertex| &placed_mesh.vertices[vertex as usize]);
            let is_culled = culls
                && is_behind(
                    corners.map(|vertex| {
                        let [x, y, z] = vertex.position.map(f64::from);
                        transform(to_clip, [x, y, z, 1.0])
                    }),
                    is_mirrored,
                );
            let Some(plane) = placed_mesh.plane_of(index, size).filter(|_| !is_culled) else {
                continue;
            };
            let [us, vs] = [0, 1].map(|axis| corners.map(|vertex| f64::from(vertex.uv[axis])));
            let least = |of: [f64; 3]| of.into_iter().fold(f64::INFINITY, f64::min);
            let greatest = |of: [f64; 3]| of.into_iter().fold(f64::NEG_INFINITY, f64::max);
            let around = Rect::from_ltrb(
                least(us) * size.width,
                least(vs) * size.height,
                greatest(us) * size.width,
                greatest(vs) * size.height,
            );
            if let Some(shown) = ShownPart::of(around, &(*to_clip * plane), viewport) {
                most = [0, 1].map(|axis| most[axis].max(shown.density[axis]));
            }
        }
        most
    }
}

/// Whether the camera sees the back of a triangle whose corners the projection takes to `corners`,
/// given counterclockwise from the front, or clockwise where `is_mirrored`.
///
/// The sign of the determinant of their `[x, y, w]` is the side it shows: of a triangle partly
/// behind the camera as well, and under a projection that keeps parallels.
fn is_behind(corners: [[f64; 4]; 3], is_mirrored: bool) -> bool {
    let [a, b, c] = corners.map(|[x, y, _, w]| [x, y, w]);
    let (ab, ac) = (sub(b, a), sub(c, a));
    let lengths = (dot(a, a) * dot(ab, ab) * dot(ac, ac)).sqrt();
    let side = dot(cross(ab, ac), a);
    let side = if is_mirrored { -side } else { side };
    side < TURNED_AWAY * lengths
}

/// The map from the camera's clip space to the points of `viewport`, whose `y` goes down.
fn from_clip(viewport: Rect<f64>) -> Matrix4 {
    let (half_width, half_height) = (viewport.width() * 0.5, viewport.height() * 0.5);
    Matrix4::translation(
        viewport.left() + half_width,
        viewport.top() + half_height,
        0.0,
    ) * Matrix4::scaling(half_width, -half_height, 1.0)
}

/// The mesh of an instance as it is shown, before the transform of the instance.
struct PlacedMesh<'a> {
    vertices: Cow<'a, [Vertex3d]>,
    triangles: &'a [[u32; 3]],
    bounds: ([f32; 3], [f32; 3]),
}

impl<'a> PlacedMesh<'a> {
    fn of(instance: &'a MeshInstance3d) -> Self {
        Self {
            vertices: instance.vertices(),
            triangles: instance.mesh.indices().as_chunks::<3>().0,
            bounds: instance.bounds(),
        }
    }

    /// The map from a surface of `size` to the plane of the triangle at `triangle`, by its texture
    /// coordinates. `None` where they do not span the surface.
    fn plane_of(&self, triangle: usize, size: Size) -> Option<Matrix4> {
        let [a, b, c] = self
            .triangles
            .get(triangle)?
            .map(|index| &self.vertices[index as usize])
            .map(|vertex| (vertex.uv.map(f64::from), vertex.position.map(f64::from)));
        let [bu, bv] = [b.0[0] - a.0[0], b.0[1] - a.0[1]];
        let [cu, cv] = [c.0[0] - a.0[0], c.0[1] - a.0[1]];
        let area = bu * cv - bv * cu;
        if area == 0.0 {
            return None;
        }
        let (ab, ac) = (sub(b.1, a.1), sub(c.1, a.1));
        // What a step of one in `u` and in `v` moves the position by.
        let along_u = [0, 1, 2].map(|axis| (ab[axis] * cv - ac[axis] * bv) / area);
        let along_v = [0, 1, 2].map(|axis| (ac[axis] * bu - ab[axis] * cu) / area);
        let mut plane = Matrix4::IDENTITY;
        for axis in 0..3 {
            plane.m[axis] = along_u[axis] / size.width;
            plane.m[4 + axis] = along_v[axis] / size.height;
            plane.m[12 + axis] = a.1[axis] - along_u[axis] * a.0[0] - along_v[axis] * a.0[1];
        }
        Some(plane)
    }

    /// Whether `plane`, a map of a surface of `size`, takes the texture coordinates of each vertex to
    /// its position.
    fn is_all_on(&self, plane: &Matrix4, size: Size) -> bool {
        let (low, high) = self.bounds;
        let side = [0, 1, 2]
            .map(|axis| f64::from(high[axis]) - f64::from(low[axis]))
            .into_iter()
            .fold(0.0, f64::max);
        self.vertices.iter().all(|vertex| {
            let [u, v] = vertex.uv.map(f64::from);
            let held = transform(plane, [u * size.width, v * size.height, 0.0, 1.0]);
            let held = [held[0], held[1], held[2]];
            let off = sub(held, vertex.position.map(f64::from));
            dot(off, off).sqrt() <= FLATNESS * side
        })
    }
}

/// Whether `placed` takes no corner of a surface of `size`, and so no point of it, behind the camera.
fn is_before_the_camera(placed: &Matrix4, size: Size) -> bool {
    [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
        .iter()
        .all(|(u, v)| transform(placed, [u * size.width, v * size.height, 0.0, 1.0])[3] > 0.0)
}

/// The box in the view around the corners of the box `(low, high)`, no larger than `viewport`; all of
/// `viewport` where a corner is behind the camera.
fn box_of(
    (low, high): ([f32; 3], [f32; 3]),
    to_viewport: &Matrix4,
    viewport: Rect<f64>,
) -> Rect<f64> {
    let mut around: Option<Rect<f64>> = None;
    for corner in 0..8_usize {
        let [x, y, z] = [0, 1, 2].map(|axis| {
            f64::from(if corner >> axis & 1 == 0 {
                low[axis]
            } else {
                high[axis]
            })
        });
        let [x, y, _, w] = transform(to_viewport, [x, y, z, 1.0]);
        if w <= 0.0 {
            return viewport;
        }
        let at = Rect::from_ltrb(x / w, y / w, x / w, y / w);
        around = Some(around.map_or(at, |around| around.union(&at)));
    }
    let around = around.unwrap_or(viewport);
    around.intersect(&viewport).unwrap_or(around)
}

/// The map that stretches a surface of `size` over `shown`.
fn onto_box(size: Size, shown: Rect<f64>) -> Matrix4 {
    Matrix4::translation(shown.left(), shown.top(), 0.0)
        * Matrix4::scaling(
            shown.width() / size.width,
            shown.height() / size.height,
            1.0,
        )
}

/// `point` by `matrix`, without the division by the last.
fn transform(matrix: &Matrix4, point: [f64; 4]) -> [f64; 4] {
    [0, 1, 2, 3].map(|row| {
        (0..4)
            .map(|column| matrix.m[column * 4 + row] * point[column])
            .sum()
    })
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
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

    use flui_foundation::geometry::Point;

    use super::{super::mesh::Mesh3d, *};
    use crate::{
        scene3d::{AlphaMode, Camera3d, LayerSurface, MeshSurfaceId, PbrMaterial},
        styling::Color,
    };

    /// Whether each of `faces`, quads a unit wide, may be shown to `camera`.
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
        (0..faces.len())
            .map(|instance| scene.may_show(instance, 1.0))
            .collect()
    }

    /// A face is seen but where it is turned away and culled or stands beside the view, with a
    /// camera of either projection.
    ///
    /// Red-check: answer `false` from `is_behind`, or leave `beyond` false.
    /// ```diff
    /// src/scene3d/placement.rs
    /// -    side < TURNED_AWAY * lengths
    /// +    false
    /// ```
    /// ```diff
    /// src/scene3d/placement.rs
    /// -                    *beyond &= is_beyond;
    /// +                    *beyond = false;
    /// ```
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
            (plain().alpha_mode(AlphaMode::Blend), away, true),
            // A mirror turns the winding and not the front, which stays the outside.
            (plain(), away * Matrix4::scaling(-1.0, 1.0, 1.0), false),
            (plain(), Matrix4::scaling(-1.0, 1.0, 1.0), true),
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

    /// The side a face shows is judged where it stands: turned most of the way about its middle, it
    /// shows its front to a camera that looks along parallels and its back to one it stands beside.
    /// A transform with a perspective of its own that turns the corners over is a mirror, and the front stays.
    #[test]
    fn a_face_beside_the_axis_is_judged_by_its_projection() {
        let plain = || PbrMaterial::from_color(Color::WHITE, 0.5);
        let turned = Matrix4::translation(0.6, 0.0, 0.0) * Matrix4::rotation_y(1.45);
        let mut perspective = Matrix4::IDENTITY;
        // `x` goes to `(x + 2) / (x + 1)`, which falls as `x` grows.
        perspective.m[3] = 1.0;
        perspective.m[12] = 2.0;
        let faces = [
            (plain(), turned),
            (plain(), perspective),
            (plain(), perspective * Matrix4::rotation_y(PI)),
        ];
        let parallel = Camera3d::orthographic([0.0, 0.0, 3.0], [0.0; 3], 4.0);
        assert_eq!(seen(parallel, &faces), [true, true, false]);
        let converging = Camera3d::perspective([0.0, 0.0, 3.0], [0.0; 3], 1.5);
        assert_eq!(seen(converging, &faces[..1]), [false]);
    }

    /// `mesh` turned and moved, with a surface on it, in a view that does not start at zero.
    fn tilted(mesh: Mesh3d, camera: Camera3d) -> (Scene3d, Size, Rect<f64>) {
        let size = Size::new(120.0, 60.0);
        let material = PbrMaterial::from_color(Color::WHITE, 0.5);
        let turned = Matrix4::translation(0.3, -0.2, 0.4)
            * Matrix4::rotation_y(0.7)
            * Matrix4::rotation_x(-0.4);
        let scene = Scene3d::new(camera)
            .with_instance(MeshInstance3d::new(mesh, material, turned))
            .with_layer_surface(0, LayerSurface::new(MeshSurfaceId::mint(), size));
        (scene, size, Rect::from_ltrb(10.0, 20.0, 330.0, 220.0))
    }

    /// Each point of `viewport`, five apart, over the mesh of `scene`, with that of its surface.
    fn hits(scene: &Scene3d, viewport: Rect<f64>) -> Vec<(Point<f64>, Point<f64>)> {
        let steps = |from: f64, to: f64| {
            std::iter::successors(Some(from), |at| Some(at + 5.0)).take_while(move |at| *at < to)
        };
        steps(viewport.left(), viewport.right())
            .flat_map(|x| steps(viewport.top(), viewport.bottom()).map(move |y| Point::new(x, y)))
            .filter_map(|at| Some((at, scene.raycast(at, viewport)?.surface_2d_point?)))
            .collect()
    }

    /// The surface of a flat mesh lands where the raycast meets each of its points, under a camera
    /// of either projection.
    ///
    /// Red-check: leave the flip of `y` out of `from_clip`, or the origin out of `plane_of`.
    /// ```diff
    /// src/scene3d/placement.rs
    /// -    ) * Matrix4::scaling(half_width, -half_height, 1.0)
    /// +    ) * Matrix4::scaling(half_width, half_height, 1.0)
    /// ```
    /// ```diff
    /// src/scene3d/placement.rs
    /// -        plane.m[12 + axis] = a.1[axis] - along_u[axis] * a.0[0] - along_v[axis] * a.0[1];
    /// +        plane.m[12 + axis] = a.1[axis];
    /// ```
    #[test]
    fn a_flat_surface_lands_where_the_raycast_meets_it() {
        for camera in [
            Camera3d::perspective([0.0, 0.0, 3.0], [0.0; 3], 0.8),
            Camera3d::orthographic([0.5, 0.0, 3.0], [0.0; 3], 1.5),
        ] {
            let (scene, size, viewport) = tilted(Mesh3d::quad(1.6, 0.8), camera);
            let placed = scene
                .surface_transform(0, size, viewport)
                .expect("the quad shows a surface");
            let hits = hits(&scene, viewport);
            assert!(hits.len() > 50, "{} points are over the quad", hits.len());
            for (at, on_surface) in hits {
                let (x, y) = placed.transform_point(on_surface.x, on_surface.y);
                assert!(
                    (x - at.x).abs() < 1e-2 && (y - at.y).abs() < 1e-2,
                    "{on_surface:?} is shown at {at:?} and not at ({x}, {y})"
                );
            }
        }
    }

    /// The plane of the triangle hit takes the point of the surface to the point of the view, on a
    /// flat mesh, on one of several faces and on a curved one, and on a flat face stays right beside
    /// the triangle.
    ///
    /// Red-check: take the first triangle in place of the one hit.
    /// ```diff
    /// src/scene3d/placement.rs
    /// -        let plane = placed_mesh.plane_of(hit.triangle_index as usize, size)?;
    /// +        let plane = plane_of(mesh, 0, size)?;
    /// ```
    #[test]
    fn the_plane_of_a_hit_holds_its_point() {
        let camera = || Camera3d::perspective([0.0, 0.0, 3.0], [0.0; 3], 0.8);
        for mesh in [
            Mesh3d::quad(1.6, 0.8),
            Mesh3d::cube(0.8),
            Mesh3d::uv_sphere(0.6, 24, 12),
        ] {
            let (scene, size, viewport) = tilted(mesh, camera());
            for (at, on_surface) in hits(&scene, viewport) {
                let hit = scene.raycast(at, viewport).expect("the mesh is there");
                let placed = scene
                    .surface_transform_at(&hit, size, viewport)
                    .expect("a triangle with texture coordinates");
                let (x, y) = placed.transform_point(on_surface.x, on_surface.y);
                assert!(
                    (x - at.x).abs() < 1e-2 && (y - at.y).abs() < 1e-2,
                    "{on_surface:?} is shown at {at:?} and not at ({x}, {y})"
                );
            }
        }
    }

    /// The surface of a mesh that no plane holds takes a box in the view around every point of it,
    /// and all of the view where the mesh reaches behind the camera.
    #[test]
    fn a_curved_surface_takes_the_box_around_its_mesh() {
        let camera = || Camera3d::perspective([0.0, 0.0, 3.0], [0.0; 3], 0.8);
        for mesh in [Mesh3d::uv_sphere(0.6, 24, 12), Mesh3d::cube(0.8)] {
            let (scene, size, viewport) = tilted(mesh, camera());
            let whole = Rect::from_origin_size(Point::ZERO, size);
            let shown = scene
                .surface_transform(0, size, viewport)
                .expect("the mesh shows a surface")
                .transform_rect(&whole);
            let hits = hits(&scene, viewport);
            assert!(hits.len() > 50, "{} points are over the mesh", hits.len());
            assert!(hits.iter().all(|(at, _)| shown.contains(*at)), "{shown:?}");
            assert!(shown.width() < viewport.width() && shown.height() < viewport.height());

            let inside = Camera3d::perspective([0.3, 0.0, 0.3], [0.0; 3], 0.8);
            assert_eq!(
                (scene
                    .with_camera(inside)
                    .surface_transform(0, size, viewport))
                .map(|placed| placed.transform_rect(&whole)),
                Some(viewport)
            );
        }
    }

    /// A flat mesh that reaches behind the camera has no box in the view, so its surface takes all of
    /// the view, as a curved one does.
    ///
    /// Red-check: answer `true` from `is_before_the_camera`.
    /// ```diff
    /// src/scene3d/placement.rs
    /// -            .filter(|placed| is_before_the_camera(placed, size));
    /// +            .filter(|_| true);
    /// ```
    #[test]
    fn a_flat_surface_that_reaches_behind_the_camera_takes_the_view() {
        let size = Size::new(120.0, 60.0);
        let viewport = Rect::from_ltrb(10.0, 20.0, 330.0, 220.0);
        let floor = MeshInstance3d::new(
            Mesh3d::quad(1.0, 20.0),
            PbrMaterial::from_color(Color::WHITE, 0.5),
            Matrix4::translation(0.0, -0.5, 0.0) * Matrix4::rotation_x(-PI / 2.0),
        );
        let scene = Scene3d::new(Camera3d::perspective([0.0, 0.0, 3.0], [0.0; 3], 0.8))
            .with_instance(floor);
        assert!(scene.may_show(0, 1.6));
        assert_eq!(
            (scene.surface_transform(0, size, viewport))
                .map(|placed| placed.transform_rect(&Rect::from_origin_size(Point::ZERO, size))),
            Some(viewport)
        );
    }

    /// A quad whose first triangle has no area on the surface is placed by its second.
    ///
    /// Red-check: take the first triangle alone in `surface_transform`.
    /// ```diff
    /// src/scene3d/placement.rs
    /// -        let on_plane = (0..placed_mesh.triangles.len())
    /// +        let on_plane = (0..1)
    /// ```
    #[test]
    fn a_triangle_of_no_area_does_not_decide_the_plane() {
        let quad = Mesh3d::quad(1.6, 0.8);
        let camera = || Camera3d::perspective([0.0, 0.0, 3.0], [0.0; 3], 0.8);
        let indices = [&[0, 0, 0], quad.indices()].concat();
        let led = Mesh3d::try_new(quad.vertices().to_vec(), indices).expect("a valid mesh");
        let placed = |mesh| {
            let (scene, size, viewport) = tilted(mesh, camera());
            scene.surface_transform(0, size, viewport)
        };
        assert_eq!(placed(led), placed(quad));
    }

    /// A surface has a texel for each point of the view that shows it, in steps, up to four for each
    /// point of the whole view, and is never smaller than it is laid out.
    ///
    /// Red-check: leave the bound out, or cut a triangle to the surface.
    /// ```diff
    /// src/scene3d/placement.rs
    /// -        if across * down <= allowed {
    /// +        if true {
    /// ```
    /// ```diff
    /// src/scene3d/placement.rs
    /// -            let [us, vs] = [0, 1].map(|axis| corners.map(|vertex| f64::from(vertex.uv[axis])));
    /// +            let [us, vs] =
    /// +                [0, 1].map(|axis| corners.map(|at| f64::from(at.uv[axis]).clamp(0.0, 1.0)));
    /// ```
    #[test]
    fn a_surface_is_as_large_as_it_is_shown() {
        let size = Size::new(100.0, 50.0);
        let viewport = Size::new(400.0, 200.0);
        let step = |steps: f64| (steps / 4.0).exp2();
        let shown = |mesh: Mesh3d, turned: Matrix4, height: f64| {
            let camera = Camera3d::orthographic([0.0, 0.0, 3.0], [0.0; 3], height / 2.0);
            let material = PbrMaterial::from_color(Color::WHITE, 0.5);
            Scene3d::new(camera)
                .with_instance(MeshInstance3d::new(mesh, material, turned))
                .surface_zoom(0, size, viewport)
        };
        let quad = || Mesh3d::quad(2.0, 1.0);
        // The quad is as high as the view divided by `height`: the surface is 50 of its 200.
        for (height, expected) in [
            (4.0, [1.0, 1.0]),
            (16.0, [1.0, 1.0]),
            (3.98, [1.0, 1.0]),
            (3.9, [step(1.0); 2]),
            (2.0, [2.0, 2.0]),
            (1.0, [4.0, 4.0]),
            (0.5, [8.0, 8.0]),
            // Eight times is 320 000 texels, the four for each of the 80 000 points.
            (0.25, [8.0, 8.0]),
        ] {
            let zoom = shown(quad(), Matrix4::IDENTITY, height);
            assert_eq!(zoom, expected, "at a height of {height}");
        }
        // Turned by 60 degrees its width is halved, and its height is not.
        let turned = Matrix4::rotation_y(PI / 3.0 + 1e-6);
        assert_eq!(shown(quad(), turned, 1.0), [2.0, 4.0]);
        // A face that is culled asks for nothing, and an unseen one neither.
        assert_eq!(shown(quad(), Matrix4::rotation_y(PI), 1.0), [1.0, 1.0]);
        let beside = Matrix4::translation(9.0, 0.0, 0.0);
        assert_eq!(shown(quad(), beside, 1.0), [1.0, 1.0]);
        // A face of a cube holds the whole surface: a unit square, here half the view high.
        assert_eq!(shown(Mesh3d::cube(1.0), Matrix4::IDENTITY, 2.0), [1.0, 2.0]);
        // Coordinates past the surface may show it again: here its second and third copies.
        let mut vertices = quad().vertices().to_vec();
        for vertex in &mut vertices {
            vertex.uv[0] = 1.0 + 2.0 * vertex.uv[0];
        }
        let copies = Mesh3d::try_new(vertices, quad().indices().to_vec()).expect("a valid mesh");
        assert_eq!(shown(copies, Matrix4::IDENTITY, 1.0), [2.0, 4.0]);
        // A bound that one axis meets at its own size is spent on the other.
        assert_eq!(
            shown(Mesh3d::quad(0.02, 1.0), Matrix4::IDENTITY, 0.02),
            [1.0, 64.0]
        );
    }

    /// A dense mesh is as large as the same mesh of fewer triangles, each looked at.
    #[test]
    fn a_dense_mesh_is_as_large_as_a_coarse_one() {
        let zoom = |sectors, stacks| {
            let camera = Camera3d::perspective([0.0, 0.0, 3.0], [0.0; 3], 0.8);
            let (scene, size, viewport) = tilted(Mesh3d::uv_sphere(1.0, sectors, stacks), camera);
            scene.surface_zoom(0, size, viewport.size())
        };
        let coarse = zoom(16, 8);
        assert!(coarse[0] > 1.0 && coarse[1] > 1.0, "{coarse:?}");
        for (sectors, stacks) in [(32, 24), (64, 64), (256, 128)] {
            let dense = zoom(sectors, stacks);
            for (dense, coarse) in dense.into_iter().zip(coarse) {
                assert!(
                    (dense / coarse).log2().abs() < 0.26,
                    "{dense} of {sectors} by {stacks} against {coarse}"
                );
            }
        }
    }

    /// Under a camera near one side of a tilted surface the nearest point shown sets its size.
    #[test]
    fn a_receding_surface_is_as_large_as_its_nearest_point() {
        let camera = Camera3d::perspective([0.0, 0.0, 3.0], [0.0; 3], 0.8);
        let (scene, size, viewport) = tilted(Mesh3d::quad(1.6, 0.8), camera);
        let placed = (scene.surface_transform(0, size, viewport)).expect("the quad is shown");
        let zoom = scene.surface_zoom(0, size, viewport.size());
        let steps = |to: f64| (0..=12).map(move |step| to * f64::from(step) / 12.0);
        let mut most = [0.0_f64; 2];
        for (u, v) in steps(size.width).flat_map(|u| steps(size.height).map(move |v| (u, v))) {
            let (x, y) = placed.transform_point(u, v);
            for (axis, (u, v)) in [(u + 1e-3, v), (u, v + 1e-3)].into_iter().enumerate() {
                let (to_x, to_y) = placed.transform_point(u, v);
                most[axis] = most[axis].max((to_x - x).hypot(to_y - y) * 1e3);
            }
        }
        for (zoom, most) in zoom.into_iter().zip(most) {
            assert!(
                zoom > 1.0 && most <= zoom * 1.001 && zoom < 1.19 * most,
                "{zoom} for {most} points a unit"
            );
        }
    }

    /// No surface is placed where there is none, or on a view of no area.
    #[test]
    fn nothing_is_placed_without_an_instance_or_an_area() {
        let camera = Camera3d::perspective([0.0, 0.0, 3.0], [0.0; 3], 0.8);
        let (scene, size, viewport) = tilted(Mesh3d::quad(1.0, 1.0), camera);
        let empty = Rect::from_ltrb(5.0, 5.0, 5.0, 50.0);
        assert_eq!(scene.surface_transform(1, size, viewport), None);
        assert_eq!(scene.surface_transform(0, Size::ZERO, viewport), None);
        assert_eq!(scene.surface_transform(0, size, empty), None);
        assert!(!scene.may_show(1, 1.0));
    }

    /// The back of a translucent face is drawn, so a ray meets it; that of an opaque one is not.
    #[test]
    fn the_back_of_a_translucent_face_is_hit() {
        let hit = |material: PbrMaterial| {
            let instance =
                MeshInstance3d::new(Mesh3d::quad(1.0, 1.0), material, Matrix4::rotation_y(PI));
            Scene3d::new(Camera3d::perspective([0.0, 0.0, 3.0], [0.0; 3], 0.8))
                .with_instance(instance)
                .raycast(
                    Point::new(50.0, 50.0),
                    Rect::from_ltrb(0.0, 0.0, 100.0, 100.0),
                )
                .is_some()
        };
        let plain = || PbrMaterial::from_color(Color::WHITE, 0.5);
        assert!(!hit(plain()));
        assert!(hit(plain().alpha_mode(AlphaMode::Blend)));
        assert!(hit(PbrMaterial::from_color(
            Color::rgba(255, 255, 255, 128),
            0.5
        )));
        assert!(hit(plain().double_sided(true)));
    }
}
