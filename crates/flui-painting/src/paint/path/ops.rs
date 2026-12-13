//! Boolean constructive planar operations (`Union`, `Intersect`, `Difference`,
//! `ReverseDifference`, `Xor`) over `Path`s via planar segment arrangement and
//! exact `kurbo` curve winding classification.

use kurbo::PathEl;

use super::{Path, PathFillType};

// The candidates the arrangement's scans visited on this thread: segment pairs, vertices near a
// snapped point, vertices near an edge and edges near a midpoint. A count of the work, not of its
// time, so a test can bound how it grows with the input on any machine and build.
#[cfg(test)]
thread_local! {
    static CANDIDATES_VISITED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn visit_candidate() {
    CANDIDATES_VISITED.with(|visited| visited.set(visited.get() + 1));
}

/// Constructive boolean operation combining two [`Path`]s.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_enums,
    reason = "boolean path algebra has five closed binary set operations"
)]
pub enum PathOp {
    /// Regions inside `self` or `other` ($A \cup B$).
    Union,
    /// Regions inside both `self` and `other` ($A \cap B$).
    Intersect,
    /// Regions inside `self` and outside `other` ($A \setminus B$).
    Difference,
    /// Regions inside `other` and outside `self` ($B \setminus A$).
    ReverseDifference,
    /// Regions inside `self` or `other`, but not both ($A \triangle B$).
    Xor,
}

impl PathOp {
    #[inline]
    const fn eval(self, in_a: bool, in_b: bool) -> bool {
        match self {
            Self::Union => in_a || in_b,
            Self::Intersect => in_a && in_b,
            Self::Difference => in_a && !in_b,
            Self::ReverseDifference => !in_a && in_b,
            Self::Xor => in_a != in_b,
        }
    }
}

const FLATTEN_TOLERANCE: f64 = 0.025;
const SNAP_EPS: f64 = 1e-6;
const PARAM_EPS: f64 = 1e-9;
const MAX_OP_COORD: f64 = 1e9;
const MAX_OP_SEGMENTS: usize = 8_192;

#[derive(Clone, Copy, Debug)]
struct RawSeg {
    p0: [f64; 2],
    p1: [f64; 2],
}

fn flatten_closed_segments(path: &Path, out: &mut Vec<RawSeg>) -> bool {
    let bounds = path.compute_bounds();
    if [bounds.left(), bounds.top(), bounds.right(), bounds.bottom()]
        .into_iter()
        .any(|v| !v.is_finite() || v.abs() > MAX_OP_COORD)
    {
        return false;
    }
    let mut start = [0.0_f64; 2];
    let mut pen = [0.0_f64; 2];
    let mut open = false;
    let mut exceeded = false;

    kurbo::flatten(
        path.geometry().elements().iter().copied(),
        FLATTEN_TOLERANCE,
        |el| {
            if exceeded {
                return;
            }
            match el {
                PathEl::MoveTo(p) => {
                    if open && hypot2(pen, start) > SNAP_EPS {
                        if out.len() >= MAX_OP_SEGMENTS {
                            exceeded = true;
                            return;
                        }
                        out.push(RawSeg { p0: pen, p1: start });
                    }
                    start = [p.x, p.y];
                    pen = start;
                    open = true;
                }
                PathEl::LineTo(p) => {
                    let next = [p.x, p.y];
                    if hypot2(pen, next) > SNAP_EPS {
                        if out.len() >= MAX_OP_SEGMENTS {
                            exceeded = true;
                            return;
                        }
                        out.push(RawSeg { p0: pen, p1: next });
                        pen = next;
                    }
                }
                PathEl::ClosePath => {
                    if open && hypot2(pen, start) > SNAP_EPS {
                        if out.len() >= MAX_OP_SEGMENTS {
                            exceeded = true;
                            return;
                        }
                        out.push(RawSeg { p0: pen, p1: start });
                    }
                    pen = start;
                    open = false;
                }
                PathEl::QuadTo(..) | PathEl::CurveTo(..) => {}
            }
        },
    );
    if !exceeded && open && hypot2(pen, start) > SNAP_EPS {
        if out.len() >= MAX_OP_SEGMENTS {
            return false;
        }
        out.push(RawSeg { p0: pen, p1: start });
    }
    !exceeded
}

