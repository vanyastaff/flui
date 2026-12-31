//! Recording the fills of image shaders and fragment programs.

use flui_foundation::geometry::Rect;
use flui_painting::paint::{FragmentShader, Paint, Path, Shader};

use super::{DrawBatcher, RecordTarget, ShaderGeometry};
use crate::record::{
    command_ir::{
        DrawRun, DrawSegment, Hides, PlacedPath, RecordError, ShaderFill, ShaderFillGeometry,
        ShaderFillPaint,
    },
    path_tiles::TileScale,
    state_stack::GpuStateStack,
};

impl DrawBatcher {
    /// Fills `cover` with `paint`'s shader, whose local coordinates are those
    /// of a draw over `uv_box`; `false` when the shader is not a fragment
    /// program or `uv_box` has no area, and nothing is recorded.
    ///
    /// A fragment program's `uv` spans the box it fills, and past the box's
    /// edges its fringe takes the edge's `uv`. A fill of `cover` alone would
    /// stretch `uv` across `cover`; this one is a mesh of the nine cells the
    /// box's edges cut `cover` into, so a vertex on the box carries its exact
    /// `uv` and one past it the edge's, which `vs_mesh` clamps to. A
    /// gradient or an image shader reads local coordinates and needs none of
    /// this.
    pub(crate) fn fill_past_box(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        uv_box: Rect<f64>,
        cover: Rect<f64>,
        paint: &Paint,
    ) -> bool {
        let Some(Shader::Fragment(program)) = &paint.shader else {
            return false;
        };
        if uv_box.width() <= 0.0 || uv_box.height() <= 0.0 {
            return false;
        }
        if target.segment.recording_result().is_err() {
            return true;
        }
        let edges = |cover_low: f64, low: f64, high: f64, cover_high: f64| {
            [cover_low.min(low), low, high, cover_high.max(high)].map(|edge| edge as f32)
        };
        let xs = edges(cover.left(), uv_box.left(), uv_box.right(), cover.right());
        let ys = edges(cover.top(), uv_box.top(), uv_box.bottom(), cover.bottom());
        let positions: [[f32; 2]; 16] = std::array::from_fn(|i| [xs[i % 4], ys[i / 4]]);
        Self::push_shader_fill(
            target.segment,
            state,
            uv_box,
            paint,
            program_over(uv_box, uv_box, program),
            |segment, bounds| {
                let unit = positions.map(|position| unit_in(bounds, position));
                let drawn = segment.append_gradient_mesh(unit.into_iter(), &PAST_BOX_INDICES)?;
                Some(ShaderFillShape::of(ShaderFillGeometry::Mesh(drawn)))
            },
        );
        true
    }

    /// Records `path`, a fill or a stroke, in the image or the program of `paint` as the tiles a
    /// colour is drawn by (ADR-0555): the tiles say how much of a pixel it covers, and the shader
    /// what it is there. `false` where the tiles refuse the path or `paint` has another shader,
    /// and nothing was recorded.
    pub(super) fn shade_tiles(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        path: &Path,
        paint: &Paint,
    ) -> bool {
        match &paint.shader {
            Some(Shader::Image(image)) if image.image.is_some() => {
                self.fill_tiles(target, state, path, paint, |_| {
                    ShaderFillPaint::Image(image.clone())
                })
            }
            Some(Shader::Fragment(program)) => {
                self.fill_tiles(target, state, path, paint, |bounds| {
                    program_over(bounds, bounds, program)
                })
            }
            _ => false,
        }
    }

