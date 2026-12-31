//! Where a 3D scene's picture lies on the device.

use flui_foundation::geometry::Rect;

use super::max_surface_side;
use crate::{
    painter::FramePainter,
    record::{
        image_quad::{ImageQuad, SmoothSides},
        spatial::PicturePlace,
        state_stack::NotSnapped,
    },
};

/// The quad a scene's picture is drawn over, in device pixels.
pub(super) struct DeviceQuad {
    pub(super) place: PicturePlace,
    /// The size the scene is rendered at.
    pub(super) pixels: (u32, u32),
    /// Whether that size is less than the quad's, the device taking no larger one.
    pub(super) is_clamped: bool,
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
        let (place, sides) = if let Some(device) = snapped {
            (
                PicturePlace::Pixels(device),
                [device.width(), device.height()],
            )
        } else {
            let matrix = painter.current_transform_matrix();
            let between = Err(NotSnapped::Grid);
            let quad = ImageQuad::try_new(matrix, dst, between, SmoothSides::ALL)?;
            let sides = [quad.x, quad.y].map(|[x, y]| f64::from(x).hypot(f64::from(y)));
            (PicturePlace::Between(quad), sides)
        };
        if sides.iter().any(|&side| !side.is_finite() || side <= 1e-6) {
            return None;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped positive pixel bounds"
        )]
        let pixels = |side: f64| side.round().clamp(1.0, max_side) as u32;
        Some(Self {
            place,
            pixels: (pixels(sides[0]), pixels(sides[1])),
            is_clamped: sides.iter().any(|side| side.round() > max_side),
        })
    }
}
