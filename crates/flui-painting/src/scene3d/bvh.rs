//! Surface Area Heuristic (`SAH`) Bounding Volume Hierarchy (`BVH`) and
//! Moller-Trumbore ray-triangle hit-testing for 3D meshes and 3D-projected 2D cards.

use flui_foundation::geometry::Point;

use super::mesh::Vertex3d;

/// Normalized 3D ray `P(t) = origin + t * direction` (`t >= 0.0`).
#[derive(Clone, Copy, Debug, PartialEq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "a ray is an origin and a direction"
)]
pub struct Ray3d {
    /// Ray origin in 3D space.
    pub origin: [f64; 3],
    /// Unit-length ray direction vector.
    pub direction: [f64; 3],
}

impl Ray3d {
    /// Creates a normalized [`Ray3d`], returning `None` if `direction` is zero or non-finite.
    #[must_use]
    pub fn try_new(origin: [f64; 3], direction: [f64; 3]) -> Option<Self> {
        if !origin.iter().all(|v| v.is_finite()) || !direction.iter().all(|v| v.is_finite()) {
            return None;
        }
        let max_comp = direction[0]
            .abs()
            .max(direction[1].abs())
            .max(direction[2].abs());
        if !max_comp.is_finite() || max_comp <= 1e-12 {
            return None;
        }
        let sx = direction[0] / max_comp;
        let sy = direction[1] / max_comp;
        let sz = direction[2] / max_comp;
        let norm = (sx * sx + sy * sy + sz * sz).sqrt();
        let inv = 1.0 / norm;
        Some(Self {
            origin,
            direction: [sx * inv, sy * inv, sz * inv],
        })
    }

    /// Constructs a normalized [`Ray3d`] from `near_pt` pointing through `far_pt`.
    #[must_use]
    pub fn from_segment(near_pt: [f64; 3], far_pt: [f64; 3]) -> Option<Self> {
        Self::try_new(
            near_pt,
            [
                far_pt[0] - near_pt[0],
                far_pt[1] - near_pt[1],
                far_pt[2] - near_pt[2],
            ],
        )
    }

    /// Evaluates `origin + t * direction`.
    #[inline]
    #[must_use]
    pub fn at(&self, t: f64) -> [f64; 3] {
        [
            self.origin[0] + t * self.direction[0],
            self.origin[1] + t * self.direction[1],
            self.origin[2] + t * self.direction[2],
        ]
    }
}

/// Ray hit in a [`Mesh3d`](super::mesh::Mesh3d)'s local object space.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct MeshHit {
    /// Parametric distance `t` along the local-space ray.
    pub distance: f64,
    /// Index of the hit triangle (`0 .. index_count / 3`).
    pub triangle_index: u32,
    /// Barycentric weights `(u, v)` (`w = 1 - u - v`).
    pub barycentric: [f32; 2],
    /// Interpolated texture UV at the intersection point.
    pub uv: [f32; 2],
    /// Interpolated unit normal in local object space.
    pub normal: [f32; 3],
}

/// World-space hit result returned by [`Scene3d::raycast`](super::scene::Scene3d::raycast).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct SceneHit {
    /// World-space distance from the camera ray origin.
    pub distance: f64,
    /// Index of the hit [`MeshInstance3d`](super::scene::MeshInstance3d) in `Scene3d::instances`.
    pub instance_index: usize,
    /// Hit triangle index within the mesh.
    pub triangle_index: u32,
    /// World-space intersection coordinates.
    pub world_point: [f64; 3],
    /// World-space unit surface normal.
    pub world_normal: [f64; 3],
    /// Interpolated `[u, v]` texture coordinates on the hit triangle.
    pub uv: [f32; 2],
    /// Where the hit lands on the material's 2D surface: the part of it that shows at `uv`
    /// ([`TextureWrap::part_at`](super::TextureWrap::part_at)) times its size, in a
    /// [`LayerSurface`](super::LayerSurface)'s logical pixels or a captured picture's texels;
    /// `None` for a material without a 2D surface. A scene view enters a layer surface's
    /// subtree at this point (ADR-0436 §3).
    pub surface_2d_point: Option<Point<f64>>,
}

