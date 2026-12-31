//! A line mesh (`Canvas::draw_line_mesh`) and an area mesh (`Canvas::draw_area_mesh`): their points
//! given a place on the GPU, and the width of lines found in device pixels.

use flui_painting::{AreaMesh, LineMesh, LineStroke, paint::Paint, styling::Color};
use glam::DMat2;

use super::{DrawBatcher, RecordTarget, shader_fills::ShaderFillShape};
use crate::{
    error::GeometryError,
    record::{
        command_ir::{LinePen, RecordError, ShaderFillGeometry, ShaderFillPaint},
        line_cache::LinePlace,
        state_stack::GpuStateStack,
    },
};

impl DrawBatcher {
    /// Draws the lines of `mesh` by `stroke` in `color`. Nothing of the mesh is copied but at the first
    /// draw since its points left the GPU, and at the first by a pattern.
    pub(crate) fn draw_line_mesh(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        mesh: &LineMesh,
        stroke: &LineStroke,
        color: Color,
    ) {
        if mesh.is_empty() {
            return;
        }
        let scale = scale_of(state);
        if scale <= 0.0 {
            // Seen edge-on: a plane without a side to show, as for a path.
            return;
        }
        let width = stroke.width.physical(scale) as f32;
        if !width.is_finite() {
            (target.segment.budget).record_error(RecordError::Geometry(GeometryError::NonFinite {
                context: "line mesh width",
            }));
            return;
        }
        let paint = Paint::fill(color);
        if width <= 0.0 || paint.color.alpha_f32() <= 0.0 {
            return;
        }
        let mut pen = LinePen::of_width(rgb(color), width);
        if let Some(pattern) = stroke.pattern {
            pen = pen.patterned(pattern, scale);
        }
        let Some(place) = self.place_lines(target, mesh, pen) else {
            return;
        };
        Self::push_mesh(
            target,
            state,
            mesh,
            &paint,
            (ShaderFillGeometry::Lines(place), pen),
        );
    }

    /// Fills the areas of `mesh` with `color`: its triangles the pixels they hold the centre of, and
    /// after them its outline the half pixel past the edge. Nothing of the mesh is copied but at
    /// the first draw since it left the GPU.
    pub(crate) fn draw_area_mesh(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        mesh: &AreaMesh,
        color: Color,
    ) {
        let paint = Paint::fill(color);
        let is_seen = !mesh.is_empty() && scale_of(state) > 0.0 && paint.color.alpha_f32() > 0.0;
        if !is_seen {
            return;
        }
        let mesh = mesh.outline();
        let pen = LinePen::of_edge(rgb(color));
        let Some(place) = self.place_lines(target, mesh, pen) else {
            return;
        };
        for geometry in [
            ShaderFillGeometry::Area(place),
            ShaderFillGeometry::Lines(place),
        ] {
            Self::push_mesh(target, state, mesh, &paint, (geometry, pen));
        }
    }

    /// The place of what `pen` reads of `mesh` on the GPU; `None`, which fails the frame, where there is
    /// none for it.
    fn place_lines(
        &mut self,
        target: &mut RecordTarget<'_>,
        mesh: &LineMesh,
        pen: LinePen,
    ) -> Option<LinePlace> {
        let place = if pen.has_pattern() {
            self.line_cache.place_with_lengths(mesh)
        } else {
            self.line_cache.place(mesh)
        };
        if place.is_none() {
            target.segment.budget.record_error(RecordError::Limit {
                resource: "points or triangles of a mesh",
                requested: mesh.points().len().max(mesh.triangles().len()),
                limit: LineMesh::MAX_POINTS,
            });
        }
        place
    }

    fn push_mesh(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        mesh: &LineMesh,
        paint: &Paint,
        (geometry, pen): (ShaderFillGeometry, LinePen),
    ) {
        Self::push_shader_fill(
            target.segment,
            state,
            mesh.bounds(),
            paint,
            ShaderFillPaint::Pen(pen),
            |_, _| Some(ShaderFillShape::of(geometry)),
        );
    }
}

fn rgb(color: Color) -> [f32; 3] {
    let [red, green, blue, _] = color.to_rgba_f32_array();
    [red, green, blue]
}

/// [`lesser_scale`] of the transform of `state`.
fn scale_of(state: &GpuStateStack) -> f64 {
    let transform = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
    lesser_scale(DMat2::from_cols(
        transform.x_axis.truncate().truncate(),
        transform.y_axis.truncate().truncate(),
    ))
}

/// How long the shorter axis is of the ellipse that `linear` makes of a circle of radius one; zero
/// where that is what the longer one's rounding leaves, as of a turned plane seen edge-on.
fn lesser_scale(linear: DMat2) -> f64 {
    let DMat2 { x_axis, y_axis } = linear;
    let kept = glam::dvec2(x_axis.x + y_axis.y, x_axis.y - y_axis.x).length();
    let mirrored = glam::dvec2(x_axis.x - y_axis.y, x_axis.y + y_axis.x).length();
    let longer = f64::midpoint(kept, mirrored);
    // The product of the two is the area: their difference would lose a thin ellipse's digits.
    let area = linear.determinant().abs();
    if area > longer * longer * 1e-12 {
        area / longer
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lesser_scale_is_that_of_the_axis_stretched_least() {
        let turned = DMat2::from_angle(0.7);
        for (linear, expected) in [
            (DMat2::IDENTITY, 1.0),
            (DMat2::from_diagonal(glam::dvec2(4.0, 0.25)), 0.25),
            (turned * DMat2::from_diagonal(glam::dvec2(3.0, 5.0)), 3.0),
            (
                turned * DMat2::from_diagonal(glam::dvec2(-3.0, 5.0)) * turned,
                3.0,
            ),
            (DMat2::from_diagonal(glam::dvec2(2.0, 0.0)), 0.0),
            (DMat2::ZERO, 0.0),
            (
                turned * DMat2::from_diagonal(glam::dvec2(1.0, 0.0)) * DMat2::from_angle(0.3),
                0.0,
            ),
            (
                DMat2::from_diagonal(glam::dvec2(std::f64::consts::FRAC_PI_2.cos(), 1.0)),
                0.0,
            ),
            (DMat2::from_diagonal(glam::dvec2(1e-9, 1e-9)), 1e-9),
        ] {
            let scale = lesser_scale(linear);
            let off = (scale - expected).abs();
            assert!(off <= expected * 1e-12, "{linear}: {scale}");
        }
        // A sheared square: its lesser scale is the golden ratio less one.
        let sheared = DMat2::from_cols(glam::dvec2(1.0, 0.0), glam::dvec2(1.0, 1.0));
        assert!((lesser_scale(sheared) - 0.618_033_988_749_895).abs() < 1e-12);
    }
}
