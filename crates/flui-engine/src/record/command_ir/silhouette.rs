//! The shape a path's shadow and a blurred path are cut from (ADR-0428 §1).

use flui_foundation::geometry::Rect;

use crate::{
    record::{budget::BudgetVec, vertex::Vertex},
    resources::{generation::Generation, recency::EntryId},
};

/// What a [`PathShadowOp`](super::PathShadowOp) rasterises into its mask.
#[derive(Clone)]
pub(crate) enum Silhouette {
    /// The tiles the path cache keeps: a texel at the edge holds the share of it the path covers,
    /// or all or nothing for a paint without anti-aliasing.
    Tiles {
        slot: EntryId,
        generation: Generation,
        place: TilePlacement,
    },
    /// Triangles in device pixels of the root attachment, for a path the tiles refuse: a texel
    /// holds all or nothing.
    Triangles {
        vertices: BudgetVec<Vertex>,
        /// 0-based triangle indices into `vertices`.
        indices: BudgetVec<u32>,
    },
}

/// Where the tile space of a path lies on the device: `linear` is `[xx, xy, yx, yy]`, the device
/// pixels a tile unit takes along x and then along y, and `origin` where tile space starts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TilePlacement {
    pub(crate) linear: [f64; 4],
    pub(crate) origin: [f64; 2],
}

impl TilePlacement {
    /// The box on the device around the box `[left, top, right, bottom]` of tile space.
    pub(crate) fn bounds_of(&self, [left, top, right, bottom]: [f64; 4]) -> Rect<f64> {
        let [xx, xy, yx, yy] = self.linear;
        // Along each device axis the box reaches as far as the sum of what its two sides do.
        let span = |across: f64, down: f64, origin: f64| {
            let (a, b) = (left * across, right * across);
            let (c, d) = (top * down, bottom * down);
            (origin + a.min(b) + c.min(d), origin + a.max(b) + c.max(d))
        };
        let (x0, x1) = span(xx, yx, self.origin[0]);
        let (y0, y1) = span(xy, yy, self.origin[1]);
        Rect::from_ltrb(x0, y0, x1, y1)
    }
}