/// Hit result returned by [`CardScene3d::raycast`](super::scene::CardScene3d::raycast)
/// against 3D-projected 2D UI cards.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct CardHit {
    /// World-space ray distance (nearest card wins under perspective depth test).
    pub distance: f64,
    /// Index of the hit [`Card3d`](super::scene::Card3d) in `CardScene3d::cards`.
    pub card_index: usize,
    /// Hit point in the card's own 2D logical coordinates (`(0..width, 0..height)`).
    pub local_point: Point<f64>,
}

#[derive(Clone, Copy, Debug)]
struct BvhNode {
    aabb_min: [f32; 3],
    aabb_max: [f32; 3],
    /// When `tri_count > 0`, `left_or_first` is the start index into `tri_order`.
    /// When `tri_count == 0`, `left_or_first` is the left child node index and
    /// `left_or_first_right` (`right_child`) is the right child node index.
    left_or_first: u32,
    right_child: u32,
    tri_count: u32,
}

impl BvhNode {
    const fn extent(&self) -> ([f32; 3], [f32; 3]) {
        (self.aabb_min, self.aabb_max)
    }
}

/// Flattened Surface Area Heuristic (`SAH`) BVH acceleration tree for a [`Mesh3d`](super::mesh::Mesh3d).
#[derive(Clone, Debug)]
pub struct MeshBvh {
    nodes: Vec<BvhNode>,
    tri_order: Vec<u32>,
}

const LEAF_TRIS: usize = 4;
const SAH_BINS: usize = 8;
const MAX_BVH_DEPTH: usize = 48;

impl MeshBvh {
    /// Builds a binned SAH BVH over the indexed triangles `(vertices, indices)`.
    #[must_use]
    pub(crate) fn build(vertices: &[Vertex3d], indices: &[u32]) -> Self {
        let tri_count = indices.len() / 3;
        if tri_count == 0 {
            return Self {
                nodes: Vec::new(),
                tri_order: Vec::new(),
            };
        }
        let mut tri_min = Vec::with_capacity(tri_count);
        let mut tri_max = Vec::with_capacity(tri_count);
        let mut tri_centroid = Vec::with_capacity(tri_count);
        for tri in 0..tri_count {
            let p0 = vertices[indices[tri * 3] as usize].position;
            let p1 = vertices[indices[tri * 3 + 1] as usize].position;
            let p2 = vertices[indices[tri * 3 + 2] as usize].position;
            let bmin = [
                p0[0].min(p1[0]).min(p2[0]),
                p0[1].min(p1[1]).min(p2[1]),
                p0[2].min(p1[2]).min(p2[2]),
            ];
            let bmax = [
                p0[0].max(p1[0]).max(p2[0]),
                p0[1].max(p1[1]).max(p2[1]),
                p0[2].max(p1[2]).max(p2[2]),
            ];
            tri_min.push(bmin);
            tri_max.push(bmax);
            tri_centroid.push([
                f32::midpoint(bmin[0], bmax[0]),
                f32::midpoint(bmin[1], bmax[1]),
                f32::midpoint(bmin[2], bmax[2]),
            ]);
        }

        let mut tri_order: Vec<u32> = (0..tri_count as u32).collect();
        let mut nodes = Vec::with_capacity(tri_count * 2);
        let bounds = TriBounds {
            min: &tri_min,
            max: &tri_max,
            centroid: &tri_centroid,
        };
        build_recursive(&mut nodes, &mut tri_order, 0, tri_count, 0, bounds);
        Self { nodes, tri_order }
    }

