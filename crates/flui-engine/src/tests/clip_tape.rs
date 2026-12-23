//! The coverage a clip mask resolves, counted sample by sample on the CPU:
//! the membership rules of `clip_mask.wgsl` in `f32`, with every node and
//! every edge asked at every sample and nothing decided for a pixel as a
//! whole.

use crate::replay::clip_mask::{MaskEdge, MaskMapping, MaskNode};

const RECT: u32 = 0;
const SUPERELLIPSE: u32 = 2;
const PATH: u32 = 3;

/// A tape and the mask it resolves over.
pub(crate) struct Tape {
    pub(crate) nodes: Vec<MaskNode>,
    pub(crate) edges: Vec<MaskEdge>,
    pub(crate) mapping: MaskMapping,
}

impl Tape {
    pub(crate) fn over(width: u32, height: u32) -> Self {
        Self {
            nodes: Vec::new(),
            edges: Vec::new(),
            mapping: MaskMapping {
                attachment_to_root: [1.0, 0.0, 0.0, 1.0],
                translation: [0.0; 4],
                extent_counts: [width, height, 0, 0],
                interior: [[0; 4]; 2],
            },
        }
    }

    pub(crate) fn shape(mut self, kind: u32, bounds: [f32; 4], radius: f32) -> Self {
        self.nodes.push(MaskNode {
            bounds,
            radii_x: [radius; 4],
            radii_y: [radius; 4],
            inverse: [1.0, 0.0, 0.0, 1.0],
            translation: [0.0; 4],
            meta: [kind, 0, 0, 0],
            path_range: [0; 4],
        });
        self
    }

    /// A path of closed `contours`.
    pub(crate) fn path(mut self, contours: &[Vec<[f32; 2]>]) -> Self {
        let first = self.edges.len();
        for contour in contours {
            for (at, from) in contour.iter().enumerate() {
                let to = contour[(at + 1) % contour.len()];
                self.edges.push(MaskEdge([from[0], from[1], to[0], to[1]]));
            }
        }
        self = self.shape(PATH, [0.0; 4], 0.0);
        let node = self.last();
        node.path_range = [first as u32, 0, 0, 0];
        let count = self.edges.len() - first;
        self.last().path_range[1] = count as u32;
        self
    }

    fn last(&mut self) -> &mut MaskNode {
        self.nodes.last_mut().expect("a node was added")
    }

    fn root(&self, x: f32, y: f32) -> [f32; 2] {
        let [m0, m1, m2, m3] = self.mapping.attachment_to_root;
        let [tx, ty, ox, oy] = self.mapping.translation;
        let (x, y) = (x + ox, y + oy);
        [m0 * x + m2 * y + tx, m1 * x + m3 * y + ty]
    }
}

fn local(node: &MaskNode, root: [f32; 2]) -> [f32; 2] {
    let [i0, i1, i2, i3] = node.inverse;
    [
        i0 * root[0] + i2 * root[1] + node.translation[0],
        i1 * root[0] + i3 * root[1] + node.translation[1],
    ]
}

fn winding(edge: [f32; 4], p: [f32; 2]) -> i32 {
    let [x0, y0, x1, y1] = edge;
    let cross = (x1 - x0) * (p[1] - y0) - (p[0] - x0) * (y1 - y0);
    if y0 <= p[1] && y1 > p[1] {
        i32::from(cross > 0.0)
    } else if y1 <= p[1] && y0 > p[1] {
        -i32::from(cross < 0.0)
    } else {
        0
    }
}

fn winding_passes(node: &MaskNode, winding: i32) -> bool {
    let inside = if node.meta[3] == 1 {
        winding & 1 != 0
    } else {
        winding != 0
    };
    inside != (node.meta[1] == 1)
}

