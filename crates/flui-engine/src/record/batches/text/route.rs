//! Which path a run's glyphs take to the target (ADR-0430).
//!
//! A glyph is drawn one of two ways. On the device grid of a frame at rest
//! up to a translation carried in whole pixels and uniformly scaled, it is a
//! hinted coverage mask rasterized at its device size, placed in whole pixels
//! and a quarter-pixel bin. Anywhere else (a moving scale or rotation, a
//! rotation, skew or non-uniform scale at rest, a projection, a device size
//! above [`MASK_MAX_DEVICE_SIZE`]) it is the glyph's canonical distance field,
//! one slot per glyph at [`GlyphContent::MSDF_CANONICAL_SIZE`], or finer for a
//! letter of thin strokes (ADR-0620), whatever the
//! transform, placed by the transform's linear part at exact coordinates, but
//! for the paragraph's top, which the device grid fits where there is one; a
//! colour glyph of such a run on the device grid is drawn at its device size
//! instead (ADR-0471 §2). The router reads the grid from the transform's
//! [`Ctm`](crate::record::ctm::Ctm), which carries each matrix's motion
//! (ADR-0425 §3), so a zoom or a spin asks the atlas for the same keys on
//! every frame of its motion.
//!
//! [`GlyphContent::MSDF_CANONICAL_SIZE`]: flui_painting::glyphs::GlyphContent::MSDF_CANONICAL_SIZE

use flui_foundation::geometry::Point;

use crate::record::state_stack::GpuStateStack;

/// The largest device size, in pixels per em, a glyph is drawn at as a hinted
/// mask: above it a mask's texels cost more atlas than its distance field
/// and hinting no longer changes a stem's width by a visible pixel.
pub(super) const MASK_MAX_DEVICE_SIZE: f32 = 64.0;

/// The path one run's glyphs take.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum GlyphRoute {
    /// Hinted masks at `font_size × scale`, rounded to
    /// `GlyphKey::SIZE_STEP`, on the device grid.
    Grid(DeviceGrid),
    /// Canonical distance fields, each quad mapped by `linear` (the
    /// transform's 2x2 linear part, column-major) about `origin`, the
    /// paragraph's top-left in device pixels.
    Field { linear: [f32; 4], origin: [f32; 2] },
}

impl GlyphRoute {
    /// The device pixels a square unit of the paragraph's own space covers.
    pub(super) fn pixels_in_a_unit(&self) -> f64 {
        match *self {
            Self::Grid(DeviceGrid { scale, .. }) => f64::from(scale).powi(2),
            Self::Field { linear, .. } => {
                let [m00, m01, m10, m11] = linear.map(f64::from);
                (m00 * m11 - m01 * m10).abs()
            }
        }
    }
}

/// The device grid of a frame at rest up to whole-pixel carriage and
/// uniformly scaled by `scale`, a paragraph's top-left landing on
/// `whole + offset` device pixels.
///
/// Along the lines `whole` holds the frame's whole pixels and `offset` the
/// rest frame's fraction plus the scaled position, the same bits in every
/// frame of a carried translation (ADR-0425 §3), which a glyph's quarter-pixel
/// bin is taken from. Across them the paragraph's top is an edge, fitted to
/// the boundary a box at the same coordinate starts on (ADR-0425 §4), so
/// `whole` holds all of it and `offset` nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct DeviceGrid {
    pub(super) scale: f32,
    pub(super) whole: (f64, f64),
    pub(super) offset: (f64, f64),
}

/// A paragraph's placement under the transform it is drawn with: the grid
/// route where one exists, and the field route every run can take.
#[derive(Clone, Copy, Debug)]
pub(super) struct ParagraphRoute {
    /// The device grid, or `None` off it.
    grid: Option<DeviceGrid>,
    /// A [`GlyphRoute::Field`].
    field: GlyphRoute,
}

impl ParagraphRoute {
    /// The routes a paragraph with its top-left at `position` (local
    /// pixels) can take under `state`'s transform. On the device grid either route starts at the row a
    /// box's edge at the paragraph's top fits to (ADR-0425 §4).
    pub(super) fn of(state: &GpuStateStack, position: Point<f64>) -> Self {
        let m = state.current_transform();
        let mut origin = state.apply_transform(position);
        let frame = state.ctm().pixel_frame();
        if let Some(frame) = &frame {
            origin.y = frame.fit(1, position.y);
        }
        let field = GlyphRoute::Field {
            linear: [m.x_axis.x, m.x_axis.y, m.y_axis.x, m.y_axis.y],
            origin: [origin.x as f32, origin.y as f32],
        };
        // A `Direct` grid is at rest up to whole-pixel carriage and maps
        // each axis by a positive scale; a mask is drawn on it only when the
        // two scales agree, since a mask has one raster size.
        let grid = frame.and_then(|frame| {
            let [sx, sy] = frame.scale();
            let uniform = (sx - sy).abs() <= 1e-4 * sx.max(1.0);
            uniform.then(|| {
                let [whole_x, _] = frame.whole();
                let [fraction_x, _] = frame.fraction();
                DeviceGrid {
                    scale: sx as f32,
                    whole: (whole_x, origin.y),
                    offset: (sx * position.x + fraction_x, 0.0),
                }
            })
        });
        Self { grid, field }
    }