    /// Number of internal and leaf BVH nodes.
    #[must_use]
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Where `ray` first meets a triangle of `shape` on one of `sides`, past every hit
    /// `is_there` refuses. `shape` is the mesh the tree was built over, as it is or bent.
    #[must_use]
    pub(super) fn intersect_shape(
        &self,
        shape: &(impl Shape + ?Sized),
        indices: &[u32],
        ray: Ray3d,
        sides: Sides,
        is_there: impl Fn(&MeshHit) -> bool,
    ) -> Option<MeshHit> {
        let inverse = ray.direction.map(|along| 1.0 / along);
        let enters = |node: u32, before: f64| {
            let (low, high) = shape.node_box(node, self.nodes.get(node as usize)?.extent());
            ray_aabb(ray.origin, inverse, low, high, before)
        };
        let mut nearest: Option<MeshHit> = None;
        let mut before = f64::INFINITY;

        // The nodes to look into, each with the distance at which the ray enters it. A node leaves
        // its place to its two children, so the stack is one longer than the tree is deep.
        let mut stack = [(0_u32, 0.0_f64); MAX_BVH_DEPTH + 2];
        stack[0].1 = enters(0, before)?;
        let mut held = 1;
        while held > 0 {
            held -= 1;
            let (at, entered) = stack[held];
            if entered > before {
                continue;
            }
            let node = &self.nodes[at as usize];
            if node.tri_count > 0 {
                let first = node.left_or_first as usize;
                for &triangle in &self.tri_order[first..first + node.tri_count as usize] {
                    if let Some(hit) = meet(
                        shape,
                        indices,
                        triangle,
                        ray,
                        sides,
                        nearest.as_ref(),
                        &is_there,
                    ) {
                        before = hit.distance;
                        nearest = Some(hit);
                    }
                }
                continue;
            }
            let mut children = [node.left_or_first, node.right_child]
                .map(|child| enters(child, before).map(|entered| (child, entered)));
            // The nearer child is looked into first.
            if let [Some(left), Some(right)] = children
                && left.1 <= right.1
            {
                children.swap(0, 1);
            }
            for child in children.into_iter().flatten() {
                stack[held] = child;
                held += 1;
            }
        }
        nearest
    }

    /// For every node, what `add` gathers from the triangles under it, those of its children brought
    /// together by `join`.
    /// The nodes are in the order of the tree.
    pub(super) fn over_triangles<T: Clone + Default>(
        &self,
        mut add: impl FnMut(&mut T, u32),
        join: impl Fn(&mut T, &T),
    ) -> Vec<T> {
        let mut found = vec![T::default(); self.nodes.len()];
        // A child stands after its parent.
        for (at, node) in self.nodes.iter().enumerate().rev() {
            let mut whole = T::default();
            if node.tri_count > 0 {
                let first = node.left_or_first as usize;
                for &triangle in &self.tri_order[first..first + node.tri_count as usize] {
                    add(&mut whole, triangle);
                }
            } else {
                join(&mut whole, &found[node.left_or_first as usize]);
                join(&mut whole, &found[node.right_child as usize]);
            }
            found[at] = whole;
        }
        found
    }
}

/// Where the vertices of a mesh stand for a ray, and how far those under a node of its tree reach.
pub(super) trait Shape {
    /// A box around the vertices under `node`, whose vertices are in `made` as the mesh was made.
    fn node_box(&self, node: u32, made: ([f32; 3], [f32; 3])) -> ([f32; 3], [f32; 3]);

    /// Where the vertex `at` stands.
    fn position(&self, at: u32) -> [f32; 3];

    /// The whole of the vertex `at`, whose place is that of [`Self::position`].
    fn vertex(&self, at: u32) -> Vertex3d;
}

/// The vertices of a mesh where it was made.
impl Shape for [Vertex3d] {
    fn node_box(&self, _: u32, made: ([f32; 3], [f32; 3])) -> ([f32; 3], [f32; 3]) {
        made
    }

    fn position(&self, at: u32) -> [f32; 3] {
        self[at as usize].position
    }

    fn vertex(&self, at: u32) -> Vertex3d {
        self[at as usize]
    }
}