#[derive(Clone, Copy)]
struct WindingSeg {
    p0: [f64; 2],
    p1: [f64; 2],
    min_y: f64,
    max_y: f64,
}

/// Implicit binary interval tree over segments sorted by `min_y`, pruning
/// subtrees whose y-span cannot cross a horizontal winding ray in `O(log S + k)`.
struct WindingTree {
    segs: Vec<WindingSeg>,
    tree_max_y: Vec<f64>,
    fill_type: PathFillType,
}

impl WindingTree {
    fn new(raw: &[RawSeg], fill_type: PathFillType) -> Self {
        let mut segs: Vec<WindingSeg> = raw
            .iter()
            .filter_map(|seg| {
                let min_y = seg.p0[1].min(seg.p1[1]);
                let max_y = seg.p0[1].max(seg.p1[1]);
                (min_y < max_y).then_some(WindingSeg {
                    p0: seg.p0,
                    p1: seg.p1,
                    min_y,
                    max_y,
                })
            })
            .collect();
        segs.sort_unstable_by(|a, b| a.min_y.total_cmp(&b.min_y));
        let mut tree_max_y = vec![f64::NEG_INFINITY; segs.len() * 4];
        if !segs.is_empty() {
            Self::build(&segs, &mut tree_max_y, 1, 0, segs.len() - 1);
        }
        Self {
            segs,
            tree_max_y,
            fill_type,
        }
    }

    fn build(segs: &[WindingSeg], tree: &mut [f64], node: usize, l: usize, r: usize) -> f64 {
        if l == r {
            let m = segs[l].max_y;
            tree[node] = m;
            return m;
        }
        let mid = l + (r - l) / 2;
        let left = Self::build(segs, tree, node * 2, l, mid);
        let right = Self::build(segs, tree, node * 2 + 1, mid + 1, r);
        let m = left.max(right);
        tree[node] = m;
        m
    }

    fn winding_in(
        segs: &[WindingSeg],
        tree: &[f64],
        node: usize,
        l: usize,
        r: usize,
        pt: [f64; 2],
    ) -> i32 {
        if segs[l].min_y > pt[1] || tree[node] <= pt[1] {
            return 0;
        }
        if l == r {
            let seg = &segs[l];
            let (x0, y0) = (seg.p0[0], seg.p0[1]);
            let (x1, y1) = (seg.p1[0], seg.p1[1]);
            if y0 <= pt[1] {
                if y1 > pt[1] && cross2(x1 - x0, y1 - y0, pt[0] - x0, pt[1] - y0) > 0.0 {
                    return 1;
                }
            } else if y1 <= pt[1] && cross2(x1 - x0, y1 - y0, pt[0] - x0, pt[1] - y0) < 0.0 {
                return -1;
            }
            return 0;
        }
        let mid = l + (r - l) / 2;
        Self::winding_in(segs, tree, node * 2, l, mid, pt)
            + Self::winding_in(segs, tree, node * 2 + 1, mid + 1, r, pt)
    }

    fn contains(&self, pt: [f64; 2]) -> bool {
        let winding = if self.segs.is_empty() {
            0
        } else {
            Self::winding_in(&self.segs, &self.tree_max_y, 1, 0, self.segs.len() - 1, pt)
        };
        match self.fill_type {
            PathFillType::NonZero => winding != 0,
            PathFillType::EvenOdd => winding.rem_euclid(2) != 0,
        }
    }
}

