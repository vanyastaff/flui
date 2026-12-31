//! The lens of a pane of glass as the device draws it (ADR-0576).

use flui_foundation::geometry::{RRect, RSuperellipse, Radius, Rect};
use flui_painting::paint::{CornerCurve, GlassLens};
use glam::DMat4;

use crate::error::GeometryError;

use super::{clip_geometry::ValidatedClip, clip_slot::ClipSlot, instancing::TextureInstance};

/// A [`GlassLens`] over its box on the device, the lengths in device pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PaneLens {
    /// The pane, whose edge the lens follows whatever else cuts it.
    pub(crate) shape: ClipSlot,
    bevel: f32,
    depth: f32,
    dispersion: f32,
    light: [f32; 2],
    strength: f32,
    light_width: f32,
}

impl PaneLens {
    /// `lens` over `bounds`, which `transform` maps to the device; `None` for a pane without area
    /// there, or one no `f32` holds, which shows nothing.
    pub(crate) fn over(lens: &GlassLens, bounds: Rect<f64>, transform: &DMat4) -> Option<Self> {
        let parts = lens.parts();
        let is_superellipse = parts.curve != CornerCurve::Circular;
        let shape = ClipSlot::pane(bounds, corners_of(lens, bounds), is_superellipse, transform)?;
        let (x, y) = (transform.x_axis.truncate(), transform.y_axis.truncate());
        // Under an uneven map the bevel is as wide all around as under the even one that keeps the
        // pane's area.
        let scale = (x.x * y.y - x.y * y.x).abs().sqrt();
        // What a point reads lies inside the pane while it is no further in than its middle.
        let most = shape.half_across();
        let dispersion = f64::from(parts.dispersion.get());
        let (bevel, depth) = parts.rim_over(bounds.width().min(bounds.height()));
        let (angle, strength, width) = parts.light.parts();
        let width = width.get() * scale;
        let (sin, cos) = angle.sin_cos();
        Some(Self {
            shape,
            bevel: (bevel * scale).clamp(1e-3, most.max(1e-3)) as f32,
            depth: (depth * scale).min(most / (1.0 + dispersion)) as f32,
            dispersion: dispersion as f32,
            light: [cos as f32, sin as f32],
            strength: if width > 0.0 { strength.get() } else { 0.0 },
            light_width: width.clamp(1e-3, 1e9) as f32,
        })
    }

    /// `instance`, a quad that shows the pane, as `texture_lens.wgsl` reads it: `shape` is the entry
    /// of [`Self::shape`] in the table of clips.
    pub(crate) fn on(&self, instance: TextureInstance, shape: u32) -> TextureInstance {
        TextureInstance {
            tint: [self.bevel, self.depth, self.dispersion, shape as f32],
            far: [
                self.light[0],
                self.light[1],
                self.strength,
                self.light_width,
            ],
            ..instance
        }
    }
}

/// The radii of a pane over `bounds` from the top left clockwise, each corner as `lens` has it but no
/// longer than half of a side: a point is then nearer to the sides of its own corner than to the others,
/// which the shader tells the corner by.
fn corners_of(lens: &GlassLens, bounds: Rect<f64>) -> [Radius<f64>; 4] {
    let corners = lens.parts().corners;
    [
        corners.top_left,
        corners.top_right,
        corners.bottom_right,
        corners.bottom_left,
    ]
    .map(|Radius { x, y }| {
        let part = |radius: f64, side: f64| {
            if radius > 0.0 {
                0.5 * side / radius
            } else {
                1.0
            }
        };
        let kept = (part(x, bounds.width()).min(part(y, bounds.height()))).clamp(0.0, 1.0);
        Radius {
            x: x * kept,
            y: y * kept,
        }
    })
}

/// The clip that leaves of a pane over `bounds` what lies inside its edge.
pub(crate) fn clip_of(lens: &GlassLens, bounds: Rect<f64>) -> Result<ValidatedClip, GeometryError> {
    let [tl, tr, br, bl] = corners_of(lens, bounds);
    if lens.parts().curve == CornerCurve::Circular {
        ValidatedClip::rrect(RRect::from_rect_and_corners(bounds, tl, tr, br, bl))
    } else {
        let shape = RSuperellipse::from_rect_and_corners(bounds, tl, tr, br, bl);
        ValidatedClip::rsuperellipse(shape)
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::Corners;
    use flui_painting::paint::{FilterLength, RimLight, UnitAmount};
    use glam::DVec3;

    use super::*;

    /// A pane 200 by 60 is as wide on the device as its map makes it, and so are its bevel, a fifth of the
    /// shorter side, its depth and its light; under an uneven map they are those of the even one that keeps
    /// the area.
    #[test]
    fn the_lengths_of_a_lens_are_scaled_by_the_map_of_its_pane() {
        let light = RimLight::DEFAULT
            .strength(UnitAmount::new(0.5))
            .width(FilterLength::new(1.5));
        let lens = GlassLens::new(8.0).light(light);
        let bounds = Rect::from_ltrb(10.0, 20.0, 210.0, 80.0);
        let turned = DMat4::from_rotation_z(0.5) * DMat4::from_scale(DVec3::new(2.0, 2.0, 1.0));
        for (map, half_across) in [
            (DMat4::from_scale(DVec3::new(2.0, 2.0, 1.0)), 60.0),
            (turned, 60.0),
            (DMat4::from_scale(DVec3::new(4.0, 1.0, 1.0)), 30.0),
        ] {
            let pane = PaneLens::over(&lens, bounds, &map).expect("a pane with an area");
            let dispersion = lens.parts().dispersion.get();
            let depth = (1.8_f32 * 24.0).min(half_across / (1.0 + dispersion));
            let near = |is: f32, wanted: f32| (is - wanted).abs() < 1e-3;
            assert!(near(pane.bevel, 24.0), "{pane:?}");
            assert!(near(pane.depth, depth), "{pane:?}, {depth}");
            assert!(near(pane.light_width, 3.0), "{pane:?}");
            assert_eq!(pane.strength, 0.5);
        }
        let dark = GlassLens::new(8.0).light(light.width(FilterLength::new(0.0)));
        let pane = PaneLens::over(&dark, bounds, &DMat4::IDENTITY).expect("a pane with an area");
        assert_eq!(pane.strength, 0.0, "a light of no width");
    }

    #[test]
    fn a_corner_takes_half_a_side_at_the_most() {
        let bounds = Rect::from_ltrb(0.0, 0.0, 200.0, 60.0);
        let corners = Corners {
            top_left: Radius::circular(0.0),
            top_right: Radius::circular(100.0),
            bottom_right: Radius::circular(10.0),
            bottom_left: Radius::elliptical(40.0, 80.0),
        };
        let radii = corners_of(&GlassLens::with_corners(corners), bounds);
        let wanted = [(0.0, 0.0), (30.0, 30.0), (10.0, 10.0), (15.0, 30.0)];
        assert_eq!(radii.map(|radius| (radius.x, radius.y)), wanted);
    }
}