/// Where `ray` meets the triangle `triangle`, nearer than `nearest` and where `is_there` says so. Of two
/// triangles met at one distance the first in the mesh is the nearer, in whatever order they are asked.
fn meet(
    shape: &(impl Shape + ?Sized),
    indices: &[u32],
    triangle: u32,
    ray: Ray3d,
    sides: Sides,
    nearest: Option<&MeshHit>,
    is_there: &impl Fn(&MeshHit) -> bool,
) -> Option<MeshHit> {
    let first = triangle as usize * 3;
    let corners = [0, 1, 2].map(|corner| indices[first + corner]);
    let [a, b, c] = corners.map(|at| shape.position(at));
    let (distance, along_b, along_c) = moller_trumbore(ray, a, b, c, sides)?;
    if nearest.is_some_and(|hit| (hit.distance, hit.triangle_index) <= (distance, triangle)) {
        return None;
    }
    let corners = corners.map(|at| shape.vertex(at));
    let mix = |of: [f32; 3]| (1.0 - along_b - along_c) * of[0] + along_b * of[1] + along_c * of[2];
    let uv = [0, 1].map(|axis| mix(corners.map(|vertex| vertex.uv[axis])));
    let normal = [0, 1, 2].map(|axis| mix(corners.map(|vertex| vertex.normal[axis])));
    let length = normal.iter().map(|part| part * part).sum::<f32>();
    let length = length.sqrt().max(1e-8);
    let hit = MeshHit {
        distance,
        triangle_index: triangle,
        barycentric: [along_b, along_c],
        uv,
        normal: normal.map(|part| part / length),
    };
    is_there(&hit).then_some(hit)
}

#[derive(Clone, Copy)]
struct TriBounds<'a> {
    min: &'a [[f32; 3]],
    max: &'a [[f32; 3]],
    centroid: &'a [[f32; 3]],
}