fn shape_passes(node: &MaskNode, p: [f32; 2]) -> bool {
    let [left, top, width, height] = node.bounds;
    let (right, bottom) = (left + width, top + height);
    let mut inside = p[0] >= left && p[1] >= top && p[0] < right && p[1] < bottom;
    if node.meta[0] != RECT {
        for corner in 0..4 {
            let (rx, ry) = (node.radii_x[corner], node.radii_y[corner]);
            if rx <= 0.0 || ry <= 0.0 {
                continue;
            }
            let dx = if corner == 1 || corner == 2 {
                p[0] - (right - rx)
            } else {
                (left + rx) - p[0]
            };
            let dy = if corner >= 2 {
                p[1] - (bottom - ry)
            } else {
                (top + ry) - p[1]
            };
            if dx > 0.0 && dy > 0.0 {
                let (x, y) = ((dx / rx) * (dx / rx), (dy / ry) * (dy / ry));
                let norm = if node.meta[0] == SUPERELLIPSE {
                    x * x + y * y
                } else {
                    x + y
                };
                inside &= norm <= 1.0;
            }
        }
    }
    inside != (node.meta[1] == 1)
}

/// The points of a pixel its samples test, in root space: where an
/// antialiased node is asked, and the centre, where a hard one is.
pub(crate) fn points(tape: &Tape, x: u32, y: u32) -> Vec<([f32; 2], [f32; 2])> {
    let (x, y) = (x as f32, y as f32);
    let centre = tape.root(x + 0.5, y + 0.5);
    if tape.nodes.iter().all(|node| node.meta[2] == 1) {
        return vec![(centre, centre)];
    }
    (0..64)
        .map(|s| {
            let (sx, sy) = ((s % 8) as f32, (s / 8) as f32);
            let at = tape.root(x + (sx + 0.5) / 8.0, y + (sy + 0.5) / 8.0);
            (at, centre)
        })
        .collect()
}

fn point_for(node: &MaskNode, (sample, centre): ([f32; 2], [f32; 2])) -> [f32; 2] {
    local(node, if node.meta[2] == 1 { centre } else { sample })
}

/// Whether the whole tape passes a point: every node, every edge.
pub(crate) fn tape_passes(tape: &Tape, at: ([f32; 2], [f32; 2])) -> bool {
    tape.nodes.iter().all(|node| {
        let p = point_for(node, at);
        if node.meta[0] != PATH {
            return shape_passes(node, p);
        }
        let [first, count, ..] = node.path_range.map(|at| at as usize);
        let around = tape.edges[first..first + count]
            .iter()
            .map(|edge| winding(edge.0, p))
            .sum();
        winding_passes(node, around)
    })
}

/// A fixed linear congruential sequence: the same tapes on every run.
pub(crate) struct Sequence(pub(crate) u64);

