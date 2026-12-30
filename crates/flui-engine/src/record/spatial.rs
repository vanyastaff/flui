//! Recorded 3D spatial operation IR types (`SpatialOp`, `SpatialPayload`,
//! `IsolatedSurface`) stored in `DrawItem::Spatial` (ADR-0458 §3 M9).

use std::sync::Arc;

use flui_foundation::geometry::Rect;
use flui_painting::{
    scene3d::{CardScene3d, Scene3d},
    styling::Color,
};

use crate::record::command_ir::{DrawItem, GroupClip, ScissorRect, SealedSegment, ShownContent};

/// Self-contained 2D offscreen recording produced at record time for a live 2D
/// `DisplayList` texture on a 3D PBR mesh or a `Card3d`.
pub(crate) struct IsolatedSurface {
    pub(crate) items: Vec<DrawItem>,
    pub(crate) final_segment: SealedSegment,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// One card of a `CardScene3d` its view shows.
pub(crate) struct CardDraw {
    /// The card's place in the group.
    pub(crate) card: u32,
    /// The surface its picture is in, or `None` when it samples an `Image`.
    pub(crate) surface: Option<u16>,
    /// The scale, then the offset, from the card's `uv` to its texture's.
    pub(crate) uv: [f32; 4],
}

/// Prepared `3D-in-2D` or `2D-in-3D` operation stored in `DrawItem::Spatial`.
pub(crate) enum SpatialPayload {
    Scene3d {
        scene: Arc<Scene3d>,
        /// Deduplicated live 2D surfaces referenced by `instance_surfaces`.
        live_surfaces: smallvec::SmallVec<[IsolatedSurface; 2]>,
        /// Per-instance index into `live_surfaces` (`None` when using an `Image` or solid color).
        instance_surfaces: smallvec::SmallVec<[Option<u16>; 16]>,
    },
    CardScene3d {
        group: Arc<CardScene3d>,
        /// The pictures of the cards shown, one for the cards that share a list.
        card_surfaces: smallvec::SmallVec<[IsolatedSurface; 2]>,
        /// The cards the view shows, in the order of the group.
        cards: smallvec::SmallVec<[CardDraw; 8]>,
    },
}

impl SpatialPayload {
    /// The surfaces recorded for this operation.
    pub(crate) fn surfaces(&self) -> &[IsolatedSurface] {
        match self {
            Self::Scene3d { live_surfaces, .. } => live_surfaces,
            Self::CardScene3d { card_surfaces, .. } => card_surfaces,
        }
    }

    /// [`Self::surfaces`], for what settles or lowers their recordings.
    pub(crate) fn surfaces_mut(&mut self) -> &mut [IsolatedSurface] {
        match self {
            Self::Scene3d { live_surfaces, .. } => live_surfaces,
            Self::CardScene3d { card_surfaces, .. } => card_surfaces,
        }
    }

    /// The recordings of the operation's surfaces, once it is replayed.
    pub(crate) fn into_surfaces(self) -> smallvec::SmallVec<[IsolatedSurface; 2]> {
        match self {
            Self::Scene3d { live_surfaces, .. } => live_surfaces,
            Self::CardScene3d { card_surfaces, .. } => card_surfaces,
        }
    }
}

/// Ordered `DrawItem::Spatial` command recorded into `FramePainter::draw_order`.
pub(crate) struct SpatialOp {
    pub(crate) payload: SpatialPayload,
    /// Destination quad origin + X axis `[ox, oy, ax_x, ax_y]` in device pixels.
    pub(crate) origin_and_x: [f32; 4],
    /// Destination quad Y axis `[ay_x, ay_y]` in device pixels.
    pub(crate) axis_y: [f32; 2],
    /// Pixel dimensions `(width, height)` of the offscreen 3D viewport.
    pub(crate) viewport_px: (u32, u32),
    /// Logical `(width, height)` of `dst` for camera aspect/perspective calibration.
    pub(crate) logical_size: (f64, f64),
    /// Whether the quad lies on whole device pixels at the viewport's size
    /// (ADR-0473 §3).
    pub(crate) pixel_exact: bool,
    /// How many of the op's textures were recorded smaller than asked, at the
    /// size limit (ADR-0473 §4).
    pub(crate) clamped: u32,
    /// The content its picture is where a segment shows it, once it is placed among the segments
    /// ([`content_place`](crate::record::content_place)).
    pub(crate) shown_as: Option<ShownContent>,
    pub(crate) scissor: ScissorRect,
    pub(crate) clip: Option<GroupClip>,
}

impl SpatialOp {
    /// Where its picture lies in device pixels, where its sides lie along the axes.
    pub(crate) fn upright_bounds(&self) -> Option<Rect<f64>> {
        let ([left, top, width, skew_y], [skew_x, height]) = (self.origin_and_x, self.axis_y);
        let is_upright =
            skew_y.abs() <= 1e-4 && skew_x.abs() <= 1e-4 && width > 0.0 && height > 0.0;
        let [left, top, width, height] = [left, top, width, height].map(f64::from);
        is_upright.then(|| Rect::from_xywh(left, top, width, height))
    }

    /// Whether replay draws the op: a viewport of some extent.
    pub(crate) fn draws_anything(&self) -> bool {
        let (vp_w, vp_h) = self.viewport_px;
        vp_w != 0 && vp_h != 0
    }
}

/// The width over the height a camera projects a box onto: that of its
/// `logical` size, or of its `px` where the box has next to no height.
pub(crate) fn camera_aspect(logical: (f64, f64), px: (u32, u32)) -> f64 {
    let (width, height) = logical;
    if height > 1e-4 {
        width / height
    } else {
        f64::from(px.0) / f64::from(px.1)
    }
}

/// Key of the pictures of one `Scene3d` or `CardScene3d` that hold one list and may
/// share a recording, so that a list nested in itself is recorded once for each
/// depth rather than `O(N^depth)` times.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct SharedSurfaceKey {
    /// The list's address.
    pub(crate) list: usize,
    /// The bits of the picture's width and height in its own units.
    pub(crate) size: [u64; 2],
    /// The whole colour: an extended colour that clips to the same bytes as
    /// another paints a different surface (ADR-0470 §1).
    pub(crate) background: Color,
}