fn build_recursive(
    nodes: &mut Vec<BvhNode>,
    tri_order: &mut [u32],
    start: usize,
    end: usize,
    depth: usize,
    bounds: TriBounds<'_>,
) -> u32 {
    let TriBounds {
        min: tri_min,
        max: tri_max,
        centroid: tri_centroid,
    } = bounds;
    let node_idx = nodes.len() as u32;
    let mut bmin = [f32::INFINITY; 3];
    let mut bmax = [f32::NEG_INFINITY; 3];
    let mut cmin = [f32::INFINITY; 3];
    let mut cmax = [f32::NEG_INFINITY; 3];

    for &tri in &tri_order[start..end] {
        let t = tri as usize;
        for axis in 0..3 {
            bmin[axis] = bmin[axis].min(tri_min[t][axis]);
            bmax[axis] = bmax[axis].max(tri_max[t][axis]);
            cmin[axis] = cmin[axis].min(tri_centroid[t][axis]);
            cmax[axis] = cmax[axis].max(tri_centroid[t][axis]);
        }
    }

    let count = end - start;
    nodes.push(BvhNode {
        aabb_min: bmin,
        aabb_max: bmax,
        left_or_first: start as u32,
        right_child: 0,
        tri_count: count as u32,
    });

    if count <= LEAF_TRIS || depth >= MAX_BVH_DEPTH {
        return node_idx;
    }

    // Evaluate binned SAH across X, Y, Z axes in f64 to avoid overflow near f32::MAX.
    let parent_area = half_area_f64(bmin, bmax).max(1e-12);
    let leaf_cost = count as f64;
    let mut best_cost = leaf_cost;
    let mut best_axis = None;
    let mut best_split_pos = 0.0_f64;

    for axis in 0..3 {
        let extent = f64::from(cmax[axis]) - f64::from(cmin[axis]);
        if !extent.is_finite() || extent <= 1e-6 {
            continue;
        }
        let mut bin_count = [0u32; SAH_BINS];
        let mut bin_min = [[f32::INFINITY; 3]; SAH_BINS];
        let mut bin_max = [[f32::NEG_INFINITY; 3]; SAH_BINS];

        let scale = (SAH_BINS as f64) / extent;
        for &tri in &tri_order[start..end] {
            let idx = tri as usize;
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped into 0..SAH_BINS"
            )]
            let bin = (((f64::from(tri_centroid[idx][axis]) - f64::from(cmin[axis])) * scale)
                .clamp(0.0, (SAH_BINS - 1) as f64)) as usize;
            bin_count[bin] += 1;
            for k in 0..3 {
                bin_min[bin][k] = bin_min[bin][k].min(tri_min[idx][k]);
                bin_max[bin][k] = bin_max[bin][k].max(tri_max[idx][k]);
            }
        }

        let mut left_area = [0.0_f64; SAH_BINS - 1];
        let mut left_tris = [0u32; SAH_BINS - 1];
        let mut cur_min = [f32::INFINITY; 3];
        let mut cur_max = [f32::NEG_INFINITY; 3];
        let mut cur_cnt = 0u32;
        for i in 0..(SAH_BINS - 1) {
            if bin_count[i] > 0 {
                cur_cnt += bin_count[i];
                for k in 0..3 {
                    cur_min[k] = cur_min[k].min(bin_min[i][k]);
                    cur_max[k] = cur_max[k].max(bin_max[i][k]);
                }
            }
            left_tris[i] = cur_cnt;
            left_area[i] = if cur_cnt > 0 {
                half_area_f64(cur_min, cur_max)
            } else {
                0.0
            };
        }

        cur_min = [f32::INFINITY; 3];
        cur_max = [f32::NEG_INFINITY; 3];
        cur_cnt = 0;
        for i in (1..SAH_BINS).rev() {
            if bin_count[i] > 0 {
                cur_cnt += bin_count[i];
                for k in 0..3 {
                    cur_min[k] = cur_min[k].min(bin_min[i][k]);
                    cur_max[k] = cur_max[k].max(bin_max[i][k]);
                }
            }
            let lc = left_tris[i - 1];
            if lc > 0 && cur_cnt > 0 {
                let ra = half_area_f64(cur_min, cur_max);
                let cost = 0.5
                    + (left_area[i - 1] * f64::from(lc) + ra * f64::from(cur_cnt)) / parent_area;
                if cost < best_cost {
                    best_cost = cost;
                    best_axis = Some(axis);
                    best_split_pos = f64::from(cmin[axis]) + extent * (i as f64 / SAH_BINS as f64);
                }
            }
        }
    }

    let (split_axis, split_pos) = if let Some(axis) = best_axis {
        (axis, best_split_pos)
    } else {
        // Fallback median split along widest centroid axis when SAH stays flat.
        let mut widest = 0;
        if (f64::from(cmax[1]) - f64::from(cmin[1]))
            > (f64::from(cmax[widest]) - f64::from(cmin[widest]))
        {
            widest = 1;
        }
        if (f64::from(cmax[2]) - f64::from(cmin[2]))
            > (f64::from(cmax[widest]) - f64::from(cmin[widest]))
        {
            widest = 2;
        }
        let span = f64::from(cmax[widest]) - f64::from(cmin[widest]);
        if !span.is_finite() || span <= 1e-6 {
            return node_idx;
        }
        (
            widest,
            f64::midpoint(f64::from(cmin[widest]), f64::from(cmax[widest])),
        )
    };

    // Partition `tri_order[start..end]` in place around `split_pos`.
    let mut mid = start;
    for i in start..end {
        if f64::from(tri_centroid[tri_order[i] as usize][split_axis]) < split_pos {
            tri_order.swap(i, mid);
            mid += 1;
        }
    }
    if mid == start || mid == end {
        mid = start + count / 2;
    }

    let left_child = build_recursive(nodes, tri_order, start, mid, depth + 1, bounds);
    let right_child = build_recursive(nodes, tri_order, mid, end, depth + 1, bounds);
    nodes[node_idx as usize].left_or_first = left_child;
    nodes[node_idx as usize].right_child = right_child;
    nodes[node_idx as usize].tri_count = 0;
    node_idx
}

#[inline]
fn half_area_f64(bmin: [f32; 3], bmax: [f32; 3]) -> f64 {
    let dx = (f64::from(bmax[0]) - f64::from(bmin[0])).max(0.0);
    let dy = (f64::from(bmax[1]) - f64::from(bmin[1])).max(0.0);
    let dz = (f64::from(bmax[2]) - f64::from(bmin[2])).max(0.0);
    dx * dy + dy * dz + dz * dx
}