    /// The route of a paragraph set along a line, at `position` under `state`'s transform: no
    /// glyph of it stands on the device grid, one that happens to be upright neither, or letters of
    /// one word would be drawn two ways.
    pub(super) fn along(state: &GpuStateStack, position: Point<f64>) -> Self {
        let m = state.current_transform();
        let origin = state.apply_transform(position);
        let field = GlyphRoute::Field {
            linear: [m.x_axis.x, m.x_axis.y, m.y_axis.x, m.y_axis.y],
            origin: [origin.x as f32, origin.y as f32],
        };
        Self { grid: None, field }
    }

    /// The device grid, whatever a run's size: where a colour glyph of a run
    /// on the field route draws at its device size (ADR-0471 §2). A frame
    /// whose translation moves keeps its grid, since it carries the moving
    /// part in whole pixels; under a moving scale or rotation, and under a
    /// rotation, skew or non-uniform scale, there is none, and a colour
    /// glyph keeps its field image.
    pub(super) fn device_grid(&self) -> Option<DeviceGrid> {
        self.grid
    }

    /// The route of a run set at `font_size` logical pixels: the grid while
    /// its device size is at most [`MASK_MAX_DEVICE_SIZE`], the field
    /// otherwise.
    pub(super) fn for_run(&self, font_size: f32) -> GlyphRoute {
        match self.grid {
            Some(grid) if font_size * grid.scale <= MASK_MAX_DEVICE_SIZE => GlyphRoute::Grid(grid),
            _ => self.field,
        }
    }
}

/// The device pixels a quad `[x, y, w, h]` in a field glyph's space covers
/// once `linear` maps it about `origin`, as `(x, y, w, h)` with its edges
/// rounded outward; `None` when a corner is not finite.
pub(crate) fn field_quad_bounds(
    linear: [f32; 4],
    origin: [f32; 2],
    quad: [f32; 4],
) -> Option<(i64, i64, i64, i64)> {
    let [left, top, width, height] = quad.map(f64::from);
    let [m00, m10, m01, m11] = linear.map(f64::from);
    let [origin_x, origin_y] = origin.map(f64::from);
    let (mut min_x, mut min_y) = (f64::INFINITY, f64::INFINITY);
    let (mut max_x, mut max_y) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    let (right, bottom) = (left + width, top + height);
    for (cx, cy) in [(left, top), (right, top), (left, bottom), (right, bottom)] {
        let device_x = m00.mul_add(cx, m01.mul_add(cy, origin_x));
        let device_y = m10.mul_add(cx, m11.mul_add(cy, origin_y));
        if !device_x.is_finite() || !device_y.is_finite() {
            return None;
        }
        min_x = min_x.min(device_x);
        min_y = min_y.min(device_y);
        max_x = max_x.max(device_x);
        max_y = max_y.max(device_y);
    }
    // Saturating casts: a quad past the `i64` range is outside every scissor.
    let (pixel_left, pixel_top) = (min_x.floor() as i64, min_y.floor() as i64);
    let (pixel_right, pixel_bottom) = (max_x.ceil() as i64, max_y.ceil() as i64);
    Some((
        pixel_left,
        pixel_top,
        pixel_right.saturating_sub(pixel_left),
        pixel_bottom.saturating_sub(pixel_top),
    ))
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::{Offset, Point, Rect};

    use super::ParagraphRoute;
    use crate::record::state_stack::GpuStateStack;

    /// A paragraph starts on the device row a box at its coordinate starts on, at fractional
    /// origins, one within the reach below a half and one far from the origin among them, so a
    /// label never leaves the button it is centred in by a pixel.
    ///
    /// Red-check: leave the scaled position in `DeviceGrid::offset`, whose floor the glyphs
    /// take, and the paragraph starts a row above the box from a half up.
    /// ```diff
    /// src/record/batches/text/route.rs
    /// -                    whole: (whole_x, origin.y),
    /// -                    offset: (sx * position.x + fraction_x, 0.0),
    /// +                    whole: (whole_x, frame.whole()[1]),
    /// +                    offset: (sx * position.x + fraction_x, sy * position.y + frame.fraction()[1]),
    /// ```
    #[test]
    fn a_paragraph_top_and_a_rect_edge_share_a_row() {
        for ratio in [1.0, 1.25, 1.5, 2.0] {
            for origin in [0.3, 0.5, 0.75, 0.5 - 1.0 / 1024.0, 40_000.25, -7.4] {
                for top in [0.0, 1.1, 5.2, 7.5] {
                    let mut state = GpuStateStack::new();
                    state.scale(ratio as f32, ratio as f32);
                    state.translate(Offset::new(origin / ratio, origin / ratio));
                    let grid = ParagraphRoute::of(&state, Point::new(3.0, top))
                        .device_grid()
                        .expect("a uniform scale at rest has a grid");
                    let fitted = state
                        .fit_edges(Rect::from_xywh(3.0, top, 20.0, 20.0))
                        .expect("a box wider than a pixel fits");
                    assert_eq!(
                        (grid.whole.1, grid.offset.1),
                        (fitted.device().top(), 0.0),
                        "ratio {ratio}, origin {origin}, top {top}"
                    );
                    let route = ParagraphRoute::of(&state, Point::new(3.0, top));
                    let super::GlyphRoute::Field { origin: field, .. } = route.for_run(400.0)
                    else {
                        panic!("a run past the mask sizes takes the field route");
                    };
                    assert_eq!(
                        f64::from(field[1]),
                        fitted.device().top(),
                        "a large run at ratio {ratio}, origin {origin}, top {top}"
                    );
                }
            }
        }
    }
}