    /// [`Self::shade_tiles`] in what `shaded` gives for the box of the contour.
    fn fill_tiles(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        path: &Path,
        paint: &Paint,
        shaded: impl FnOnce(Rect<f64>) -> ShaderFillPaint,
    ) -> bool {
        let transform = state.current_transform();
        let (x, y) = (transform.x_axis, transform.y_axis);
        let Some(scale) = TileScale::of([x.x, x.y, y.x, y.y].map(f64::from)) else {
            return false;
        };
        let Some(tiles) = self.path_cache.tiles(path, paint, scale, state.max_scale()) else {
            return false;
        };
        // The box of the contour, which `uv` spans: the box of the ink is the half pixel wider
        // that a pixel's own reaches, so it changes with the scale of the tiles.
        let [left, top, right, bottom] = tiles.contour;
        let [across, down] = tiles.anchor;
        let unit = tiles.scale.units().recip();
        let bounds = Rect::from_ltrb(
            across + left * unit,
            down + top * unit,
            across + right * unit,
            down + bottom * unit,
        );
        let placed = PlacedPath {
            slot: tiles.slot,
            generation: tiles.generation,
            unit: unit as f32,
            lean: tiles.scale.drawn_lean(),
            origin: [
                (across - bounds.left()) as f32,
                (down - bounds.top()) as f32,
            ],
        };
        Self::push_shader_fill(
            target.segment,
            state,
            bounds,
            paint,
            shaded(bounds),
            |_, _| Some(ShaderFillShape::of(ShaderFillGeometry::Tiles(placed))),
        );
        true
    }

    /// Records `shader` as the mask of what the segment's target holds within
    /// `bounds` (ADR-0467 §2).
    pub(crate) fn record_fragment_mask(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        bounds: Rect<f64>,
        shader: &FragmentShader,
        hides: Hides,
        paint: &Paint,
    ) {
        Self::push_shader_fill(
            target.segment,
            state,
            bounds,
            paint,
            ShaderFillPaint::Mask {
                shader: shader.clone(),
                hides,
            },
            |_, _| Some(ShaderFillShape::rounded([0.0; 4], [0.0; 4])),
        );
    }

    /// Records a fill of `geometry` by `shader`, whose paint is `paint`'s.
    pub(super) fn dispatch_shader_fill(
        segment: &mut DrawSegment,
        state: &GpuStateStack,
        bounds: Rect<f64>,
        paint: &Paint,
        geometry: ShaderGeometry<'_>,
        shader: ShaderFillPaint,
    ) {
        Self::push_shader_fill(segment, state, bounds, paint, shader, |segment, bounds| {
            match geometry {
                ShaderGeometry::RoundedBox { radii_x, radii_y } => {
                    Some(ShaderFillShape::rounded(radii_x, radii_y))
                }
                ShaderGeometry::Mesh { indices: [], .. } => None,
                ShaderGeometry::Mesh { positions, indices } => {
                    let unit = positions.iter().map(|&position| unit_in(bounds, position));
                    let drawn = segment.append_gradient_mesh(unit, indices)?;
                    Some(ShaderFillShape::of(ShaderFillGeometry::Mesh(drawn)))
                }
            }
        });
    }

