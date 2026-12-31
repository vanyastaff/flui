//! Recorded 3D spatial operation IR types (`SpatialOp`, `SpatialPayload`,
//! `IsolatedSurface`) stored in `DrawItem::Spatial` (ADR-0458 §3 M9).

use std::sync::Arc;

use flui_foundation::geometry::Rect;
use flui_painting::{
    Payload, SpatialPlacement,
    scene3d::{CardScene3d, Scene3d},
    styling::Color,
};

use crate::record::{
    command_ir::{DrawItem, GroupClip, ScissorRect, SealedSegment, ShownContent},
    image_quad::ImageQuad,
};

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
    /// Where its picture lies.
    pub(crate) place: PicturePlace,
    /// Pixel dimensions `(width, height)` of the offscreen 3D viewport.
    pub(crate) viewport_px: (u32, u32),
    /// Logical `(width, height)` of `dst` for camera aspect/perspective calibration.
    pub(crate) logical_size: (f64, f64),
    /// How many of the op's textures were recorded smaller than asked, at the
    /// size limit (ADR-0473 §4).
    pub(crate) clamped: u32,
    /// The content its picture is where a segment shows it, once it is placed among the segments
    /// ([`content_place`](crate::record::content_place)).
    pub(crate) shown_as: Option<ShownContent>,
    pub(crate) scissor: ScissorRect,
    pub(crate) clip: Option<GroupClip>,
}

/// Where the picture of a scene lies on the device.
#[derive(Clone, Copy, Debug)]
pub(crate) enum PicturePlace {
    /// On whole pixels, one for each of its own (ADR-0473 §3).
    Pixels(Rect<f64>),
    /// Turned, magnified or between the pixels: it is read between its texels, and covers the pixels its sides
    /// cross in part.
    Between(ImageQuad),
}

impl PicturePlace {
    /// The box of the pixels it covers, in part or whole.
    pub(crate) fn reach(&self) -> Rect<f64> {
        match self {
            Self::Pixels(pixels) => *pixels,
            Self::Between(quad) => quad.bounds.expand(0.5),
        }
    }
}

impl SpatialOp {
    /// Asks that this program records scenes, before code that serves a recorded
    /// operation only: one is made from a list's [`SpatialPlacement`] alone, and
    /// a program that records none carries no 3D replay (ADR-0594).
    #[inline]
    pub(crate) fn expect_recorded() {
        SpatialPlacement::expect_recorded();
    }

    /// Whether replay draws the op: a viewport of some extent.
    pub(crate) fn draws_anything(&self) -> bool {
        Self::expect_recorded();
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
