//! Where a 3D scene's picture lies on the device.

use flui_foundation::geometry::Rect;

use super::max_surface_side;
use crate::painter::FramePainter;

/// The quad a scene's picture is drawn over, in device pixels.
pub(super) struct DeviceQuad {
    /// Its top-left corner and its top edge.
    pub(super) origin_and_x: [f32; 4],
    /// Its left edge.
    pub(super) axis_y: [f32; 2],
    /// The size the scene is rendered at.
    pub(super) pixels: (u32, u32),
    /// Whether that size is less than the quad's, the device taking no larger one.
    pub(super) is_clamped: bool,
    /// Whether its pixels are those of the device.
    pub(super) is_pixel_exact: bool,
}

impl DeviceQuad {
    /// The quad of `dst` under the painter's transform; `None` where it has no area or a corner is
    /// not finite.
    ///
    /// On the device grid, at rest or sliding by a pure translation, its edges go to whole device
    /// pixels, as ADR-0425 fits content edges, and the scene renders at that size, so its image
    /// composites texel for texel (ADR-0473 §3). A moving scale, rotation or shear takes the grid
    /// off.
    pub(super) fn of(painter: &FramePainter, dst: Rect<f64>) -> Option<Self> {
        let is_finite = |values: &[f64]| values.iter().all(|value| value.is_finite());
        if !is_finite(&[dst.left(), dst.top(), dst.width(), dst.height()])
            || dst.width() <= 0.0
            || dst.height() <= 0.0
        {
            return None;
        }
        let max_side = f64::from(max_surface_side(painter));
        let snapped = painter
            .fit_device_edges(dst)
            .filter(|device| device.width() <= max_side && device.height() <= max_side);
        let (origin, right, down) = if let Some(device) = snapped {
            (
                (device.left(), device.top()),
                (device.right(), device.top()),
                (device.left(), device.bottom()),
            )
        } else {
            let ctm = painter.current_transform_matrix();
            (
                ctm.transform_point(dst.left(), dst.top()),
                ctm.transform_point(dst.right(), dst.top()),
                ctm.transform_point(dst.left(), dst.bottom()),
            )
        };
        if !is_finite(&[origin.0, origin.1, right.0, right.1, down.0, down.1]) {
            return None;
        }
        let axis_x = [right.0 - origin.0, right.1 - origin.1];
        let axis_y = [down.0 - origin.0, down.1 - origin.1];
        let sides = [axis_x, axis_y].map(|[x, y]| x.hypot(y));
        if !is_finite(&sides) || sides.iter().any(|&side| side <= 1e-6) {
            return None;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped positive pixel bounds"
        )]
        let pixels = |side: f64| side.round().clamp(1.0, max_side) as u32;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "one past an `f32` is caught below"
        )]
        let narrow = |value: f64| value as f32;
        let origin_and_x = [origin.0, origin.1, axis_x[0], axis_x[1]].map(narrow);
        let axis_y = axis_y.map(narrow);
        (origin_and_x.iter().chain(&axis_y))
            .all(|value| value.is_finite())
            .then_some(Self {
                origin_and_x,
                axis_y,
                pixels: (pixels(sides[0]), pixels(sides[1])),
                is_clamped: sides.iter().any(|side| side.round() > max_side),
                is_pixel_exact: snapped.is_some(),
            })
    }
}