#[inline]
fn hypot2(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

#[inline]
fn cross2(ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    ax * by - ay * bx
}

fn segment_split_params(s1: RawSeg, s2: RawSeg, splits1: &mut Vec<f64>, splits2: &mut Vec<f64>) {
    let r = [s1.p1[0] - s1.p0[0], s1.p1[1] - s1.p0[1]];
    let s = [s2.p1[0] - s2.p0[0], s2.p1[1] - s2.p0[1]];
    let qp = [s2.p0[0] - s1.p0[0], s2.p0[1] - s1.p0[1]];
    let rxs = cross2(r[0], r[1], s[0], s[1]);
    let qpxr = cross2(qp[0], qp[1], r[0], r[1]);

    let r_len2 = r[0] * r[0] + r[1] * r[1];
    let s_len2 = s[0] * s[0] + s[1] * s[1];
    if r_len2 <= 1e-18 || s_len2 <= 1e-18 {
        return;
    }

    let scale = (r_len2 * s_len2).sqrt();
    if rxs.abs() <= 1e-11 * scale {
        // Parallel or collinear: project endpoints of each segment onto the other if collinear.
        if qpxr.abs() <= 1e-8 * r_len2.sqrt() {
            for pt in [s2.p0, s2.p1] {
                let t = ((pt[0] - s1.p0[0]) * r[0] + (pt[1] - s1.p0[1]) * r[1]) / r_len2;
                if t > PARAM_EPS && t < 1.0 - PARAM_EPS {
                    splits1.push(t);
                }
            }
            for pt in [s1.p0, s1.p1] {
                let u = ((pt[0] - s2.p0[0]) * s[0] + (pt[1] - s2.p0[1]) * s[1]) / s_len2;
                if u > PARAM_EPS && u < 1.0 - PARAM_EPS {
                    splits2.push(u);
                }
            }
        }
        return;
    }

    let t = cross2(qp[0], qp[1], s[0], s[1]) / rxs;
    let u = qpxr / rxs;
    if (-1e-7..=1.0 + 1e-7).contains(&t) && (-1e-7..=1.0 + 1e-7).contains(&u) {
        let tc = t.clamp(0.0, 1.0);
        let uc = u.clamp(0.0, 1.0);
        if tc > PARAM_EPS && tc < 1.0 - PARAM_EPS {
            splits1.push(tc);
        }
        if uc > PARAM_EPS && uc < 1.0 - PARAM_EPS {
            splits2.push(uc);
        }
    }
}

fn point_to_segment_distance(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len2 = dx * dx + dy * dy;
    if len2 <= 1e-18 {
        return hypot2(p, a);
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0);
    let proj = [a[0] + t * dx, a[1] + t * dy];
    hypot2(p, proj)
}

/// An axis-aligned box: a point when its corners coincide.
#[derive(Clone, Copy)]
struct Bounds {
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
}

impl Bounds {
    const EMPTY: Self = Self {
        min_x: f64::INFINITY,
        min_y: f64::INFINITY,
        max_x: f64::NEG_INFINITY,
        max_y: f64::NEG_INFINITY,
    };

    fn of_segment(a: [f64; 2], b: [f64; 2]) -> Self {
        Self {
            min_x: a[0].min(b[0]),
            min_y: a[1].min(b[1]),
            max_x: a[0].max(b[0]),
            max_y: a[1].max(b[1]),
        }
    }

    fn union(self, other: Self) -> Self {
        Self {
            min_x: self.min_x.min(other.min_x),
            min_y: self.min_y.min(other.min_y),
            max_x: self.max_x.max(other.max_x),
            max_y: self.max_y.max(other.max_y),
        }
    }

    /// Whether the two boxes share a point, edges included.
    fn meets(self, other: Self) -> bool {
        self.min_x <= other.max_x
            && other.min_x <= self.max_x
            && self.min_y <= other.max_y
            && other.min_y <= self.max_y
    }

    /// Whether any point of the box lies strictly closer than `reach` to `at` along each axis.
    fn within(self, at: [f64; 2], reach: f64) -> bool {
        self.min_x < at[0] + reach
            && self.max_x > at[0] - reach
            && self.min_y < at[1] + reach
            && self.max_y > at[1] - reach
    }
}

/// A static two-dimensional tree over boxes: each node bounds the boxes of its range, and its two
/// children split the range at the median centre along the node's wider side. A query descends
/// only into nodes its test admits, so it reaches the boxes near a thin or small region, not the
/// whole column of boxes that shares its x range: `O(log n + k)` for a region that meets `k`
/// boxes and is no larger than the boxes around it.
struct BoxTree {
    /// The boxes, by the index the caller gave them.
    boxes: Vec<Bounds>,
    /// The box indices, each node's range contiguous.
    order: Vec<usize>,
    nodes: Vec<BoxNode>,
}

struct BoxNode {
    bounds: Bounds,
    start: usize,
    end: usize,
    /// The node's two children, `None` for a leaf.
    children: Option<(usize, usize)>,
}

impl BoxTree {
    /// The most boxes a leaf holds.
    const LEAF: usize = 8;

    fn new(boxes: Vec<Bounds>) -> Self {
        let mut tree = Self {
            order: (0..boxes.len()).collect(),
            boxes,
            nodes: Vec::new(),
        };
        if !tree.boxes.is_empty() {
            tree.build(0, tree.boxes.len());
        }
        tree
    }

    fn build(&mut self, start: usize, end: usize) -> usize {
        let bounds = self.order[start..end]
            .iter()
            .fold(Bounds::EMPTY, |acc, &i| acc.union(self.boxes[i]));
        let node = self.nodes.len();
        self.nodes.push(BoxNode {
            bounds,
            start,
            end,
            children: None,
        });
        if end - start > Self::LEAF {
            let along_x = bounds.max_x - bounds.min_x >= bounds.max_y - bounds.min_y;
            let boxes = &self.boxes;
            let centre = |i: usize| {
                let b = boxes[i];
                if along_x {
                    b.min_x + b.max_x
                } else {
                    b.min_y + b.max_y
                }
            };
            let mid = start + (end - start) / 2;
            self.order[start..end]
                .select_nth_unstable_by(mid - start, |&a, &b| centre(a).total_cmp(&centre(b)));
            let left = self.build(start, mid);
            let right = self.build(mid, end);
            self.nodes[node].children = Some((left, right));
        }
        node
    }

    /// Call `each` with the index of every box `admits` accepts, descending only into nodes whose
    /// bounds it accepts. `admits` may narrow as `each` runs: it is asked again at each node.
    fn visit(&self, admits: impl Fn(Bounds) -> bool, mut each: impl FnMut(usize)) {
        if self.nodes.is_empty() {
            return;
        }
        let mut stack: smallvec::SmallVec<[usize; 32]> = smallvec::smallvec![0];
        while let Some(node) = stack.pop() {
            #[cfg(test)]
            visit_candidate();
            let node = &self.nodes[node];
            if !admits(node.bounds) {
                continue;
            }
            match node.children {
                Some((left, right)) => stack.extend([right, left]),
                None => {
                    for &i in &self.order[node.start..node.end] {
                        #[cfg(test)]
                        visit_candidate();
                        if admits(self.boxes[i]) {
                            each(i);
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn compute_path_op(lhs: &Path, rhs: &Path, op: PathOp) -> Option<Path> {
    if !lhs.is_finite() || !rhs.is_finite() {
        return None;
    }

    let mut lhs_segs = Vec::new();
    let mut rhs_segs = Vec::new();
    if !flatten_closed_segments(lhs, &mut lhs_segs) || !flatten_closed_segments(rhs, &mut rhs_segs)
    {
        return None;
    }
    let mut raw = Vec::with_capacity(lhs_segs.len() + rhs_segs.len());
    raw.extend_from_slice(&lhs_segs);
    raw.extend_from_slice(&rhs_segs);
    if raw.len() > MAX_OP_SEGMENTS {
        return None;
    }

    if raw.is_empty() {
        return Some(Path::with_fill_type(PathFillType::NonZero));
    }

    // 1. Sort segments by `min_x` and collect pairwise intersection split parameters with
    //    x-interval sweep pruning (`O(S log S + K)` instead of `O(S^2)`).
    raw.sort_by(|a, b| a.p0[0].min(a.p1[0]).total_cmp(&b.p0[0].min(b.p1[0])));
    let seg_count = raw.len();
    let mut splits: Vec<smallvec::SmallVec<[f64; 4]>> =
        vec![smallvec::smallvec![0.0, 1.0]; seg_count];
    let mut splits_buf_i = Vec::new();
    let mut splits_buf_j = Vec::new();
    for i in 0..seg_count {
        let b1_min = [
            raw[i].p0[0].min(raw[i].p1[0]),
            raw[i].p0[1].min(raw[i].p1[1]),
        ];
        let b1_max = [
            raw[i].p0[0].max(raw[i].p1[0]),
            raw[i].p0[1].max(raw[i].p1[1]),
        ];
        let x_limit = b1_max[0] + SNAP_EPS;
        for j in (i + 1)..seg_count {
            let b2_min_x = raw[j].p0[0].min(raw[j].p1[0]);
            if b2_min_x > x_limit {
                break;
            }
            #[cfg(test)]
            visit_candidate();
            let b2_min_y = raw[j].p0[1].min(raw[j].p1[1]);
            let b2_max_y = raw[j].p0[1].max(raw[j].p1[1]);
            if b1_max[1] + SNAP_EPS < b2_min_y || b2_max_y + SNAP_EPS < b1_min[1] {
                continue;
            }
            splits_buf_i.clear();
            splits_buf_j.clear();
            segment_split_params(raw[i], raw[j], &mut splits_buf_i, &mut splits_buf_j);
            splits[i].extend_from_slice(&splits_buf_i);
            splits[j].extend_from_slice(&splits_buf_j);
        }
    }

    // 2. Snap split endpoints into a canonical vertex table via a spatial hash grid of cell size
    //    `2 * SNAP_EPS` (returning the lowest matching index across the 3x3 neighborhood to stay
    //    bit-identical to linear order) and build unique undirected edges.
    const GRID_CELL: f64 = SNAP_EPS * 2.0;
    const INV_GRID_CELL: f64 = 1.0 / GRID_CELL;
    let mut vertices: Vec<[f64; 2]> = Vec::new();
    let mut grid: rustc_hash::FxHashMap<(i64, i64), smallvec::SmallVec<[usize; 2]>> =
        rustc_hash::FxHashMap::default();
    let mut intern_vertex = |pt: [f64; 2]| -> usize {
        let cx = (pt[0] * INV_GRID_CELL).floor() as i64;
        let cy = (pt[1] * INV_GRID_CELL).floor() as i64;
        let mut best: Option<usize> = None;
        for gx in cx.saturating_sub(1)..=cx.saturating_add(1) {
            for gy in cy.saturating_sub(1)..=cy.saturating_add(1) {
                if let Some(bucket) = grid.get(&(gx, gy)) {
                    for &idx in bucket {
                        #[cfg(test)]
                        visit_candidate();
                        if best.is_none_or(|b| idx < b) && hypot2(pt, vertices[idx]) <= SNAP_EPS {
                            best = Some(idx);
                        }
                    }
                }
            }
        }
        if let Some(idx) = best {
            return idx;
        }
        let idx = vertices.len();
        vertices.push(pt);
        grid.entry((cx, cy)).or_default().push(idx);
        idx
    };

    let mut undirected_edges: Vec<(usize, usize)> = Vec::new();
    for (seg, params) in raw.iter().zip(splits.iter_mut()) {
        params.sort_by(f64::total_cmp);
        for pair in params.windows(2) {
            let t0 = pair[0];
            let t1 = pair[1];
            if t1 - t0 <= PARAM_EPS {
                continue;
            }
            let p0 = [
                seg.p0[0] + (seg.p1[0] - seg.p0[0]) * t0,
                seg.p0[1] + (seg.p1[1] - seg.p0[1]) * t0,
            ];
            let p1 = [
                seg.p0[0] + (seg.p1[0] - seg.p0[0]) * t1,
                seg.p0[1] + (seg.p1[1] - seg.p0[1]) * t1,
            ];
            let u = intern_vertex(p0);
            let v = intern_vertex(p1);
            if u != v {
                let canonical = if u < v { (u, v) } else { (v, u) };
                undirected_edges.push(canonical);
            }
        }
    }
    undirected_edges.sort_unstable();
    undirected_edges.dedup();

    // Second pass: split any edge whose interior passes within `2 * SNAP_EPS` of an existing
    // vertex (T-junction produced by endpoint snapping), querying a 2D tree of the vertices with
    // each edge's box, so an edge reaches the vertices near it, not every vertex in its x range.
    // The vertices it finds are tried in x order, the order a scan of x-sorted vertices met them,
    // so vertices at equal parameters join the chain as they always have.
    let mut verts_by_x: Vec<(f64, f64, usize)> = vertices
        .iter()
        .enumerate()
        .map(|(idx, &[x, y])| (x, y, idx))
        .collect();
    verts_by_x.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let vertex_tree = BoxTree::new(
        verts_by_x
            .iter()
            .map(|&(x, y, _)| Bounds::of_segment([x, y], [x, y]))
            .collect(),
    );

    let mut refined_edges: Vec<(usize, usize)> = Vec::new();
    let mut chain: smallvec::SmallVec<[(f64, usize); 8]> = smallvec::SmallVec::new();
    let mut near: Vec<usize> = Vec::new();
    for &(u, v) in &undirected_edges {
        let pu = vertices[u];
        let pv = vertices[v];
        let dx = pv[0] - pu[0];
        let dy = pv[1] - pu[1];
        let len2 = dx * dx + dy * dy;
        chain.clear();
        chain.push((0.0, u));
        chain.push((1.0, v));
        let edge = Bounds::of_segment(pu, pv);
        let reach = Bounds {
            min_x: edge.min_x - GRID_CELL,
            min_y: edge.min_y - GRID_CELL,
            max_x: edge.max_x + GRID_CELL,
            max_y: edge.max_y + GRID_CELL,
        };
        near.clear();
        vertex_tree.visit(|b| b.meets(reach), |at| near.push(at));
        near.sort_unstable();
        for &at in &near {
            let (vx, vy, w) = verts_by_x[at];
            if w == u || w == v {
                continue;
            }
            let pw = [vx, vy];
            let t = ((pw[0] - pu[0]) * dx + (pw[1] - pu[1]) * dy) / len2;
            if t > PARAM_EPS && t < 1.0 - PARAM_EPS {
                let proj = [pu[0] + t * dx, pu[1] + t * dy];
                if hypot2(pw, proj) <= GRID_CELL {
                    chain.push((t, w));
                }
            }
        }
        chain.sort_by(|x, y| x.0.total_cmp(&y.0));
        for pair in chain.windows(2) {
            let a_idx = pair[0].1;
            let b_idx = pair[1].1;
            if a_idx != b_idx {
                refined_edges.push(if a_idx < b_idx {
                    (a_idx, b_idx)
                } else {
                    (b_idx, a_idx)
                });
            }
        }
    }
    refined_edges.sort_unstable();
    refined_edges.dedup();

    // 3. Classify both sides of each undirected edge via open-disk midpoint normal clearance
    //    (the nearest other edge to its midpoint, found in a 2D tree of the edges' boxes) and
    //    y-interval winding trees on `lhs` and `rhs`.
    let edge_tree = BoxTree::new(
        refined_edges
            .iter()
            .map(|&(u, v)| Bounds::of_segment(vertices[u], vertices[v]))
            .collect(),
    );
    let lhs_winding = WindingTree::new(&lhs_segs, lhs.fill_type());
    let rhs_winding = WindingTree::new(&rhs_segs, rhs.fill_type());

    let mut kept_half_edges: Vec<(usize, usize, f64)> = Vec::new();
    for (edge_idx, &(u, v)) in refined_edges.iter().enumerate() {
        let pu = vertices[u];
        let pv = vertices[v];
        let mid = [f64::midpoint(pu[0], pv[0]), f64::midpoint(pu[1], pv[1])];
        let dx = pv[0] - pu[0];
        let dy = pv[1] - pu[1];
        let len = dx.hypot(dy);
        if len <= SNAP_EPS {
            continue;
        }
        // The distance from the midpoint to the nearest other edge, at most half this edge's
        // length; a box no nearer than the best so far along an axis holds no nearer edge.
        let min_dist = std::cell::Cell::new(len * 0.5);
        edge_tree.visit(
            |b| b.within(mid, min_dist.get()),
            |other| {
                if other != edge_idx {
                    let (a, b) = refined_edges[other];
                    let d = point_to_segment_distance(mid, vertices[a], vertices[b]);
                    if d < min_dist.get() {
                        min_dist.set(d);
                    }
                }
            },
        );
        let min_dist = min_dist.get();
        let eps = (0.4 * min_dist).min(0.25 * len).max(1e-7);
        let nx = -dy / len;
        let ny = dx / len;
        let p_left = [mid[0] + eps * nx, mid[1] + eps * ny];
        let p_right = [mid[0] - eps * nx, mid[1] - eps * ny];

        let left_in = op.eval(lhs_winding.contains(p_left), rhs_winding.contains(p_left));
        let right_in = op.eval(lhs_winding.contains(p_right), rhs_winding.contains(p_right));

        if left_in && !right_in {
            kept_half_edges.push((u, v, dy.atan2(dx)));
        } else if right_in && !left_in {
            kept_half_edges.push((v, u, (-dy).atan2(-dx)));
        }
    }

    if kept_half_edges.is_empty() {
        return Some(Path::with_fill_type(PathFillType::NonZero));
    }

    // 4. Chain kept boundary half-edges into closed contours, picking the sharpest interior turn
    //    at saddle vertices so touching regions decompose into clean non-crossing contours.
    let mut outgoing: Vec<Vec<usize>> = vec![Vec::new(); vertices.len()];
    for (he_idx, &(u, _, _)) in kept_half_edges.iter().enumerate() {
        outgoing[u].push(he_idx);
    }
    for list in &mut outgoing {
        list.sort_by(|&i, &j| kept_half_edges[i].2.total_cmp(&kept_half_edges[j].2));
    }

    let mut used = vec![false; kept_half_edges.len()];
    let mut out_bez = kurbo::BezPath::new();

    for start_he in 0..kept_half_edges.len() {
        if used[start_he] {
            continue;
        }
        used[start_he] = true;
        let (start_v, mut curr_v, mut prev_angle) = kept_half_edges[start_he];
        out_bez.move_to((vertices[start_v][0], vertices[start_v][1]));
        out_bez.line_to((vertices[curr_v][0], vertices[curr_v][1]));

        let mut guard = 0usize;
        while curr_v != start_v && guard <= kept_half_edges.len() {
            guard += 1;
            let reverse_angle = if prev_angle > 0.0 {
                prev_angle - std::f64::consts::PI
            } else {
                prev_angle + std::f64::consts::PI
            };
            let candidates = &outgoing[curr_v];
            // Pick the unused outgoing half-edge that comes immediately BEFORE `reverse_angle`
            // in cyclic increasing angle order (traces the minimal interior face).
            let mut chosen: Option<usize> = None;
            let split = candidates.partition_point(|&he| kept_half_edges[he].2 < reverse_angle);
            for offset in 0..candidates.len() {
                let idx = (split + candidates.len() - 1 - offset) % candidates.len();
                let he = candidates[idx];
                if !used[he] {
                    chosen = Some(he);
                    break;
                }
            }
            let Some(next_he) = chosen else {
                break;
            };
            used[next_he] = true;
            let (_, next_v, next_angle) = kept_half_edges[next_he];
            if next_v != start_v {
                out_bez.line_to((vertices[next_v][0], vertices[next_v][1]));
            }
            curr_v = next_v;
            prev_angle = next_angle;
        }
        out_bez.close_path();
    }

    Some(Path::from_bezpath_internal(out_bez, PathFillType::NonZero))
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::Point;

    use super::{CANDIDATES_VISITED, Path, PathOp};

    /// Two orthogonal combs of `teeth` teeth each, whose teeth cross `teeth * teeth` times.
    fn combs(teeth: u32) -> (Path, Path) {
        let mut across = vec![Point::new(0.0, 0.0)];
        let mut down = vec![Point::new(0.0, 0.0)];
        for i in 0..teeth {
            let at = f64::from(i) * 4.0;
            across.extend([
                Point::new(0.0, at + 1.0),
                Point::new(260.0, at + 1.0),
                Point::new(260.0, at + 2.5),
                Point::new(0.0, at + 2.5),
            ]);
            down.extend([
                Point::new(at + 1.0, 0.0),
                Point::new(at + 1.0, 260.0),
                Point::new(at + 2.5, 260.0),
                Point::new(at + 2.5, 0.0),
            ]);
        }
        let end = f64::from(teeth) * 4.0;
        across.extend([Point::new(-6.0, end), Point::new(-6.0, 0.0)]);
        down.extend([Point::new(end, -6.0), Point::new(0.0, -6.0)]);
        (Path::polygon(&across), Path::polygon(&down))
    }

    fn candidates_visited_by_union(teeth: u32) -> u64 {
        let (across, down) = combs(teeth);
        CANDIDATES_VISITED.with(|visited| visited.set(0));
        let united = Path::op(&across, &down, PathOp::Union).expect("boolean union succeeds");
        assert!(
            united.contains(Point::new(1.75, 1.75)),
            "a crossing of two teeth is inside"
        );
        assert!(
            !united.contains(Point::new(3.25, 3.25)),
            "a gap between teeth is outside"
        );
        CANDIDATES_VISITED.with(std::cell::Cell::get)
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Path {
        Path::polygon(&[
            Point::new(x0, y0),
            Point::new(x1, y0),
            Point::new(x1, y1),
            Point::new(x0, y1),
        ])
    }

    #[test]
    fn a_union_keeps_the_sliver_of_gap_between_two_long_edges() {
        // Each long edge is classified by probing its two sides a little way from its midpoint.
        // The other square's edge is a hundredth away, so a probe that went a quarter of the
        // edge's length out would land inside the other square and drop the edge.
        let united = Path::op(
            &rect(0.0, 0.0, 100.0, 100.0),
            &rect(0.0, 100.01, 100.0, 200.0),
            PathOp::Union,
        )
        .expect("boolean union succeeds");
        assert!(united.contains(Point::new(50.0, 50.0)));
        assert!(united.contains(Point::new(50.0, 150.0)));
        assert!(
            !united.contains(Point::new(50.0, 100.005)),
            "the gap between the squares stays outside"
        );
    }

    #[test]
    fn the_union_of_two_combs_visits_far_fewer_candidates_than_a_quadratic_scan() {
        // Four times the teeth makes sixteen times the crossings, and the vertices and edges with
        // them. The vertex and edge queries descend a 2D tree to the few boxes near each edge, so
        // the candidates grow about as the crossings do, 20 times. A scan of every vertex or
        // edge against every other would visit 256 times as many; one that pruned by x alone
        // visited each edge's column of crossings, 51 times as many.
        let sparse = candidates_visited_by_union(12);
        let dense = candidates_visited_by_union(48);
        let growth = dense as f64 / sparse as f64;
        assert!(
            growth < 32.0,
            "12 teeth visit {sparse} candidates, 48 teeth {dense}: {growth:.1}x"
        );
    }
}