    /// Records a fill of `bounds` by `shader`, or the error of bounds and
    /// transforms that do not pack. `shape` appends the fill's mesh once they are known
    /// to, and gives none where it draws nothing or the budget refused it.
    pub(super) fn push_shader_fill(
        segment: &mut DrawSegment,
        state: &GpuStateStack,
        bounds: Rect<f64>,
        paint: &Paint,
        shader: ShaderFillPaint,
        shape: impl FnOnce(&mut DrawSegment, Rect<f64>) -> Option<ShaderFillShape>,
    ) {
        use crate::{device::samples::SingleCoverage, error::GeometryError};
        if !bounds.left().is_finite()
            || !bounds.top().is_finite()
            || !bounds.width().is_finite()
            || !bounds.height().is_finite()
        {
            segment
                .budget
                .record_error(RecordError::Geometry(GeometryError::NonFinite {
                    context: "shader fill bounds",
                }));
            return;
        }
        if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
            return;
        }
        let matrix = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
        let mapped = matrix * glam::dvec4(bounds.left(), bounds.top(), 0.0, 1.0);
        for coefficient in [
            matrix.x_axis.x,
            matrix.x_axis.y,
            matrix.y_axis.x,
            matrix.y_axis.y,
            mapped.x,
            mapped.y,
            bounds.left(),
            bounds.top(),
            bounds.width(),
            bounds.height(),
        ] {
            let packed = coefficient as f32;
            if !packed.is_finite() || (coefficient != 0.0 && packed == 0.0) {
                segment.budget.record_error(RecordError::Geometry(
                    GeometryError::Unrepresentable {
                        context: "shader fill affine coefficient",
                    },
                ));
                return;
            }
        }
        let Some(ShaderFillShape {
            corner_radii,
            corner_radii_y,
            geometry,
        }) = shape(segment, bounds)
        else {
            return;
        };
        let single_coverage = if matches!(geometry, ShaderFillGeometry::Mesh(_))
            && paint.style == flui_painting::paint::PaintStyle::Stroke
        {
            SingleCoverage::Required
        } else {
            SingleCoverage::NotNeeded
        };
        let fill = ShaderFill {
            paint: shader,
            bounds: [
                bounds.left() as f32,
                bounds.top() as f32,
                bounds.width() as f32,
                bounds.height() as f32,
            ],
            corner_radii,
            corner_radii_y,
            transform: [
                matrix.x_axis.x as f32,
                matrix.x_axis.y as f32,
                matrix.y_axis.x as f32,
                matrix.y_axis.y as f32,
            ],
            translate: [mapped.x as f32, mapped.y as f32],
            opacity: paint.color.alpha_f32(),
            blend: paint.blend_mode,
            scissor: state.current_scissor(),
            clip: state.active_clip(),
            geometry,
            single_coverage,
            whole_pixels: false,
            is_unclipped: false,
        };
        let chain = state.clip_chain_ref();
        let fill = fill.under(chain.form());
        let index = segment.shader_fills.len();
        segment.shader_fills.push(&mut segment.budget, fill);
        segment.record_run(DrawRun::ShaderFill(index..index + 1), chain);
    }
}

/// The paint of `program` for a fill of `bounds`, its `uv` over `uv_box`.
pub(super) fn program_over(
    bounds: Rect<f64>,
    uv_box: Rect<f64>,
    program: &FragmentShader,
) -> ShaderFillPaint {
    ShaderFillPaint::Program {
        shader: program.clone(),
        uv_box: [
            (uv_box.left() - bounds.left()) as f32,
            (uv_box.top() - bounds.top()) as f32,
            uv_box.width() as f32,
            uv_box.height() as f32,
        ],
    }
}

/// What a [`ShaderFill`] covers, with the corners of a box.
pub(super) struct ShaderFillShape {
    corner_radii: [f32; 4],
    corner_radii_y: [f32; 4],
    geometry: ShaderFillGeometry,
}

impl ShaderFillShape {
    /// The box of the fill's bounds with these corners.
    const fn rounded(corner_radii: [f32; 4], corner_radii_y: [f32; 4]) -> Self {
        Self {
            corner_radii,
            corner_radii_y,
            geometry: ShaderFillGeometry::Box,
        }
    }

    /// The triangles or the tiles of `geometry`, whose edges are the shape.
    pub(super) const fn of(geometry: ShaderFillGeometry) -> Self {
        Self {
            corner_radii: [0.0; 4],
            corner_radii_y: [0.0; 4],
            geometry,
        }
    }
}

/// Where `position` lies in `bounds`, `0..=1` on each axis inside them.
pub(super) fn unit_in(bounds: Rect<f64>, [x, y]: [f32; 2]) -> [f32; 2] {
    [
        ((f64::from(x) - bounds.left()) / bounds.width()) as f32,
        ((f64::from(y) - bounds.top()) / bounds.height()) as f32,
    ]
}

/// Triangle indices of the 3x3 grid over 4x4 vertices
/// ([`DrawBatcher::fill_past_box`]).
const PAST_BOX_INDICES: [u32; 54] = {
    let mut out = [0_u32; 54];
    let mut cell = 0_usize;
    while cell < 9 {
        let row = (cell / 3) as u32;
        let column = (cell % 3) as u32;
        let corner = row * 4 + column;
        let base = cell * 6;
        out[base] = corner;
        out[base + 1] = corner + 1;
        out[base + 2] = corner + 4;
        out[base + 3] = corner + 1;
        out[base + 4] = corner + 5;
        out[base + 5] = corner + 4;
        cell += 1;
    }
    out
};
