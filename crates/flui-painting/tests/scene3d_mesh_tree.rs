//! The search tree of a mesh finds what asking every triangle would, and splits where the surface
//! area heuristic says.

use flui_painting::scene3d::{Mesh3d, Ray3d, Vertex3d};

/// Numbers from -1 to 1 that are the same in every run.
struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 8) as f32 / (1 << 23) as f32 - 1.0
    }

    fn point(&mut self, reach: f32) -> [f32; 3] {
        std::array::from_fn(|_| self.next() * reach)
    }
}

/// `count` small triangles in a box of 4, no two alike.
fn scattered(count: usize) -> Vec<Vertex3d> {
    let mut noise = Noise(7);
    (0..count)
        .flat_map(|_| {
            let middle = noise.point(2.0);
            [(); 3].map(|()| {
                let corner = noise.point(0.4);
                Vertex3d {
                    position: std::array::from_fn(|axis| middle[axis] + corner[axis]),
                    normal: [0.0, 0.0, 1.0],
                    tangent: [1.0, 0.0, 0.0, 1.0],
                    uv: [0.0, 0.0],
                }
            })
        })
        .collect()
}

/// A ray through a mesh meets the triangle that is the nearest when each is asked alone, as a mesh
/// of its own.
///
/// Red-check: leave the far end out of a box that grows.
/// ```diff
/// src/scene3d/bvh.rs
/// -            max: std::array::from_fn(|axis| more(other.max[axis], self.max[axis])),
/// +            max: self.max,
/// ```
#[test]
fn a_ray_meets_the_nearest_of_all_triangles() {
    let vertices = scattered(300);
    let whole = Mesh3d::try_new(vertices.clone(), (0..900).collect()).expect("a mesh of 300");
    let alone: Vec<_> = vertices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|corners| Mesh3d::try_new(corners.to_vec(), vec![0, 1, 2]).expect("a mesh of one"))
        .collect();
    let mut noise = Noise(11);
    let mut met = 0;
    for _ in 0..200 {
        let from = noise.point(1.0).map(|axis| f64::from(axis) * 6.0);
        let to = noise.point(2.0).map(f64::from);
        let ray = Ray3d::from_segment(from, to).expect("two different points");
        let nearest = alone
            .iter()
            .enumerate()
            .filter_map(|(triangle, mesh)| Some((mesh.raycast(ray, false)?.distance, triangle)))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let found = whole
            .raycast(ray, false)
            .map(|hit| (hit.distance, hit.triangle_index as usize));
        assert_eq!(found, nearest);
        met += usize::from(found.is_some());
    }
    assert!(met > 50, "only {met} rays met anything");
}

/// The nodes of a tree say where it split. A sphere's was counted when each axis was cut into eight
/// slices of their own pass, so a cheaper way to weigh them has to choose the same places.
///
/// Red-check: leave the last place between two slices out.
/// ```diff
/// src/scene3d/bvh.rs
/// -        for place in (1..SAH_BINS).rev() {
/// +        for place in (1..SAH_BINS - 1).rev() {
/// ```
#[test]
fn a_sphere_splits_where_the_heuristic_says() {
    assert_eq!(Mesh3d::uv_sphere(0.6, 64, 32).bvh().node_count(), 2367);
}

/// Triangles whose centres are one point cannot be told apart by place: they stay one leaf, and a
/// ray meets the first of them.
#[test]
fn triangles_on_one_centre_stay_together() {
    let corners = &scattered(1)[..];
    let mesh = Mesh3d::try_new(corners.repeat(20), (0..60).collect()).expect("a mesh of twenty");
    assert_eq!(mesh.bvh().node_count(), 1);
}
