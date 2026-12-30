//! Record-time capture of `DrawOp::Spatial` (`Scene3d` and `CardScene3d`),
//! pre-recording live 2D `DisplayList` textures and `Card3d` pictures with
//! `Arc`-pointer deduplication.

mod cards;
mod quad;
mod surfaces;

use flui_foundation::geometry::{Matrix4, Rect};
use flui_painting::{DisplayList, SpatialPlacement};

use self::quad::DeviceQuad;
use crate::{painter::FramePainter, record::spatial::SpatialOp};

/// The largest side, in texels, of an offscreen a picture records into.
const MAX_SURFACE_TEXELS: u32 = 4096;

/// [`MAX_SURFACE_TEXELS`], or the device's own limit where it is less.
pub(super) fn max_surface_side(painter: &FramePainter) -> u32 {
    painter
        .device()
        .limits()
        .max_texture_dimension_2d
        .min(MAX_SURFACE_TEXELS)
}

/// How a picture lies in the offscreen it is recorded into.
pub(crate) struct SurfaceMap {
    /// The offscreen's size.
    pub(crate) texels: (u32, u32),
    /// The picture's rectangle in its own units.
    pub(crate) content: Rect<f64>,
    /// From the picture's units to texels.
    pub(crate) to_texels: Matrix4,
    /// Whether no texel is a pixel of the screen, so nothing is fitted to the texel grid.
    pub(crate) is_resampled: bool,
}

/// Records `DrawOp::Spatial` on [`FramePainter`], pre-recording any live 2D `DisplayList` textures
/// or `Card3d` pictures into deduplicated [`IsolatedSurface`](crate::record::spatial::IsolatedSurface)s.
pub(crate) fn record_spatial_draw(
    painter: &mut FramePainter,
    dst: Rect<f64>,
    spatial: &SpatialPlacement,
    record_list: impl FnMut(&mut FramePainter, &DisplayList),
) {
    let Some(quad) = DeviceQuad::of(painter, dst) else {
        return;
    };
    let logical_size = (dst.width(), dst.height());
    let mut clamped = u32::from(quad.is_clamped);
    let payload = match spatial {
        SpatialPlacement::Scene3d(scene) => {
            if !scene.is_finite() {
                return;
            }
            let (payload, smaller) = surfaces::record_scene(painter, scene, record_list);
            clamped = clamped.saturating_add(smaller);
            payload
        }
        SpatialPlacement::CardScene3d(group) => {
            if !group.is_finite() || group.cards().is_empty() {
                return;
            }
            let (size, pixels) = (logical_size, quad.pixels);
            let Some(payload) =
                cards::record_cards(painter, group, size, pixels, &mut clamped, record_list)
            else {
                return;
            };
            payload
        }
    };
    painter.emit_spatial_op(SpatialOp {
        payload,
        origin_and_x: quad.origin_and_x,
        axis_y: quad.axis_y,
        viewport_px: quad.pixels,
        logical_size,
        pixel_exact: quad.is_pixel_exact,
        clamped,
        shown_as: None,
        scissor: None,
        clip: None,
    });
}