impl Sequence {
    fn unit(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 40) as f32 / (1_u64 << 24) as f32
    }

    fn within(&mut self, low: f32, high: f32) -> f32 {
        low + self.unit() * (high - low)
    }

    fn below(&mut self, count: u32) -> u32 {
        ((self.unit() * count as f32) as u32).min(count - 1)
    }

    /// Any affine map a clip may hold: turned, sheared, flipped and scaled.
    fn linear(&mut self) -> [f32; 4] {
        match self.below(4) {
            0 => [1.0, 0.0, 0.0, 1.0],
            1 => [self.within(0.4, 2.5), 0.0, 0.0, -self.within(0.4, 2.5)],
            _ => {
                let (sin, cos) = self.within(0.0, 6.3).sin_cos();
                let (x, y) = (self.within(0.4, 2.0), self.within(0.4, 2.0));
                [x * cos, x * sin, -y * sin, y * cos]
            }
        }
    }

    fn contour(&mut self) -> Vec<[f32; 2]> {
        let points = 3 + self.below(14);
        // Whole coordinates put vertices and edges on one another.
        let whole = self.below(3) == 0;
        (0..points)
            .map(|_| {
                let point = [self.within(-20.0, 68.0), self.within(-20.0, 60.0)];
                if whole { point.map(f32::round) } else { point }
            })
            .collect()
    }

    /// Four radii along two facing sides `length` long, pairs `(0, 1)` and
    /// `(2, 3)` on one side each: zero or up to the whole side, two that share
    /// one no longer than it together.
    fn radii(&mut self, length: f32) -> [f32; 4] {
        let [near, far] = [self.unit(), self.unit()];
        [near, 1.0 - near, far, 1.0 - far]
            .map(|share| share * length * self.within(-0.2, 1.0).max(0.0))
    }

    /// Rectangles and paths whose edges and vertices lie on samples of the
    /// mask, where each edge counts for one of its two sides. The coordinates
    /// and their products are exact in `f32`.
    pub(crate) fn tape_on_samples(&mut self) -> Tape {
        let mut tape = Tape::over(24, 20);
        for _ in 0..=self.below(2) {
            let mut on_sample = |most: f32| (self.within(0.0, most) * 8.0).floor() / 8.0 + 0.0625;
            tape = if on_sample(1.0) < 0.5 {
                let [left, top] = [on_sample(8.0), on_sample(8.0)];
                let [right, bottom] = [on_sample(12.0) + 10.0, on_sample(8.0) + 10.0];
                tape.shape(RECT, [left, top, right - left, bottom - top], 0.0)
            } else {
                // Level and upright edges in turn, the closing one apart.
                let mut at = [on_sample(24.0), on_sample(20.0)];
                let contour = (0..4 + on_sample(8.0) as usize)
                    .map(|point| {
                        let axis = point % 2;
                        at[axis] = on_sample([24.0, 20.0][axis]);
                        at
                    })
                    .collect();
                tape.path(&[contour])
            };
            let even_odd = self.below(2);
            let subtracted = u32::from(self.below(3) == 0);
            let node = tape.last();
            node.meta[1] = subtracted;
            node.meta[3] = even_odd;
        }
        tape
    }

    /// One to three nodes of any kind over a small mask, mapped in every third
    /// case, every node hard in each seventh, and in each tenth after 40 that
    /// hold the mask whole.
    pub(crate) fn tape(&mut self, case: usize) -> Tape {
        let mut tape = Tape::over(48, 40);
        if case % 10 == 9 {
            for _ in 0..40 {
                tape = tape.shape(RECT, [-1e4, -1e4, 2e4, 2e4], 0.0);
            }
        }
        if case % 3 == 2 {
            tape.mapping.attachment_to_root = self.linear();
            tape.mapping.translation = [
                self.within(-20.0, 40.0),
                self.within(-20.0, 40.0),
                self.within(0.0, 90.0).floor(),
                self.within(0.0, 90.0).floor(),
            ];
        }
        let all_hard = case % 7 == 6;
        for _ in 0..=self.below(3) {
            tape = match self.below(4) {
                PATH => {
                    let contours: Vec<_> = (0..=self.below(3)).map(|_| self.contour()).collect();
                    tape.path(&contours)
                }
                kind => {
                    let bounds = [
                        self.within(-10.0, 20.0),
                        self.within(-10.0, 20.0),
                        self.within(4.0, 60.0),
                        self.within(4.0, 60.0),
                    ];
                    let mut tape = tape.shape(kind, bounds, 0.0);
                    // The corners are top left, top right, bottom right and
                    // bottom left.
                    let radii_x = self.radii(bounds[2]);
                    let [top_left, bottom_left, top_right, bottom_right] = self.radii(bounds[3]);
                    let node = tape.last();
                    node.radii_x = radii_x;
                    node.radii_y = [top_left, top_right, bottom_right, bottom_left];
                    tape
                }
            };
            let linear = self.linear();
            let translation = [self.within(-8.0, 24.0), self.within(-8.0, 24.0), 0.0, 0.0];
            let meta = [
                u32::from(self.below(3) == 0),
                u32::from(all_hard || self.below(4) == 0),
                self.below(2),
            ];
            let node = tape.last();
            node.inverse = linear;
            node.translation = translation;
            node.meta[1..].copy_from_slice(&meta);
        }
        tape
    }
}
