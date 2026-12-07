//! Boolean constructive planar operations (`Union`, `Intersect`, `Difference`,
//! `ReverseDifference`, `Xor`) over `Path`s via planar segment arrangement and
//! exact `kurbo` curve winding classification.

use kurbo::PathEl;

use super::{Path, PathFillType};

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

fn flattened_contains(segs: &[RawSeg], fill_type: PathFillType, pt: [f64; 2]) -> bool {
    let mut winding = 0i32;
    for seg in segs {
        let (x0, y0) = (seg.p0[0], seg.p0[1]);
        let (x1, y1) = (seg.p1[0], seg.p1[1]);
        if y0 <= pt[1] {
            if y1 > pt[1] && cross2(x1 - x0, y1 - y0, pt[0] - x0, pt[1] - y0) > 0.0 {
                winding += 1;
            }
        } else if y1 <= pt[1] && cross2(x1 - x0, y1 - y0, pt[0] - x0, pt[1] - y0) < 0.0 {
            winding -= 1;
        }
    }
    match fill_type {
        PathFillType::NonZero => winding != 0,
        PathFillType::EvenOdd => winding.rem_euclid(2) != 0,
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

    // 1. Collect all pairwise intersection split parameters per segment.
    let seg_count = raw.len();
    let mut splits: Vec<Vec<f64>> = vec![vec![0.0, 1.0]; seg_count];
    for i in 0..seg_count {
        let b1_min = [
            raw[i].p0[0].min(raw[i].p1[0]),
            raw[i].p0[1].min(raw[i].p1[1]),
        ];
        let b1_max = [
            raw[i].p0[0].max(raw[i].p1[0]),
            raw[i].p0[1].max(raw[i].p1[1]),
        ];
        for j in (i + 1)..seg_count {
            let b2_min = [
                raw[j].p0[0].min(raw[j].p1[0]),
                raw[j].p0[1].min(raw[j].p1[1]),
            ];
            let b2_max = [
                raw[j].p0[0].max(raw[j].p1[0]),
                raw[j].p0[1].max(raw[j].p1[1]),
            ];
            if b1_max[0] + SNAP_EPS < b2_min[0]
                || b2_max[0] + SNAP_EPS < b1_min[0]
                || b1_max[1] + SNAP_EPS < b2_min[1]
                || b2_max[1] + SNAP_EPS < b1_min[1]
            {
                continue;
            }
            let (left, right) = splits.split_at_mut(j);
            segment_split_params(raw[i], raw[j], &mut left[i], &mut right[0]);
        }
    }

    // 2. Snap split endpoints into a canonical vertex table and build unique undirected edges.
    let mut vertices: Vec<[f64; 2]> = Vec::new();
    let mut intern_vertex = |pt: [f64; 2]| -> usize {
        for (idx, &existing) in vertices.iter().enumerate() {
            if hypot2(pt, existing) <= SNAP_EPS {
                return idx;
            }
        }
        let idx = vertices.len();
        vertices.push(pt);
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

    // Second pass: split any edge whose interior passes within `SNAP_EPS` of an existing vertex
    // (T-junction produced by endpoint snapping).
    let mut refined_edges: Vec<(usize, usize)> = Vec::new();
    for &(u, v) in &undirected_edges {
        let pu = vertices[u];
        let pv = vertices[v];
        let dx = pv[0] - pu[0];
        let dy = pv[1] - pu[1];
        let len2 = dx * dx + dy * dy;
        let mut chain: Vec<(f64, usize)> = vec![(0.0, u), (1.0, v)];
        for (w, &pw) in vertices.iter().enumerate() {
            if w == u || w == v {
                continue;
            }
            let t = ((pw[0] - pu[0]) * dx + (pw[1] - pu[1]) * dy) / len2;
            if t > PARAM_EPS && t < 1.0 - PARAM_EPS {
                let proj = [pu[0] + t * dx, pu[1] + t * dy];
                if hypot2(pw, proj) <= SNAP_EPS * 2.0 {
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
    //    and exact `kurbo` curve containment on `a` and `b`.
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
        let mut min_dist = len * 0.5;
        for (other_idx, &(ou, ov)) in refined_edges.iter().enumerate() {
            if other_idx == edge_idx {
                continue;
            }
            let d = point_to_segment_distance(mid, vertices[ou], vertices[ov]);
            if d < min_dist {
                min_dist = d;
            }
        }
        let eps = (0.4 * min_dist).min(0.25 * len).max(1e-7);
        let nx = -dy / len;
        let ny = dx / len;
        let p_left = [mid[0] + eps * nx, mid[1] + eps * ny];
        let p_right = [mid[0] - eps * nx, mid[1] - eps * ny];

        let left_in = op.eval(
            flattened_contains(&lhs_segs, lhs.fill_type(), p_left),
            flattened_contains(&rhs_segs, rhs.fill_type(), p_left),
        );
        let right_in = op.eval(
            flattened_contains(&lhs_segs, lhs.fill_type(), p_right),
            flattened_contains(&rhs_segs, rhs.fill_type(), p_right),
        );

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