#[inline]
fn ray_aabb(
    origin: [f64; 3],
    inv_dir: [f64; 3],
    bmin: [f32; 3],
    bmax: [f32; 3],
    max_t: f64,
) -> Option<f64> {
    let mut tmin = 0.0_f64;
    let mut tmax = max_t;
    for axis in 0..3 {
        let min_v = f64::from(bmin[axis]) - 1e-7;
        let max_v = f64::from(bmax[axis]) + 1e-7;
        if !inv_dir[axis].is_finite() {
            if origin[axis] < min_v || origin[axis] > max_v {
                return None;
            }
            continue;
        }
        let t1 = (min_v - origin[axis]) * inv_dir[axis];
        let t2 = (max_v - origin[axis]) * inv_dir[axis];
        let near = t1.min(t2);
        let far = t1.max(t2);
        tmin = tmin.max(near);
        tmax = tmax.min(far);
        if tmax < tmin {
            return None;
        }
    }
    Some(tmin)
}

/// The triangles a ray may meet, by the side they turn to it.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Sides {
    /// Either side.
    Both,
    /// The front alone: the side its corners go around counter-clockwise.
    Front,
    /// The side its corners go around clockwise, which is the front of a mesh its pose has mirrored.
    MirroredFront,
}

impl Sides {
    /// The front alone where `cull_backfaces`, and either side otherwise.
    pub(crate) const fn unmirrored(cull_backfaces: bool) -> Self {
        if cull_backfaces {
            Self::Front
        } else {
            Self::Both
        }
    }
}

/// Watertight-tolerant `f64` Moller-Trumbore ray-triangle intersection.
pub(crate) fn moller_trumbore(
    ray: Ray3d,
    v0: [f32; 3],
    v1: [f32; 3],
    v2: [f32; 3],
    sides: Sides,
) -> Option<(f64, f32, f32)> {
    let p0 = [f64::from(v0[0]), f64::from(v0[1]), f64::from(v0[2])];
    let e1 = [
        f64::from(v1[0]) - p0[0],
        f64::from(v1[1]) - p0[1],
        f64::from(v1[2]) - p0[2],
    ];
    let e2 = [
        f64::from(v2[0]) - p0[0],
        f64::from(v2[1]) - p0[1],
        f64::from(v2[2]) - p0[2],
    ];
    let pvec = cross3(ray.direction, e2);
    let det = dot3(e1, pvec);
    let towards = match sides {
        Sides::Both => det.abs(),
        Sides::Front => det,
        Sides::MirroredFront => -det,
    };
    if towards <= 1e-10 {
        return None;
    }
    let inv_det = 1.0 / det;
    let tvec = [
        ray.origin[0] - p0[0],
        ray.origin[1] - p0[1],
        ray.origin[2] - p0[2],
    ];
    let bary_u = dot3(tvec, pvec) * inv_det;
    if !(-1e-6..=1.0 + 1e-6).contains(&bary_u) {
        return None;
    }
    let qvec = cross3(tvec, e1);
    let bary_v = dot3(ray.direction, qvec) * inv_det;
    if bary_v < -1e-6 || (bary_u + bary_v) > 1.0 + 1e-6 {
        return None;
    }
    let hit_t = dot3(e2, qvec) * inv_det;
    if hit_t < 1e-6 || !hit_t.is_finite() {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "barycentrics lie in [0, 1]"
    )]
    Some((
        hit_t,
        bary_u.clamp(0.0, 1.0) as f32,
        bary_v.clamp(0.0, 1.0) as f32,
    ))
}

#[inline]
fn dot3(lhs: [f64; 3], rhs: [f64; 3]) -> f64 {
    lhs[0] * rhs[0] + lhs[1] * rhs[1] + lhs[2] * rhs[2]
}

#[inline]
fn cross3(lhs: [f64; 3], rhs: [f64; 3]) -> [f64; 3] {
    [
        lhs[1] * rhs[2] - lhs[2] * rhs[1],
        lhs[2] * rhs[0] - lhs[0] * rhs[2],
        lhs[0] * rhs[1] - lhs[1] * rhs[0],
    ]
}
